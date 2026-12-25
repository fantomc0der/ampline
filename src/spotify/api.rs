//! Spotify's Web API over HTTPS: [`WebApi`] is the real [`Api`]. It holds the sign-in,
//! keeps the access token fresh and reads Spotify's answers without trusting their shape.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::auth::{self, Listener, Store, encode};
use super::{
    Api, ApiError, Device, LIKED_SONGS, Page, PlaylistSummary, Playing, REDIRECT_PORT, Track, clean_name,
    is_client_id,
};
use crate::core::Location;

const ACCOUNTS: &str = "https://accounts.spotify.com";
const API: &str = "https://api.spotify.com";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// For the calls made while a track plays, which someone is waiting on.
const PLAYER_TIMEOUT: Duration = Duration::from_secs(5);
const LIST_TIMEOUT: Duration = Duration::from_secs(15);
/// An access token this close to its end is replaced before it is used.
const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

const PLAYLIST_PAGE: usize = 50;
const SAVED_PAGE: usize = 50;
const ITEM_PAGE: usize = 100;

const TRACK_FIELDS: &str = "type,uri,name,duration_ms,is_playable,is_local,artists(name)";

/// Opens an address in a browser, and says whether it could.
pub type Opener = Box<dyn Fn(&str) -> bool + Send>;

#[derive(Clone, Copy)]
enum Method {
    Get,
    Put,
}

pub struct WebApi {
    accounts: String,
    api: String,
    agent: ureq::Agent,
    opener: Opener,
    redirect_port: u16,
    store: Store,
    listener: Option<Listener>,
    /// The access token and when it ends.
    access: Option<(String, Instant)>,
    /// The account's own id, once it was asked for.
    user_id: Option<String>,
}

impl WebApi {
    /// The API of Spotify itself, with the sign-in saved in `dir`.
    pub fn new(dir: &Path) -> WebApi {
        WebApi::with_addresses(dir, ACCOUNTS, API, Box::new(auth::open_browser))
    }

    /// The same against other servers and with another way to open the browser.
    pub fn with_addresses(dir: &Path, accounts: &str, api: &str, opener: Opener) -> WebApi {
        // A proxy from the environment has no business with a server on this computer.
        let local = api.starts_with("http://127.0.0.1");
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .user_agent(concat!("ampline/", env!("CARGO_PKG_VERSION")))
            .proxy(if local { None } else { ureq::Proxy::try_from_env() })
            .build()
            .new_agent();
        WebApi {
            accounts: accounts.to_string(),
            api: api.to_string(),
            agent,
            opener,
            redirect_port: REDIRECT_PORT,
            store: Store::load(dir),
            listener: None,
            access: None,
            user_id: None,
        }
    }

    fn access_token(&mut self, timeout: Duration) -> Result<String, ApiError> {
        if let Some((token, ends)) = &self.access
            && ends.saturating_duration_since(Instant::now()) > EXPIRY_MARGIN
        {
            return Ok(token.clone());
        }
        let (Some(client_id), Some(refresh_token)) = (&self.store.client_id, &self.store.refresh_token) else {
            return Err(ApiError::SignedOut);
        };
        match auth::refresh(&self.agent, &self.accounts, client_id, refresh_token, timeout) {
            Ok(tokens) => {
                if let Some(rotated) = tokens.refresh_token {
                    self.store.refresh_token = Some(rotated);
                    // The token in memory serves this run even when it cannot be saved.
                    let _ = self.store.save();
                }
                self.access = Some((tokens.access_token.clone(), Instant::now() + tokens.expires_in));
                Ok(tokens.access_token)
            }
            Err(ApiError::SignedOut) => {
                self.forget();
                Err(ApiError::SignedOut)
            }
            Err(error) => Err(error),
        }
    }

    /// Drops the sign-in, here and in the file.
    fn forget(&mut self) {
        self.access = None;
        self.user_id = None;
        if self.store.refresh_token.take().is_some() {
            let _ = self.store.save();
        }
    }

