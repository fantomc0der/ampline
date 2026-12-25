//! Signing in to Spotify with the authorization code flow and PKCE: the saved sign-in,
//! the listener the browser comes back to, opening the browser and the token calls.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{ApiError, REDIRECT_PATH, clean_name};

const STORE_FILE: &str = "spotify.json";
const MAX_STORE_BYTES: u64 = 64 * 1024;

const SCOPES: &str = "playlist-read-private playlist-read-collaborative user-library-read \
                      user-read-playback-state user-modify-playback-state";

/// Characters a PKCE verifier may be made of.
const UNRESERVED: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";

/// How long the browser has to come back.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long one connection to the listener may take to send its request.
const REQUEST_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_REQUEST_BYTES: usize = 8 * 1024;
/// Longest answer read from Spotify.
pub(super) const MAX_BODY_BYTES: u64 = 8 * 1024 * 1024;

/// The saved sign-in: `spotify.json` in the configuration folder.
#[derive(Debug, Default)]
pub struct Store {
    pub client_id: Option<String>,
    pub refresh_token: Option<String>,
    path: PathBuf,
}

impl Store {
    /// Reads the saved sign-in. A file that cannot be used gives an empty store.
    pub fn load(dir: &Path) -> Store {
        let path = dir.join(STORE_FILE);
        let mut bytes = Vec::new();
        let read = File::open(&path).and_then(|file| file.take(MAX_STORE_BYTES + 1).read_to_end(&mut bytes));
        let value = match read {
            Ok(_) if bytes.len() as u64 <= MAX_STORE_BYTES => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        let text = |key| value.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        Store { client_id: text("client_id"), refresh_token: text("refresh_token"), path }
    }

    /// Writes the file in one step, readable by its owner only.
    pub fn save(&self) -> io::Result<()> {
        static COUNTER: AtomicU32 = AtomicU32::new(0);

        let mut map = serde_json::Map::new();
        for (key, value) in [("client_id", &self.client_id), ("refresh_token", &self.refresh_token)] {
            if let Some(value) = value {
                map.insert(key.to_string(), Value::from(value.as_str()));
            }
        }
        let folder = self.path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        let temp = folder.join(format!(
            ".spotify-{}-{}.tmp",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temp)?;
        let written = file.write_all(Value::Object(map).to_string().as_bytes()).and_then(|()| file.sync_all());
        drop(file);
        let result = written.and_then(|()| fs::rename(&temp, &self.path));
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }
}

/// `text` with everything but the unreserved characters percent-encoded.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The reverse of [`encode`] for a query value, where `+` is a space.
fn decode(text: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16);
    let mut bytes = text.bytes();
    let mut out = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        match byte {
            b'+' => out.push(b' '),
            b'%' => {
                let mut ahead = bytes.clone();
                match (ahead.next().and_then(hex), ahead.next().and_then(hex)) {
                    (Some(high), Some(low)) => {
                        out.push((high * 16 + low) as u8);
                        bytes = ahead;
                    }
                    _ => out.push(b'%'),
                }
            }
            other => out.push(other),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `length` random characters from the unreserved set.
pub fn random_text(length: usize) -> Result<String, ApiError> {
    // Bytes at or above this would make the first characters likelier than the rest.
    let limit = 256 - 256 % UNRESERVED.len();
    let mut out = String::with_capacity(length);
    let mut bytes = [0u8; 64];
    while out.len() < length {
        getrandom::fill(&mut bytes).map_err(|_| ApiError::Other("no random numbers from the system".into()))?;
        let usable = bytes.iter().map(|&b| usize::from(b)).filter(|&b| b < limit);
        out.extend(usable.take(length - out.len()).map(|b| UNRESERVED[b % UNRESERVED.len()] as char));
    }
    Ok(out)
}

/// The PKCE challenge of a verifier.
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The page of Spotify's site that asks the user to allow the sign-in.
pub fn authorize_address(
    accounts: &str,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    verifier: &str,
) -> String {
    format!(
        "{accounts}/authorize?client_id={}&response_type=code&redirect_uri={}&state={}&scope={}\
         &code_challenge_method=S256&code_challenge={}",
        encode(client_id),
        encode(redirect_uri),
        encode(state),
        encode(SCOPES),
        encode(&challenge(verifier)),
    )
}

/// One sign-in in progress: the loopback port the browser comes back to.
pub struct Listener {
    socket: TcpListener,
    port: u16,
    state: String,
    verifier: String,
    authorize: String,
    started: Instant,
    timeout: Duration,
}

impl Listener {
    /// Listens on `port`, or on any free port when that one is taken.
    pub fn start(port: u16, accounts: &str, client_id: &str) -> Result<Listener, ApiError> {
        let cannot = |_| ApiError::Other("cannot listen for the browser".into());
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
            .map_err(cannot)?;
        socket.set_nonblocking(true).map_err(cannot)?;
        let port = socket.local_addr().map_err(cannot)?.port();
        let state = random_text(32)?;
        let verifier = random_text(64)?;
        let redirect = format!("http://127.0.0.1:{port}{REDIRECT_PATH}");
        let authorize = authorize_address(accounts, client_id, &redirect, &state, &verifier);
        Ok(Listener { socket, port, state, verifier, authorize, started: Instant::now(), timeout: SIGN_IN_TIMEOUT })
    }

    /// The short address that leads to Spotify, for opening by hand.
    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    pub fn authorize_address(&self) -> &str {
        &self.authorize
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}{REDIRECT_PATH}", self.port)
    }

    pub fn verifier(&self) -> &str {
        &self.verifier
    }

    /// Answers one waiting connection, if there is one. `None` while the sign-in goes
    /// on, then the code or the reason there is none.
    pub fn poll(&mut self) -> Option<Result<String, String>> {
        if let Ok((stream, _)) = self.socket.accept()
            && let Some(result) = self.answer(stream)
        {
            return Some(result);
        }
        (self.started.elapsed() >= self.timeout).then(|| Err("Sign-in timed out".to_string()))
    }

    fn answer(&self, mut stream: TcpStream) -> Option<Result<String, String>> {
        stream.set_nonblocking(false).ok()?;
        stream.set_write_timeout(Some(REQUEST_TIMEOUT)).ok()?;
        let request = read_request(&mut stream)?;
        let line = request.split(|&b| b == b'\n').next()?;
        let mut parts = std::str::from_utf8(line).ok()?.trim_end().split(' ');
        let (method, target) = (parts.next()?, parts.next().unwrap_or(""));
        if !parts.next().is_some_and(|version| version.starts_with("HTTP/")) {
            respond(&mut stream, "400 Bad Request", "", "Bad request.");
            return None;
        }
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if method == "GET" && path == "/" {
            let location = format!("Location: {}\r\n", self.authorize);
            respond(&mut stream, "302 Found", &location, "Continue at Spotify.");
            return None;
        }
        if method != "GET" || path != REDIRECT_PATH {
            respond(&mut stream, "404 Not Found", "", "Not found.");
            return None;
        }
        let value = |name: &str| {
            let pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs.into_iter().find(|(key, _)| *key == name).map(|(_, value)| decode(value))
        };
        if value("state").as_deref() != Some(self.state.as_str()) {
            respond(&mut stream, "400 Bad Request", "", "This is not the sign-in Ampline is waiting for.");
            return None;
        }
        if let Some(error) = value("error") {
            let message = if error == "access_denied" {
                "Spotify sign-in was refused".to_string()
            } else {
                format!("Spotify sign-in failed: {}", clean_name(&error))
            };
            respond(&mut stream, "200 OK", "", "The sign-in did not work. You can close this tab.");
            return Some(Err(message));
        }
        match value("code").filter(|code| !code.is_empty()) {
            Some(code) => {
                respond(&mut stream, "200 OK", "", "Signed in. You can close this tab and go back to Ampline.");
                Some(Ok(code))
            }
            None => {
                respond(&mut stream, "400 Bad Request", "", "Bad request.");
                None
            }
        }
    }
}

/// The request up to the end of its header, or as much of it as arrived in time.
fn read_request(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    while request.len() < MAX_REQUEST_BYTES && !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
            break;
        }
        let room = chunk.len().min(MAX_REQUEST_BYTES - request.len());
        match stream.read(&mut chunk[..room]) {
            Ok(0) | Err(_) => break,
            Ok(n) => request.extend_from_slice(&chunk[..n]),
        }
    }
    request.contains(&b'\n').then_some(request)
}