    /// One call, with a fresh access token and one retry when Spotify refuses it.
    /// Returns the status and body of a success.
    fn call(
        &mut self,
        method: Method,
        target: &str,
        body: Option<&str>,
        timeout: Duration,
    ) -> Result<(u16, String), ApiError> {
        let url = format!("{}{target}", self.api);
        let mut retried = false;
        loop {
            let bearer = format!("Bearer {}", self.access_token(timeout)?);
            let response = match method {
                Method::Get => self
                    .agent
                    .get(&url)
                    .header("Authorization", &bearer)
                    .config()
                    .timeout_global(Some(timeout))
                    .build()
                    .call(),
                Method::Put => {
                    let request = self
                        .agent
                        .put(&url)
                        .header("Authorization", &bearer)
                        .config()
                        .timeout_global(Some(timeout))
                        .build();
                    match body {
                        Some(body) => request.content_type("application/json").send(body),
                        None => request.send_empty(),
                    }
                }
            };
            let (status, retry_after, answer) = auth::read_answer(response.map_err(auth::transport_error)?)?;
            return match status {
                200..=299 => Ok((status, answer)),
                401 => {
                    self.access = None;
                    if retried {
                        return Err(ApiError::SignedOut);
                    }
                    retried = true;
                    continue;
                }
                403 => Err(ApiError::Forbidden(refusal(&answer))),
                404 => Err(ApiError::NotFound),
                429 => Err(auth::rate_limited(retry_after.as_deref())),
                500..=599 => Err(ApiError::Network(format!("HTTP {status}"))),
                _ => Err(ApiError::Other(format!("unexpected answer (HTTP {status})"))),
            };
        }
    }

    fn get(&mut self, target: &str, timeout: Duration) -> Result<Value, ApiError> {
        let (_, body) = self.call(Method::Get, target, None, timeout)?;
        parse(&body)
    }

    fn put(&mut self, target: &str, body: Option<&str>) -> Result<(), ApiError> {
        self.call(Method::Put, target, body, PLAYER_TIMEOUT).map(|_| ())
    }

    fn own_id(&mut self) -> Result<String, ApiError> {
        if let Some(id) = &self.user_id {
            return Ok(id.clone());
        }
        let me = self.get("/v1/me", LIST_TIMEOUT)?;
        let id = text(&me, "id").ok_or_else(unexpected)?.to_string();
        self.user_id = Some(id.clone());
        Ok(id)
    }
}

fn unexpected() -> ApiError {
    ApiError::Other("unexpected answer".into())
}

fn parse(body: &str) -> Result<Value, ApiError> {
    serde_json::from_str(body).map_err(|_| unexpected())
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    value.get(key).and_then(Value::as_bool)
}

fn number(value: &Value, key: &str) -> Option<usize> {
    value.get(key).and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok())
}

fn list<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, ApiError> {
    value.get(key).and_then(Value::as_array).ok_or_else(unexpected)
}

/// Why Spotify answered 403.
fn refusal(body: &str) -> String {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let Some(error) = value.get("error") else { return String::new() };
    if text(error, "reason") == Some("PREMIUM_REQUIRED") {
        return "Playing needs Spotify Premium".to_string();
    }
    clean_name(text(error, "message").unwrap_or(""))
}

fn next_offset(answer: &Value, offset: usize, size: usize) -> Option<usize> {
    answer.get("next").filter(|next| !next.is_null()).map(|_| offset.saturating_add(size))
}

fn summary(item: &Value, own_id: &str) -> Option<PlaylistSummary> {
    let id = text(item, "id").filter(|id| !id.is_empty())?;
    let mut name = clean_name(text(item, "name").unwrap_or(""));
    if name.is_empty() {
        name = "Untitled".to_string();
    }
    let owner = item.get("owner").filter(|owner| text(owner, "id") != Some(own_id)).and_then(|owner| {
        ["display_name", "id"]
            .iter()
            .filter_map(|key| text(owner, key).map(clean_name))
            .find(|name| !name.is_empty())
    });
    let tracks = ["items", "tracks"].iter().find_map(|key| item.get(key).and_then(|list| number(list, "total")));
    Some(PlaylistSummary { id: id.to_string(), name, owner, tracks })
}