fn respond(stream: &mut TcpStream, status: &str, headers: &str, message: &str) {
    let body = format!("<!doctype html>\n<meta charset=\"utf-8\">\n<title>Ampline</title>\n<p>{message}</p>\n");
    let response = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.shutdown(Shutdown::Write);
    // Closing with unread bytes would reset the connection and lose the answer.
    let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
    let _ = io::copy(&mut stream.take(MAX_REQUEST_BYTES as u64 * 8), &mut io::sink());
}

/// Opens an address in the user's browser. Returns whether a program was started.
pub fn open_browser(url: &str) -> bool {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else {
        Command::new("xdg-open")
    };
    command.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            // Collects the process when it ends, without making the caller wait.
            thread::spawn(move || child.wait());
            true
        }
        Err(_) => false,
    }
}

/// What Spotify hands out for a code or a refresh token.
pub struct Tokens {
    pub access_token: String,
    pub expires_in: Duration,
    /// A new refresh token, which replaces the saved one.
    pub refresh_token: Option<String>,
}

/// Trades the code the browser brought back for tokens.
pub fn exchange(
    agent: &ureq::Agent,
    accounts: &str,
    client_id: &str,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<Tokens, ApiError> {
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id),
        ("code_verifier", verifier),
    ];
    token_call(agent, accounts, &form, Duration::from_secs(15), false)
}

/// A new access token. [`ApiError::SignedOut`] when the refresh token no longer works.
pub fn refresh(
    agent: &ureq::Agent,
    accounts: &str,
    client_id: &str,
    refresh_token: &str,
    timeout: Duration,
) -> Result<Tokens, ApiError> {
    let form = [("grant_type", "refresh_token"), ("refresh_token", refresh_token), ("client_id", client_id)];
    token_call(agent, accounts, &form, timeout, true)
}

fn token_call(
    agent: &ureq::Agent,
    accounts: &str,
    form: &[(&str, &str)],
    timeout: Duration,
    refreshing: bool,
) -> Result<Tokens, ApiError> {
    let response = agent
        .post(format!("{accounts}/api/token"))
        .config()
        .timeout_global(Some(timeout))
        .build()
        .send_form(form.iter().copied())
        .map_err(transport_error)?;
    let (status, retry_after, body) = read_answer(response)?;
    match status {
        429 => return Err(rate_limited(retry_after.as_deref())),
        500..=599 => return Err(ApiError::Network(format!("HTTP {status}"))),
        _ => {}
    }
    let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let text = |key| value.get(key).and_then(Value::as_str).filter(|s| !s.is_empty());
    if !(200..300).contains(&status) {
        return Err(match text("error") {
            Some("invalid_grant") if refreshing => ApiError::SignedOut,
            Some("invalid_grant") => ApiError::Other("the sign-in expired, try again".into()),
            Some("invalid_client") => ApiError::Other("wrong Client ID".into()),
            error => {
                let why = clean_name(text("error_description").or(error).unwrap_or(""));
                if why.is_empty() {
                    ApiError::Other(format!("sign-in failed (HTTP {status})"))
                } else {
                    ApiError::Other(format!("sign-in failed: {why}"))
                }
            }
        });
    }
    let (Some(access), Some(seconds)) = (text("access_token"), value.get("expires_in").and_then(Value::as_u64)) else {
        return Err(ApiError::Other("unexpected answer to the sign-in".into()));
    };
    Ok(Tokens {
        access_token: access.to_string(),
        expires_in: Duration::from_secs(seconds.min(24 * 3600)),
        refresh_token: text("refresh_token").map(str::to_string),
    })
}

/// The status, the `Retry-After` header and the body of an answer. A body that cannot
/// be read is an error only for a success: a failure is told by its status.
pub(super) fn read_answer(
    mut response: ureq::http::Response<ureq::Body>,
) -> Result<(u16, Option<String>, String), ApiError> {
    let status = response.status().as_u16();
    let retry_after = response.headers().get("Retry-After").and_then(|v| v.to_str().ok()).map(str::to_string);
    let body = match response.body_mut().with_config().limit(MAX_BODY_BYTES).read_to_string() {
        Ok(body) => body,
        Err(error) if (200..300).contains(&status) => return Err(transport_error(error)),
        Err(_) => String::new(),
    };
    Ok((status, retry_after, body))
}