/// The track of one entry of a playlist or of the saved tracks, when it can be played.
/// `keys` are the names the track may be under, the preferred one first.
fn track(entry: &Value, keys: &[&str]) -> Option<Track> {
    let track = keys.iter().find_map(|key| entry.get(key).filter(|v| v.is_object()))?;
    if text(track, "type") != Some("track")
        || flag(entry, "is_local") == Some(true)
        || flag(track, "is_local") == Some(true)
        || flag(track, "is_playable") == Some(false)
    {
        return None;
    }
    let uri = text(track, "uri")?;
    let Some(Location::Spotify(uri)) = Location::spotify(uri) else { return None };
    let artists: Vec<&str> = track
        .get("artists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|artist| text(artist, "name"))
        .filter(|name| !name.is_empty())
        .collect();
    let name = text(track, "name").unwrap_or("");
    let mut title = if artists.is_empty() {
        clean_name(name)
    } else {
        clean_name(&format!("{} - {name}", artists.join(", ")))
    };
    if title.is_empty() {
        title = uri.clone();
    }
    Some(Track { uri, title, duration: length(track) })
}

fn length(track: &Value) -> Option<Duration> {
    track.get("duration_ms").and_then(Value::as_u64).filter(|&ms| ms > 0).map(Duration::from_millis)
}

fn device(value: &Value) -> Option<Device> {
    if flag(value, "is_restricted") == Some(true) {
        return None;
    }
    let id = text(value, "id").filter(|id| !id.is_empty())?;
    Some(Device {
        id: id.to_string(),
        name: clean_name(text(value, "name").unwrap_or("")),
        active: flag(value, "is_active") == Some(true),
        computer: text(value, "type").is_some_and(|kind| kind.eq_ignore_ascii_case("computer")),
        volume: volume(value),
    })
}

fn volume(device: &Value) -> Option<u8> {
    if flag(device, "supports_volume") != Some(true) {
        return None;
    }
    device.get("volume_percent").and_then(Value::as_u64).map(|percent| percent.min(100) as u8)
}

fn millis(position: Duration) -> u64 {
    u64::try_from(position.as_millis()).unwrap_or(u64::MAX)
}

impl Api for WebApi {
    fn client_id(&self) -> Option<String> {
        self.store.client_id.clone()
    }

    fn signed_in(&self) -> bool {
        self.store.refresh_token.is_some()
    }

    fn begin_sign_in(&mut self, client_id: &str) -> Result<String, ApiError> {
        if !is_client_id(client_id) {
            return Err(ApiError::Other("A Client ID is 32 characters, 0-9 a-f.".into()));
        }
        // An earlier attempt gives its port back before the new one asks for it.
        self.listener = None;
        let client_id = client_id.to_ascii_lowercase();
        if self.store.client_id.as_ref().is_some_and(|old| !old.eq_ignore_ascii_case(&client_id)) {
            // A refresh token works only with the client id it was given to.
            self.forget();
        }
        self.store.client_id = Some(client_id.clone());
        self.store.save().map_err(|_| ApiError::Other("cannot save the Client ID".into()))?;
        let listener = Listener::start(self.redirect_port, &self.accounts, &client_id)?;
        // The address is shown as well, for when no browser opens.
        (self.opener)(listener.authorize_address());
        let address = listener.address();
        self.listener = Some(listener);
        Ok(address)
    }

    fn poll_sign_in(&mut self) -> Option<Result<(), ApiError>> {
        let result = self.listener.as_mut()?.poll()?;
        let listener = self.listener.take()?;
        let code = match result {
            Ok(code) => code,
            Err(message) => return Some(Err(ApiError::Other(message))),
        };
        let client_id = self.store.client_id.clone().unwrap_or_default();
        let redirect = listener.redirect_uri();
        let tokens = auth::exchange(&self.agent, &self.accounts, &client_id, &code, &redirect, listener.verifier());
        Some(match tokens {
            Ok(tokens) => match tokens.refresh_token {
                Some(refresh_token) => {
                    self.user_id = None;
                    self.access = Some((tokens.access_token, Instant::now() + tokens.expires_in));
                    self.store.refresh_token = Some(refresh_token);
                    self.store.save().map_err(|_| ApiError::Other("cannot save the sign-in".into()))
                }
                None => Err(ApiError::Other("unexpected answer to the sign-in".into())),
            },
            Err(ApiError::Other(message)) => Err(ApiError::Other(message)),
            Err(error) => Err(ApiError::Other(error.to_string())),
        })
    }

    fn cancel_sign_in(&mut self) {
        self.listener = None;
    }

    fn sign_out(&mut self) {
        self.forget();
    }

    fn playlists(&mut self, offset: usize) -> Result<Page<PlaylistSummary>, ApiError> {
        let own_id = self.own_id()?;
        let answer = self.get(&format!("/v1/me/playlists?limit={PLAYLIST_PAGE}&offset={offset}"), LIST_TIMEOUT)?;
        let entries = list(&answer, "items")?;
        let items: Vec<PlaylistSummary> = entries.iter().filter_map(|item| summary(item, &own_id)).collect();
        Ok(Page {
            skipped: entries.len() - items.len(),
            items,
            total: number(&answer, "total"),
            next: next_offset(&answer, offset, PLAYLIST_PAGE),
        })
    }

    fn tracks(&mut self, playlist: &str, offset: usize) -> Result<Page<Track>, ApiError> {
        let (target, size, keys): (String, usize, &[&str]) = if playlist == LIKED_SONGS {
            (format!("/v1/me/tracks?limit={SAVED_PAGE}&offset={offset}"), SAVED_PAGE, &["track"])
        } else {
            let target = format!(
                "/v1/playlists/{}/items?limit={ITEM_PAGE}&offset={offset}\
                 &fields=total,next,items(is_local,item({TRACK_FIELDS}),track({TRACK_FIELDS}))",
                encode(playlist)
            );
            (target, ITEM_PAGE, &["item", "track"])
        };
        let answer = self.get(&target, LIST_TIMEOUT)?;
        let entries = list(&answer, "items")?;
        let items: Vec<Track> = entries.iter().filter_map(|entry| track(entry, keys)).collect();
        Ok(Page {
            skipped: entries.len() - items.len(),
            items,
            total: number(&answer, "total"),
            next: next_offset(&answer, offset, size),
        })
    }

    fn devices(&mut self) -> Result<Vec<Device>, ApiError> {
        let answer = self.get("/v1/me/player/devices", PLAYER_TIMEOUT)?;
        Ok(list(&answer, "devices")?.iter().filter_map(device).collect())
    }

    fn play(&mut self, device: &str, uri: &str, position: Duration) -> Result<(), ApiError> {
        let body = json!({ "uris": [uri], "position_ms": millis(position) }).to_string();
        self.put(&format!("/v1/me/player/play?device_id={}", encode(device)), Some(&body))
    }

    fn pause(&mut self, device: &str) -> Result<(), ApiError> {
        self.put(&format!("/v1/me/player/pause?device_id={}", encode(device)), None)
    }

    fn seek(&mut self, device: &str, position: Duration) -> Result<(), ApiError> {
        let target = format!("/v1/me/player/seek?position_ms={}&device_id={}", millis(position), encode(device));
        self.put(&target, None)
    }

    fn set_volume(&mut self, device: &str, percent: u8) -> Result<(), ApiError> {
        let percent = percent.min(100);
        let target = format!("/v1/me/player/volume?volume_percent={percent}&device_id={}", encode(device));
        self.put(&target, None)
    }

    fn playing(&mut self) -> Result<Option<Playing>, ApiError> {
        let (status, body) = self.call(Method::Get, "/v1/me/player", None, PLAYER_TIMEOUT)?;
        if status == 204 || body.trim().is_empty() {
            return Ok(None);
        }
        let answer = parse(&body)?;
        let playing = flag(&answer, "is_playing").ok_or_else(unexpected)?;
        let device = answer.get("device").filter(|d| d.is_object()).ok_or_else(unexpected)?;
        Ok(Some(Playing {
            uri: answer.get("item").and_then(|item| text(item, "uri")).map(str::to_string),
            playing,
            progress: Duration::from_millis(answer.get("progress_ms").and_then(Value::as_u64).unwrap_or(0)),
            duration: answer.get("item").and_then(length),
            device_id: text(device, "id").map(str::to_string),
            device_name: clean_name(text(device, "name").unwrap_or("")),
            volume: volume(device),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread;

    use super::*;

    const CLIENT: &str = "3f9a1c0be27d4458a6c1f09d73e5b812";
    const URI: &str = "spotify:track:4iV5W9uYEdYUVa79Axb7Rh";
    const TOKEN: &str = "POST /api/token";

    #[derive(Clone)]
    struct Reply {
        status: u16,
        headers: &'static str,
        body: String,
        /// Close the connection without answering.
        close: bool,
    }

    fn reply(status: u16, body: impl ToString) -> Reply {
        Reply { status, headers: "", body: body.to_string(), close: false }
    }

    fn ok(body: Value) -> Reply {
        reply(200, body)
    }

    #[derive(Clone, Debug)]
    struct Asked {
        /// The method and the path, without the query.
        route: String,
        target: String,
        authorization: String,
        length: Option<usize>,
        body: String,
    }

    #[derive(Default)]
    struct Table {
        /// Replies by route, used in order; the last one stays.
        replies: Vec<(String, Vec<Reply>)>,
        asked: Vec<Asked>,
    }

    struct Server {
        base: String,
        table: Arc<Mutex<Table>>,
    }

    impl Server {
        fn start() -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let table = Arc::new(Mutex::new(Table::default()));
            let shared = table.clone();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = serve(stream, &shared);
                }
            });
            Server { base, table }
        }

        fn on(&self, route: &str, replies: impl IntoIterator<Item = Reply>) {
            let mut table = self.table.lock().unwrap();
            table.replies.retain(|(r, _)| r != route);
            table.replies.push((route.to_string(), replies.into_iter().collect()));
        }

        fn asked(&self, route: &str) -> Vec<Asked> {
            self.table.lock().unwrap().asked.iter().filter(|a| a.route == route).cloned().collect()
        }
    }

    fn serve(mut stream: TcpStream, table: &Mutex<Table>) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let mut words = line.split(' ');
        let method = words.next().unwrap_or("").to_string();
        let target = words.next().unwrap_or("").to_string();
        let (mut authorization, mut length) = (String::new(), None);
        loop {
            let mut header = String::new();
            reader.read_line(&mut header)?;
            let Some((name, value)) = header.trim_end().split_once(':') else { break };
            if name.eq_ignore_ascii_case("authorization") {
                authorization = value.trim().to_string();
            } else if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().ok();
            }
        }
        let mut body = vec![0; length.unwrap_or(0)];
        reader.read_exact(&mut body)?;
        let route = format!("{method} {}", target.split('?').next().unwrap_or(""));
        let reply = {
            let mut table = table.lock().unwrap();
            let body = String::from_utf8_lossy(&body).into_owned();
            table.asked.push(Asked { route: route.clone(), target, authorization, length, body });
            match table.replies.iter_mut().find(|(r, _)| *r == route) {
                Some((_, replies)) if replies.len() > 1 => replies.remove(0),
                Some((_, replies)) => replies[0].clone(),
                None => reply(418, "no reply for this"),
            }
        };
        if !reply.close {
            write!(
                stream,
                "HTTP/1.1 {} X\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.status,
                reply.headers,
                reply.body.len(),
                reply.body
            )?;
        }
        Ok(())
    }

    fn tokens(access: &str, refresh: Option<&str>) -> Reply {
        let mut body = json!({ "access_token": access, "expires_in": 3600, "token_type": "Bearer" });
        if let Some(refresh) = refresh {
            body["refresh_token"] = refresh.into();
        }
        ok(body)
    }

    type Opened = Arc<Mutex<Vec<String>>>;

    /// A signed-out API on the server, and the addresses it tried to open.
    fn signed_out(server: &Server) -> (WebApi, Opened, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let opened = Opened::default();
        let seen = opened.clone();
        let opener: Opener = Box::new(move |url: &str| {
            seen.lock().unwrap().push(url.to_string());
            true
        });
        let mut api = WebApi::with_addresses(dir.path(), &server.base, &server.base, opener);
        api.redirect_port = 0;
        (api, opened, dir)
    }

    fn signed_in(server: &Server) -> (WebApi, tempfile::TempDir) {
        let (mut api, _, dir) = signed_out(server);
        api.store.client_id = Some(CLIENT.to_string());
        api.store.refresh_token = Some("refresh-1".to_string());
        api.store.save().unwrap();
        server.on(TOKEN, [tokens("access-1", None)]);
        (api, dir)
    }

    #[test]
    fn the_token_is_refreshed_when_needed_and_a_rotated_one_is_saved() {
        let server = Server::start();
        let (mut api, dir) = signed_in(&server);
        server.on(TOKEN, [tokens("access-1", Some("refresh-2")), tokens("access-2", None)]);
        server.on("GET /v1/me/player/devices", [ok(json!({ "devices": [] }))]);
        api.devices().unwrap();
        api.devices().unwrap();
        assert_eq!(server.asked(TOKEN).len(), 1);
        assert_eq!(
            server.asked(TOKEN)[0].body,
            format!("grant_type=refresh_token&refresh_token=refresh-1&client_id={CLIENT}")
        );
        assert_eq!(Store::load(dir.path()).refresh_token.as_deref(), Some("refresh-2"));

        // Within a minute of its end a token is replaced.
        api.access = Some(("old".to_string(), Instant::now() + Duration::from_secs(30)));
        api.devices().unwrap();
        assert!(server.asked(TOKEN)[1].body.contains("refresh-2"));
        let asked = server.asked("GET /v1/me/player/devices");
        assert_eq!(asked.last().unwrap().authorization, "Bearer access-2");
    }

    #[test]
    fn a_refused_refresh_token_signs_out() {
        let server = Server::start();
        let (mut api, dir) = signed_in(&server);
        server.on(TOKEN, [reply(400, json!({ "error": "invalid_grant", "error_description": "Revoked" }))]);
        assert_eq!(api.devices(), Err(ApiError::SignedOut));
        assert!(!api.signed_in());
        let store = Store::load(dir.path());
        assert_eq!((store.client_id.as_deref(), store.refresh_token), (Some(CLIENT), None));
        assert_eq!(api.devices(), Err(ApiError::SignedOut));
        assert_eq!(server.asked(TOKEN).len(), 1);
    }

    #[test]
    fn a_failing_token_server_does_not_sign_out() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        server.on(TOKEN, [reply(503, "")]);
        assert!(matches!(api.devices(), Err(ApiError::Network(_))));
        server.on(TOKEN, [reply(429, "")]);
        assert_eq!(api.devices(), Err(ApiError::RateLimited(Duration::from_secs(5))));
        server.on(TOKEN, [ok(json!({ "nothing": 1 }))]);
        assert!(matches!(api.devices(), Err(ApiError::Other(_))));
        assert!(api.signed_in());
    }

    /// Plays the browser coming back from Spotify and waits for the outcome.
    fn come_back(api: &mut WebApi, opened: &Opened, address: &str) -> Result<(), ApiError> {
        let authorize = opened.lock().unwrap().last().unwrap().clone();
        let state = authorize.split("&state=").nth(1).unwrap().split('&').next().unwrap().to_string();
        let url = format!("{address}callback?code=the-code&state={state}");
        let browser = thread::spawn(move || ureq::Agent::config_builder().proxy(None).build().new_agent().get(&url).call());
        let result = loop {
            match api.poll_sign_in() {
                Some(result) => break result,
                None => thread::sleep(Duration::from_millis(2)),
            }
        };
        assert_eq!(browser.join().unwrap().unwrap().status(), 200);
        result
    }

    #[test]
    fn a_whole_sign_in() {
        let server = Server::start();
        let (mut api, opened, dir) = signed_out(&server);
        server.on(TOKEN, [tokens("access-1", Some("refresh-1"))]);
        assert_eq!((api.client_id(), api.signed_in(), api.poll_sign_in()), (None, false, None));

        let address = api.begin_sign_in(&CLIENT.to_ascii_uppercase()).unwrap();
        assert!(address.starts_with("http://127.0.0.1:") && address.ends_with('/'), "{address}");
        assert_eq!(api.client_id().as_deref(), Some(CLIENT));
        assert_eq!(Store::load(dir.path()).client_id.as_deref(), Some(CLIENT));
        assert_eq!(api.poll_sign_in(), None);
        assert_eq!(come_back(&mut api, &opened, &address), Ok(()));
        assert!(api.signed_in());
        assert_eq!(api.poll_sign_in(), None);
        assert_eq!(Store::load(dir.path()).refresh_token.as_deref(), Some("refresh-1"));

        let authorize = opened.lock().unwrap()[0].clone();
        let body = server.asked(TOKEN)[0].body.clone();
        let field = |name: &str| {
            body.split('&').find_map(|p| p.strip_prefix(&format!("{name}="))).unwrap().to_string()
        };
        assert_eq!(field("grant_type"), "authorization_code");
        assert_eq!(field("code"), "the-code");
        assert_eq!(field("client_id"), CLIENT);
        assert!(authorize.contains(&format!("redirect_uri={}&", field("redirect_uri"))), "{body}");
        assert!(authorize.ends_with(&format!("code_challenge={}", auth::challenge(&field("code_verifier")))));

        api.sign_out();
        assert!(!api.signed_in() && api.access.is_none());
        let store = Store::load(dir.path());
        assert_eq!((store.client_id.as_deref(), store.refresh_token), (Some(CLIENT), None));
    }

    #[test]
    fn a_failed_exchange_and_a_cancelled_sign_in() {
        let server = Server::start();
        let (mut api, opened, _dir) = signed_out(&server);
        server.on(TOKEN, [reply(400, json!({ "error": "invalid_client" }))]);
        let address = api.begin_sign_in(CLIENT).unwrap();
        assert_eq!(come_back(&mut api, &opened, &address), Err(ApiError::Other("wrong Client ID".into())));
        assert!(!api.signed_in() && api.listener.is_none());

        api.begin_sign_in(CLIENT).unwrap();
        api.cancel_sign_in();
        assert!(api.listener.is_none() && api.poll_sign_in().is_none());
    }

    #[test]
    fn a_bad_client_id_opens_nothing() {
        let server = Server::start();
        let (mut api, opened, dir) = signed_out(&server);
        let refused = ApiError::Other("A Client ID is 32 characters, 0-9 a-f.".into());
        assert_eq!(api.begin_sign_in("not-an-id"), Err(refused));
        assert!(opened.lock().unwrap().is_empty() && api.listener.is_none());
        assert_eq!(api.client_id(), None);
        assert!(!dir.path().join("spotify.json").exists());
    }

    #[test]
    fn playlists_over_two_pages() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        let hostile = format!("\u{1b}[31mred\u{202e}{}", "x".repeat(5000));
        server.on("GET /v1/me", [ok(json!({ "id": "me" }))]);
        server.on(
            "GET /v1/me/playlists",
            [
                ok(json!({ "total": 4, "next": "more", "items": [
                    { "id": "a", "name": "Mine", "owner": { "id": "me", "display_name": "Me" }, "items": { "total": 3 } },
                    null,
                    { "id": "b", "name": hostile, "owner": { "id": "them", "display_name": "Them" }, "tracks": { "total": 7 } },
                ] })),
                ok(json!({ "total": 4, "next": null, "items": [
                    { "id": "c", "name": "", "owner": { "id": "them", "display_name": null } },
                ] })),
            ],
        );
        let first = api.playlists(0).unwrap();
        assert_eq!((first.skipped, first.total, first.next), (1, Some(4), Some(50)));
        assert_eq!(first.items[0], PlaylistSummary { id: "a".into(), name: "Mine".into(), owner: None, tracks: Some(3) });
        assert_eq!(first.items[1].name, format!("red{}", "x".repeat(253)));
        assert_eq!((first.items[1].owner.as_deref(), first.items[1].tracks), (Some("Them"), Some(7)));
        let second = api.playlists(50).unwrap();
        assert_eq!(second.next, None);
        let untitled = PlaylistSummary { id: "c".into(), name: "Untitled".into(), owner: Some("them".into()), tracks: None };
        assert_eq!(second.items, [untitled]);
        assert_eq!(server.asked("GET /v1/me").len(), 1);
        assert_eq!(server.asked("GET /v1/me/playlists")[1].target, "/v1/me/playlists?limit=50&offset=50");
    }

    fn song(name: &str) -> Value {
        json!({ "type": "track", "uri": URI, "name": name, "duration_ms": 1500,
                "artists": [{ "name": "A" }, { "name": "B" }] })
    }

    #[test]
    fn tracks_keep_what_can_be_played() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        let with = |key: &str, value: Value| {
            let mut track = song("no");
            track[key] = value;
            json!({ "item": track })
        };
        server.on(
            "GET /v1/playlists/a%2Fb/items",
            [ok(json!({ "total": 11, "next": "more", "items": [
                { "item": song("new") },
                { "track": song("old") },
                { "item": song("first"), "track": song("second") },
                { "item": { "type": "track", "uri": URI, "name": "", "duration_ms": 0, "is_playable": true } },
                null,
                { "item": null },
                { "is_local": true, "item": song("no") },
                with("is_local", true.into()),
                with("type", "episode".into()),
                with("is_playable", false.into()),
                with("uri", "spotify:track:short".into()),
            ] }))],
        );
        let page = api.tracks("a/b", 0).unwrap();
        assert_eq!((page.skipped, page.total, page.next), (7, Some(11), Some(100)));
        let titles: Vec<&str> = page.items.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["A, B - new", "A, B - old", "A, B - first", URI]);
        assert_eq!(page.items[0].duration, Some(Duration::from_millis(1500)));
        assert_eq!(page.items[3].duration, None);
        assert_eq!(
            server.asked("GET /v1/playlists/a%2Fb/items")[0].target,
            "/v1/playlists/a%2Fb/items?limit=100&offset=0&fields=total,next,items(is_local,\
             item(type,uri,name,duration_ms,is_playable,is_local,artists(name)),\
             track(type,uri,name,duration_ms,is_playable,is_local,artists(name)))"
        );
    }

    #[test]
    fn liked_songs() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        server.on("GET /v1/me/tracks", [ok(json!({ "total": 51, "next": null, "items": [{ "track": song("kept") }] }))]);
        let page = api.tracks(LIKED_SONGS, 50).unwrap();
        assert_eq!((page.items.len(), page.skipped, page.total, page.next), (1, 0, Some(51), None));
        assert_eq!(server.asked("GET /v1/me/tracks")[0].target, "/v1/me/tracks?limit=50&offset=50");
    }

    #[test]
    fn devices_that_take_commands() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        server.on(
            "GET /v1/me/player/devices",
            [ok(json!({ "devices": [
                { "id": "pc", "name": "Desk\u{7}", "is_active": true, "is_restricted": false, "type": "COMPUTER",
                  "volume_percent": 40, "supports_volume": true },
                { "id": "car", "name": "Car", "is_restricted": true, "type": "Automobile" },
                { "id": null, "name": "Ghost", "type": "Speaker" },
                { "id": "phone", "name": "Phone", "is_active": false, "type": "Smartphone",
                  "volume_percent": 80, "supports_volume": false },
                { "id": "box", "name": "Box", "type": "Speaker", "volume_percent": null, "supports_volume": true },
            ] }))],
        );
        let devices = api.devices().unwrap();
        let pc = Device { id: "pc".into(), name: "Desk".into(), active: true, computer: true, volume: Some(40) };
        assert_eq!(devices[0], pc);
        let rest: Vec<_> = devices[1..].iter().map(|d| (d.id.as_str(), d.computer, d.volume)).collect();
        assert_eq!(rest, [("phone", false, None), ("box", false, None)]);
    }

    #[test]
    fn the_player_calls() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        for route in ["play", "pause", "seek", "volume"] {
            server.on(&format!("PUT /v1/me/player/{route}"), [reply(204, "")]);
        }
        api.play("d 1&x", URI, Duration::from_millis(2500)).unwrap();
        api.pause("d1").unwrap();
        api.seek("d1", Duration::from_secs(3)).unwrap();
        api.set_volume("d1", 200).unwrap();

        let play = &server.asked("PUT /v1/me/player/play")[0];
        assert_eq!(play.target, "/v1/me/player/play?device_id=d%201%26x");
        assert_eq!(parse(&play.body).unwrap(), json!({ "uris": [URI], "position_ms": 2500 }));
        let pause = &server.asked("PUT /v1/me/player/pause")[0];
        assert_eq!((pause.target.as_str(), pause.length), ("/v1/me/player/pause?device_id=d1", Some(0)));
        assert_eq!(server.asked("PUT /v1/me/player/seek")[0].target, "/v1/me/player/seek?position_ms=3000&device_id=d1");
        let volume = &server.asked("PUT /v1/me/player/volume")[0];
        assert_eq!(volume.target, "/v1/me/player/volume?volume_percent=100&device_id=d1");
    }

    #[test]
    fn what_is_playing() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        server.on(
            "GET /v1/me/player",
            [
                reply(204, ""),
                reply(200, ""),
                ok(json!({ "item": { "uri": URI, "duration_ms": 201000 }, "is_playing": true, "progress_ms": 1200,
                           "device": { "id": "d1", "name": "Desk", "volume_percent": 55, "supports_volume": true } })),
                ok(json!({ "item": null, "is_playing": false, "progress_ms": null,
                           "device": { "id": null, "name": "Desk" } })),
            ],
        );
        assert_eq!(api.playing(), Ok(None));
        assert_eq!(api.playing(), Ok(None));
        let full = Playing {
            uri: Some(URI.into()),
            playing: true,
            progress: Duration::from_millis(1200),
            duration: Some(Duration::from_secs(201)),
            device_id: Some("d1".into()),
            device_name: "Desk".into(),
            volume: Some(55),
        };
        assert_eq!(api.playing(), Ok(Some(full)));
        let empty = api.playing().unwrap().unwrap();
        assert_eq!((empty.uri, empty.progress, empty.duration), (None, Duration::ZERO, None));
        assert_eq!((empty.device_id, empty.volume), (None, None));
    }

    #[test]
    fn an_unauthorized_call_is_retried_once() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        server.on(TOKEN, [tokens("access-1", None), tokens("access-2", None)]);
        server.on("GET /v1/me/player/devices", [reply(401, ""), ok(json!({ "devices": [] }))]);
        assert_eq!(api.devices(), Ok(Vec::new()));
        let asked = server.asked("GET /v1/me/player/devices");
        assert_eq!(asked[0].authorization, "Bearer access-1");
        assert_eq!(asked[1].authorization, "Bearer access-2");

        server.on("GET /v1/me/player/devices", [reply(401, "")]);
        assert_eq!(api.devices(), Err(ApiError::SignedOut));
        assert_eq!(server.asked("GET /v1/me/player/devices").len(), 4);
    }

    #[test]
    fn failures_are_told_apart() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        let mut answer = |reply: Reply| {
            server.on("GET /v1/me/player/devices", [reply]);
            api.devices().unwrap_err()
        };
        let premium = json!({ "error": { "status": 403, "message": "x", "reason": "PREMIUM_REQUIRED" } });
        assert_eq!(answer(reply(403, premium)), ApiError::Forbidden("Playing needs Spotify Premium".into()));
        let other = json!({ "error": { "status": 403, "message": "Not\u{1b}[1m now" } });
        assert_eq!(answer(reply(403, other)), ApiError::Forbidden("Not now".into()));
        assert_eq!(answer(reply(403, "<html>")), ApiError::Forbidden(String::new()));
        assert_eq!(answer(reply(404, "")), ApiError::NotFound);
        for (headers, seconds) in [
            ("Retry-After: 30\r\n", 30),
            ("", 5),
            ("Retry-After: soon\r\n", 5),
            ("Retry-After: 86400\r\n", 3600),
            ("Retry-After: 99999999999999999999999\r\n", 3600),
        ] {
            let limited = Reply { headers, ..reply(429, "") };
            assert_eq!(answer(limited), ApiError::RateLimited(Duration::from_secs(seconds)), "{headers:?}");
        }
        assert!(matches!(answer(reply(500, "")), ApiError::Network(_)));
        assert!(matches!(answer(Reply { close: true, ..reply(200, "") }), ApiError::Network(_)));
        assert!(matches!(answer(reply(302, "")), ApiError::Other(_)));
        for body in ["<html>", "", "[]", "{\"devices\":5}"] {
            assert!(matches!(answer(reply(200, body)), ApiError::Other(_)), "{body:?}");
        }
        let huge = " ".repeat(auth::MAX_BODY_BYTES as usize + 1);
        assert!(matches!(answer(reply(200, huge)), ApiError::Other(_)));

        server.on("GET /v1/me/player", [ok(json!({ "is_playing": "yes" }))]);
        assert!(matches!(api.playing(), Err(ApiError::Other(_))));
    }

    #[test]
    fn a_server_that_is_not_there() {
        let server = Server::start();
        let (mut api, _dir) = signed_in(&server);
        api.access = Some(("token".to_string(), Instant::now() + Duration::from_secs(600)));
        let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        api.api = format!("http://{gone}");
        assert!(matches!(api.devices(), Err(ApiError::Network(_))));
    }
}