pub(super) fn transport_error(error: ureq::Error) -> ApiError {
    match error {
        ureq::Error::BodyExceedsLimit(_) => ApiError::Other("the answer is too large".into()),
        ureq::Error::BadUri(_) | ureq::Error::Http(_) => ApiError::Other("the request could not be made".into()),
        other => ApiError::Network(other.to_string()),
    }
}

/// A 429 with the wait its `Retry-After` header asks for, at most an hour.
pub(super) fn rate_limited(retry_after: Option<&str>) -> ApiError {
    let seconds = match retry_after.map(str::trim) {
        Some(text) if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => {
            text.parse().unwrap_or(u64::MAX)
        }
        _ => 5,
    };
    ApiError::RateLimited(Duration::from_secs(seconds.min(3600)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIENT: &str = "3f9a1c0be27d4458a6c1f09d73e5b812";

    #[test]
    fn the_challenge_matches_the_example_of_rfc_7636() {
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn verifiers_and_states_are_random_unreserved_characters() {
        let (first, second) = (random_text(64).unwrap(), random_text(64).unwrap());
        assert_ne!(first, second);
        for text in [first, second, random_text(1000).unwrap()] {
            assert!(text.len() == 64 || text.len() == 1000);
            assert!(text.bytes().all(|b| UNRESERVED.contains(&b)), "{text}");
        }
    }

    #[test]
    fn the_authorize_address_carries_every_parameter_encoded() {
        let address = authorize_address("https://accounts.spotify.com", CLIENT, "http://127.0.0.1:8898/callback", "a b&c=d", "v");
        let (base, query) = address.split_once('?').unwrap();
        assert_eq!(base, "https://accounts.spotify.com/authorize");
        let pairs: Vec<(&str, &str)> = query.split('&').map(|p| p.split_once('=').unwrap()).collect();
        assert_eq!(
            pairs,
            [
                ("client_id", CLIENT),
                ("response_type", "code"),
                ("redirect_uri", "http%3A%2F%2F127.0.0.1%3A8898%2Fcallback"),
                ("state", "a%20b%26c%3Dd"),
                (
                    "scope",
                    "playlist-read-private%20playlist-read-collaborative%20user-library-read%20\
                     user-read-playback-state%20user-modify-playback-state"
                ),
                ("code_challenge_method", "S256"),
                ("code_challenge", challenge("v").as_str()),
            ]
        );
        assert_eq!(decode("a%20b%26c%3Dd+e%zz%"), "a b&c=d e%zz%");
    }

    fn listener() -> Listener {
        Listener::start(0, "https://accounts.example", CLIENT).unwrap()
    }

    /// Sends bytes to the listener and polls until the connection is closed. Returns
    /// what came back and what the listener yielded.
    fn visit(listener: &mut Listener, request: &[u8]) -> (String, Option<Result<String, String>>) {
        let port = listener.port;
        let request = request.to_vec();
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.write_all(&request).unwrap();
            stream.shutdown(Shutdown::Write).unwrap();
            let mut answer = String::new();
            let _ = stream.read_to_string(&mut answer);
            answer
        });
        let mut yielded = None;
        while !client.is_finished() {
            yielded = yielded.or_else(|| listener.poll());
            thread::sleep(Duration::from_millis(2));
        }
        (client.join().unwrap(), yielded)
    }

    fn get(listener: &mut Listener, target: &str) -> (String, Option<Result<String, String>>) {
        visit(listener, format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes())
    }

    #[test]
    fn only_the_callback_with_the_right_state_ends_the_sign_in() {
        let mut listener = listener();
        assert_eq!(listener.poll(), None);
        let state = listener.state.clone();
        for (target, status) in [
            ("/callback?code=abc&state=wrong".to_string(), "400"),
            ("/callback?code=abc".to_string(), "400"),
            ("/callback?error=access_denied&state=wrong".to_string(), "400"),
            (format!("/callback?state={state}"), "400"),
            (format!("/other?code=abc&state={state}"), "404"),
            (format!("/callback/x?code=abc&state={state}"), "404"),
            ("/favicon.ico".to_string(), "404"),
        ] {
            let (answer, yielded) = get(&mut listener, &target);
            assert!(answer.starts_with(&format!("HTTP/1.1 {status}")), "{target}: {answer}");
            assert_eq!(yielded, None, "{target}");
        }
        let post = format!("POST /callback?code=abc&state={state} HTTP/1.1\r\n\r\n");
        assert!(visit(&mut listener, post.as_bytes()).0.starts_with("HTTP/1.1 404"));
        for garbage in [&b"\x00\xff\xfe\r\n\r\n"[..], b"hello", b"GET\r\n\r\n", &[b'a'; 20_000]] {
            assert_eq!(visit(&mut listener, garbage).1, None);
        }

        let (answer, yielded) = get(&mut listener, "/");
        assert!(answer.starts_with("HTTP/1.1 302"), "{answer}");
        assert!(answer.contains(&format!("Location: {}\r\n", listener.authorize_address())), "{answer}");
        assert_eq!(yielded, None);

        let (answer, yielded) = get(&mut listener, &format!("/callback?code=a%2Bb&state={state}"));
        assert!(answer.starts_with("HTTP/1.1 200") && answer.contains("close this tab"), "{answer}");
        assert_eq!(yielded, Some(Ok("a+b".to_string())));
    }

    #[test]
    fn a_refused_sign_in_is_reported() {
        let mut listener = listener();
        let state = listener.state.clone();
        let (answer, yielded) = get(&mut listener, &format!("/callback?error=access_denied&state={state}"));
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert_eq!(yielded, Some(Err("Spotify sign-in was refused".to_string())));
    }

    #[test]
    fn the_listener_gives_up_after_its_timeout() {
        let mut listener = listener();
        assert_eq!(listener.timeout, Duration::from_secs(300));
        listener.timeout = Duration::from_millis(20);
        thread::sleep(Duration::from_millis(30));
        assert_eq!(listener.poll(), Some(Err("Sign-in timed out".to_string())));
    }

    #[test]
    fn a_silent_client_cannot_hold_the_listener() {
        let mut listener = listener();
        let _silent = TcpStream::connect(("127.0.0.1", listener.port)).unwrap();
        thread::sleep(Duration::from_millis(20));
        let begun = Instant::now();
        assert_eq!(listener.poll(), None);
        assert!(begun.elapsed() < Duration::from_secs(3));
        let state = listener.state.clone();
        let (_, yielded) = get(&mut listener, &format!("/callback?code=abc&state={state}"));
        assert_eq!(yielded, Some(Ok("abc".to_string())));
    }

    #[test]
    fn a_taken_port_is_replaced_and_dropping_frees_the_port() {
        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let listener = Listener::start(port, "https://accounts.example", CLIENT).unwrap();
        assert_ne!(listener.port, port);
        assert_eq!(listener.address(), format!("http://127.0.0.1:{}/", listener.port));
        assert!(listener.authorize_address().contains(&encode(&listener.redirect_uri())));
        let used = listener.port;
        assert!(TcpListener::bind(("127.0.0.1", used)).is_err());
        drop(listener);
        TcpListener::bind(("127.0.0.1", used)).unwrap();
        drop(taken);
        assert_eq!(Listener::start(port, "https://accounts.example", CLIENT).unwrap().port, port);
    }

    #[test]
    fn the_store_round_trips_and_tolerates_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("config");
        let mut store = Store::load(&folder);
        assert_eq!((store.client_id.clone(), store.refresh_token.clone()), (None, None));
        store.client_id = Some(CLIENT.to_string());
        store.save().unwrap();
        store.refresh_token = Some("secret".to_string());
        store.save().unwrap();
        let loaded = Store::load(&folder);
        assert_eq!(loaded.client_id.as_deref(), Some(CLIENT));
        assert_eq!(loaded.refresh_token.as_deref(), Some("secret"));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(folder.join(STORE_FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let oversized = format!("{{\"client_id\":\"{CLIENT}\"}}{}", " ".repeat(70_000));
        for bad in ["", "garbage", "[1,2]", "{\"client_id\":5}", oversized.as_str()] {
            fs::write(folder.join(STORE_FILE), bad).unwrap();
            let store = Store::load(&folder);
            assert_eq!((store.client_id, store.refresh_token), (None, None), "{}", bad.len());
        }
    }
}
