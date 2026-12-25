//! Internet radio: HTTP and ICY (SHOUTcast) streams as a decoder source.
//!
//! Plain `http` is spoken by hand as HTTP/1.0, because legacy servers answer `ICY 200 OK`, which
//! HTTP clients reject. `https` goes through `ureq`. Redirects and station playlists are followed
//! here for both.

use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use symphonia::core::io::MediaSource;

use crate::core::Location;
use crate::playlist::files::{self, PlaylistFormat};
use crate::playlist::tags::clean_text;

const USER_AGENT: &str = concat!("ampline/", env!("CARGO_PKG_VERSION"));
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HEADER_LINES: usize = 100;
const MAX_METAINT: usize = 1024 * 1024;
const MAX_PLAYLIST_BYTES: usize = 256 * 1024;
const MAX_TITLE_CHARS: usize = 512;
const MAX_NAME_CHARS: usize = 256;

/// Limits for one stream connection.
#[derive(Clone, Debug)]
pub struct StreamOptions {
    /// Time allowed to resolve the host and connect.
    pub connect_timeout: Duration,
    /// Longest wait without any data. Also bounds the whole response header and a station playlist.
    pub read_timeout: Duration,
    /// Redirects followed for each URL.
    pub max_redirects: u32,
    /// Station playlists (M3U or PLS) followed to reach the real stream.
    pub max_playlist_hops: u32,
}

impl Default for StreamOptions {
    fn default() -> Self {
        StreamOptions {
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(15),
            max_redirects: 5,
            max_playlist_hops: 3,
        }
    }
}

/// An opened stream, ready to hand to the decoder.
pub struct Stream {
    /// The audio bytes, with ICY metadata removed. Not seekable and of unknown length.
    pub source: Box<dyn MediaSource>,
    /// Probe hint derived from the content type or the URL path.
    pub extension: Option<String>,
    /// Content type as sent, lower case, without parameters.
    pub mime: Option<String>,
    /// The station name (`icy-name`), cleaned.
    pub name: Option<String>,
    /// The advertised bitrate (`icy-br`).
    pub bitrate_kbps: Option<u32>,
    /// A message each time `StreamTitle` changes.
    pub titles: Receiver<String>,
    /// The final URL after redirects and playlist hops.
    pub url: String,
}

/// Connects to an `http` or `https` URL, following redirects and station playlists.
pub fn open(url: &str, options: &StreamOptions) -> anyhow::Result<Stream> {
    let mut url = Url::parse(url)?;
    let mut redirects = 0;
    let mut hops = 0;
    loop {
        let response = request(&url, options).with_context(|| format!("cannot open {}", url.full))?;
        match response.status {
            200 => {}
            301 | 302 | 303 | 307 | 308 => {
                if redirects >= options.max_redirects {
                    bail!("too many redirects at {}", url.full);
                }
                redirects += 1;
                let target = response.header("location").context("redirect without a Location header")?;
                url = url.join(&decode_text(target))?;
                continue;
            }
            status => bail!("server answered with status {status} for {}", url.full),
        }

        let mime = response.header("content-type").and_then(|value| {
            let value = decode_text(value);
            let essence = value.split(';').next().unwrap_or("");
            Some(clean_text(essence).to_ascii_lowercase()).filter(|mime| !mime.is_empty())
        });
        let path_ext = url.extension();
        if is_playlist(mime.as_deref(), path_ext.as_deref()) {
            if hops >= options.max_playlist_hops {
                bail!("too many nested station playlists at {}", url.full);
            }
            hops += 1;
            let body = read_playlist(response.body, options.read_timeout)
                .with_context(|| format!("cannot read the station playlist {}", url.full))?;
            url = Url::parse(&first_entry(&body, mime.as_deref(), path_ext.as_deref())?)?;
            redirects = 0;
            continue;
        }
        if let Some(mime) = &mime
            && !mime.starts_with("audio/")
            && mime != "application/ogg"
            && mime != "application/octet-stream"
        {
            bail!("not an audio stream (content type {mime}): {}", url.full);
        }
        return stream(response, mime, path_ext, url.full);
    }
}

fn stream(
    response: Response,
    mime: Option<String>,
    path_ext: Option<String>,
    url: String,
) -> anyhow::Result<Stream> {
    let metaint = match response.header("icy-metaint") {
        None => 0,
        Some(value) => {
            let text = decode_text(value);
            match text.trim().parse::<usize>() {
                Ok(metaint) if metaint <= MAX_METAINT => metaint,
                _ => bail!("server sent an invalid icy-metaint: {}", clean_capped(&text, 32)),
            }
        }
    };
    let name = response
        .header("icy-name")
        .map(|value| clean_capped(&decode_text(value), MAX_NAME_CHARS))
        .filter(|name| !name.is_empty());
    let bitrate_kbps = response.header("icy-br").and_then(|value| {
        let text = decode_text(value);
        text.split(',').next()?.trim().parse().ok().filter(|&kbps| kbps > 0)
    });
    let extension = mime.as_deref().and_then(extension_for_mime).or_else(|| {
        let ext = path_ext.as_deref()?;
        match ext {
            "mp3" => Some("mp3"),
            "aac" | "aacp" => Some("aac"),
            "ogg" | "oga" => Some("ogg"),
            "flac" => Some("flac"),
            _ => None,
        }
    });

    let (sender, titles) = mpsc::channel();
    let body: Box<dyn Read + Send> = match metaint {
        0 => response.body,
        _ => Box::new(IcyReader::new(response.body, metaint, sender)),
    };
    Ok(Stream {
        source: Box::new(StreamSource { inner: Mutex::new(body), failed: None }),
        extension: extension.map(str::to_string),
        mime,
        name,
        bitrate_kbps,
        titles,
        url,
    })
}

fn extension_for_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "audio/mpeg" | "audio/mp3" | "audio/x-mpeg" | "audio/x-mp3" => Some("mp3"),
        "audio/aac" | "audio/aacp" | "audio/x-aac" => Some("aac"),
        "audio/ogg" | "audio/x-ogg" | "audio/vorbis" | "application/ogg" => Some("ogg"),
        "audio/flac" | "audio/x-flac" => Some("flac"),
        _ => None,
    }
}

fn is_playlist(mime: Option<&str>, path_ext: Option<&str>) -> bool {
    let by_mime = mime.is_some_and(|mime| {
        mime.starts_with("text/")
            || matches!(
                mime,
                "audio/x-scpls"
                    | "audio/scpls"
                    | "audio/x-mpegurl"
                    | "audio/mpegurl"
                    | "application/pls+xml"
                    | "application/vnd.apple.mpegurl"
                    | "application/x-mpegurl"
            )
    });
    by_mime || matches!(path_ext, Some("pls" | "m3u" | "m3u8"))
}

fn read_playlist(mut body: Box<dyn Read + Send>, timeout: Duration) -> anyhow::Result<Vec<u8>> {
    let start = Instant::now();
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        match body.read(&mut chunk) {
            Ok(0) => return Ok(bytes),
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
        if bytes.len() > MAX_PLAYLIST_BYTES {
            bail!("station playlist is larger than 256 KiB");
        }
        if start.elapsed() > timeout {
            bail!("timed out reading the station playlist");
        }
    }
}

/// The first URL of a station playlist.
fn first_entry(body: &[u8], mime: Option<&str>, path_ext: Option<&str>) -> anyhow::Result<String> {
    if body.windows(7).any(|w| w == b"#EXT-X-") {
        bail!("HLS streams are not supported");
    }
    let text = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body).trim_ascii_start();
    // A web page is not a playlist, even when one of its lines looks like a URL.
    if text.starts_with(b"<") {
        bail!("the URL is a web page, not a stream or playlist");
    }
    let pls = text.get(..10).is_some_and(|head| head.eq_ignore_ascii_case(b"[playlist]"))
        || path_ext == Some("pls")
        || mime.is_some_and(|mime| mime.contains("pls"));
    let format = if pls { PlaylistFormat::Pls } else { PlaylistFormat::M3u };
    files::parse(body, format, Path::new(""))
        .into_iter()
        .find_map(|item| match item.location {
            Location::Url(url) => Some(url),
            Location::File(_) | Location::Spotify(_) => None,
        })
        .ok_or_else(|| anyhow!("no stream URL in the station playlist"))
}

/// A validated `http` or `https` URL.
struct Url {
    full: String,
    https: bool,
    /// Host and optional port, without user information.
    authority: String,
    /// Path and query, starting with `/`.
    target: String,
}

impl Url {
    fn parse(text: &str) -> anyhow::Result<Url> {
        if text.chars().any(|c| c.is_control() || c.is_whitespace()) {
            bail!("URL contains whitespace or control characters");
        }
        let (scheme, rest) = text.split_once("://").context("only http and https URLs are supported")?;
        let https = if scheme.eq_ignore_ascii_case("https") {
            true
        } else if scheme.eq_ignore_ascii_case("http") {
            false
        } else {
            bail!("only http and https URLs are supported");
        };
        let rest = rest.split('#').next().unwrap_or("");
        let (authority, target) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
        if authority.is_empty() || authority.starts_with(':') {
            bail!("URL has no host");
        }
        let slash = if target.starts_with('/') { "" } else { "/" };
        Ok(Url {
            full: text.to_string(),
            https,
            authority: authority.to_string(),
            target: format!("{slash}{}", escape_non_ascii(target)),
        })
    }

    fn scheme(&self) -> &'static str {
        if self.https { "https" } else { "http" }
    }

    /// Resolves a `Location` header against this URL.
    fn join(&self, location: &str) -> anyhow::Result<Url> {
        let location = location.trim();
        let has_scheme = location.split_once(':').is_some_and(|(scheme, _)| {
            !scheme.is_empty() && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
        });
        if has_scheme {
            return Url::parse(location);
        }
        if location.starts_with("//") {
            return Url::parse(&format!("{}:{location}", self.scheme()));
        }
        let base = self.target.split('?').next().unwrap_or("/");
        let target = if location.starts_with('/') {
            location.to_string()
        } else if location.is_empty() || location.starts_with(['?', '#']) {
            format!("{base}{location}")
        } else {
            let folder = &base[..base.rfind('/').map_or(0, |i| i + 1)];
            let (path, query) = location.split_at(location.find(['?', '#']).unwrap_or(location.len()));
            format!("{}{query}", remove_dot_segments(&format!("{folder}{path}")))
        };
        Url::parse(&format!("{}://{}{target}", self.scheme(), self.authority))
    }

    /// Lower-case extension of the last path segment.
    fn extension(&self) -> Option<String> {
        let path = self.target.split('?').next()?;
        let (_, ext) = path.rsplit('/').next()?.rsplit_once('.')?;
        Some(ext.to_ascii_lowercase())
    }

    /// Host and port to connect to.
    fn host_port(&self) -> anyhow::Result<(&str, u16)> {
        let (host, port) = if let Some(rest) = self.authority.strip_prefix('[') {
            let (host, after) = rest.split_once(']').context("malformed IPv6 address in URL")?;
            (host, after.strip_prefix(':').unwrap_or(after))
        } else {
            self.authority.split_once(':').unwrap_or((&self.authority, ""))
        };
        let port = match port {
            "" => 80,
            port => port.parse().context("invalid port in URL")?,
        };
        Ok((host, port))
    }
}

fn escape_non_ascii(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii() {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn remove_dot_segments(path: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut segments = path.split('/').skip(1).peekable();
    while let Some(segment) = segments.next() {
        match segment {
            "." | ".." => {
                if segment == ".." {
                    kept.pop();
                }
                if segments.peek().is_none() {
                    kept.push("");
                }
            }
            segment => kept.push(segment),
        }
    }
    format!("/{}", kept.join("/"))
}

/// A response whose header has been read.
struct Response {
    status: u16,
    /// Names in lower case.
    headers: Vec<(String, Vec<u8>)>,
    body: Box<dyn Read + Send>,
}

impl Response {
    fn header(&self, name: &str) -> Option<&[u8]> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_slice())
    }
}

fn request(url: &Url, options: &StreamOptions) -> anyhow::Result<Response> {
    if url.https { request_https(url, options) } else { request_http(url, options) }
}

fn request_https(url: &Url, options: &StreamOptions) -> anyhow::Result<Response> {
    let connect = Some(at_least_a_millisecond(options.connect_timeout));
    let read = Some(at_least_a_millisecond(options.read_timeout));
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_idle_connections(0)
        .max_response_header_size(MAX_HEADER_BYTES)
        .user_agent(USER_AGENT)
        .accept_encoding("identity")
        .timeout_resolve(connect)
        .timeout_connect(connect)
        .timeout_send_request(read)
        .timeout_recv_response(read)
        .timeout_per_read(read)
        .timeout_per_write(read)
        .build()
        .new_agent();
    let target = format!("https://{}{}", url.authority, url.target);
    let response = agent.get(&target).header("Icy-MetaData", "1").call()?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| (name.as_str().to_ascii_lowercase(), value.as_bytes().to_vec()))
        .collect();
    Ok(Response { status, headers, body: Box::new(response.into_body().into_reader()) })
}

fn request_http(url: &Url, options: &StreamOptions) -> anyhow::Result<Response> {
    let (host, port) = url.host_port()?;
    let socket = connect(host, port, options.connect_timeout)?;
    let timeout = at_least_a_millisecond(options.read_timeout);
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    let request = format!(
        "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: {USER_AGENT}\r\nAccept: */*\r\n\
         Icy-MetaData: 1\r\nConnection: close\r\n\r\n",
        url.target, url.authority
    );
    (&socket).write_all(request.as_bytes()).context("cannot send the request")?;

    let deadline = Instant::now().checked_add(timeout);
    let mut reader = BufReader::new(Socket { socket, timeout, deadline });
    let mut budget = MAX_HEADER_BYTES;
    let status_line = read_line(&mut reader, &mut budget)?;
    let mut words = status_line.split(|b| *b == b' ').filter(|word| !word.is_empty());
    let protocol = words.next().unwrap_or_default();
    let icy = protocol == b"ICY";
    if !icy && !protocol.starts_with(b"HTTP/") {
        bail!("server did not answer with HTTP");
    }
    let status = words
        .next()
        .and_then(|word| std::str::from_utf8(word).ok()?.parse().ok())
        .context("malformed status line")?;

    let mut headers = Vec::new();
    for lines in 0.. {
        let line = read_line(&mut reader, &mut budget)?;
        if line.is_empty() {
            break;
        }
        if lines >= MAX_HEADER_LINES {
            bail!("response has too many header lines");
        }
        if let Some(colon) = line.iter().position(|&b| b == b':') {
            let name = String::from_utf8_lossy(&line[..colon]).trim().to_ascii_lowercase();
            headers.push((name, line[colon + 1..].trim_ascii().to_vec()));
        }
    }
    let socket = reader.get_mut();
    socket.deadline = None;
    socket.socket.set_read_timeout(Some(timeout))?;

    let mut response = Response { status, headers, body: Box::new(io::empty()) };
    if response.header("transfer-encoding").is_some_and(|v| !v.eq_ignore_ascii_case(b"identity")) {
        bail!("server used a transfer encoding that HTTP/1.0 does not allow");
    }
    let length = response
        .header("content-length")
        .filter(|_| !icy)
        .and_then(|value| std::str::from_utf8(value).ok()?.parse::<u64>().ok());
    response.body = match length {
        Some(remaining) => Box::new(LengthLimited { inner: reader, remaining }),
        None => Box::new(reader),
    };
    Ok(response)
}

/// Reads one header line without its line ending, taking its size from `budget`.
fn read_line(reader: &mut impl BufRead, budget: &mut usize) -> anyhow::Result<Vec<u8>> {
    let mut line = Vec::new();
    reader.take(*budget as u64).read_until(b'\n', &mut line).context("cannot read the response header")?;
    *budget -= line.len();
    if line.pop() != Some(b'\n') {
        if *budget == 0 {
            bail!("response header is larger than 64 KiB");
        }
        bail!("connection closed inside the response header");
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(line)
}

fn at_least_a_millisecond(duration: Duration) -> Duration {
    duration.max(Duration::from_millis(1))
}

fn connect(host: &str, port: u16, timeout: Duration) -> anyhow::Result<TcpStream> {
    let start = Instant::now();
    // Name resolution has no timeout of its own, so it runs on a thread that can be abandoned.
    let (sender, receiver) = mpsc::channel();
    let name = host.to_string();
    thread::Builder::new().name("resolve".to_string()).spawn(move || {
        let found = (name.as_str(), port).to_socket_addrs().map(Iterator::collect::<Vec<SocketAddr>>);
        let _ = sender.send(found);
    })?;
    let addresses = receiver
        .recv_timeout(timeout)
        .map_err(|_| anyhow!("timed out resolving {host}"))?
        .with_context(|| format!("cannot resolve {host}"))?;

    let mut last = None;
    for (index, address) in addresses.iter().enumerate() {
        // Each address gets an equal share of what is left, so a silent one cannot use it all.
        let left = timeout.saturating_sub(start.elapsed());
        let share = left / u32::try_from(addresses.len() - index).unwrap_or(u32::MAX);
        match TcpStream::connect_timeout(address, at_least_a_millisecond(share)) {
            Ok(socket) => return Ok(socket),
            Err(error) => last = Some(error),
        }
    }
    match last {
        Some(error) => Err(error).with_context(|| format!("cannot connect to {host}:{port}")),
        None => bail!("no address for {host}"),
    }
}

/// A TCP stream whose reads fail with `TimedOut`, optionally also at a fixed deadline.
struct Socket {
    socket: TcpStream,
    timeout: Duration,
    deadline: Option<Instant>,
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(deadline) = self.deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.socket.set_read_timeout(Some(at_least_a_millisecond(left.min(self.timeout))))?;
        }
        self.socket.read(buf).map_err(|error| match error.kind() {
            io::ErrorKind::WouldBlock => io::ErrorKind::TimedOut.into(),
            _ => error,
        })
    }
}

/// A body with a declared length: ends there, and reports a connection that closes early.
struct LengthLimited<R> {
    inner: R,
    remaining: u64,
}

impl<R: Read> Read for LengthLimited<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let limit = usize::try_from(self.remaining).map_or(buf.len(), |left| left.min(buf.len()));
        if limit == 0 {
            return Ok(0);
        }
        let n = self.inner.read(&mut buf[..limit])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}

/// The decoder's view of a stream. An error is final: every later read fails too.
struct StreamSource {
    /// The mutex makes the reader `Sync`; it is only reached through `&mut self`.
    inner: Mutex<Box<dyn Read + Send>>,
    failed: Option<io::ErrorKind>,
}

impl Read for StreamSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(kind) = self.failed {
            return Err(kind.into());
        }
        let inner = self.inner.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.read(buf).inspect_err(|error| {
            if error.kind() != io::ErrorKind::Interrupted {
                self.failed = Some(error.kind());
            }
        })
    }
}

impl Seek for StreamSource {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "a stream cannot seek"))
    }
}

impl MediaSource for StreamSource {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

/// Removes interleaved ICY metadata from a byte stream. Public so it can be tested alone.
pub struct IcyReader<R: Read> {
    inner: R,
    metaint: usize,
    /// Audio bytes left before the next metadata length byte.
    until_metadata: usize,
    titles: Sender<String>,
    last_title: Option<String>,
    failed: Option<io::ErrorKind>,
}

impl<R: Read> IcyReader<R> {
    /// `metaint` is the number of audio bytes between metadata blocks; 0 means there are none.
    /// Titles are sent to `titles` when they change.
    pub fn new(inner: R, metaint: usize, titles: Sender<String>) -> IcyReader<R> {
        IcyReader { inner, metaint, until_metadata: metaint, titles, last_title: None, failed: None }
    }

    /// Consumes one metadata block. False when the stream ended cleanly before it.
    fn read_metadata(&mut self) -> io::Result<bool> {
        let mut length = [0];
        loop {
            match self.inner.read(&mut length) {
                Ok(0) => return Ok(false),
                Ok(_) => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        let mut block = [0; 255 * 16];
        let block = &mut block[..usize::from(length[0]) * 16];
        self.inner.read_exact(block)?;
        if let Some(title) = parse_stream_title(block)
            && self.last_title.as_ref() != Some(&title)
        {
            // Nobody listening is not a reason to stop the audio.
            let _ = self.titles.send(title.clone());
            self.last_title = Some(title);
        }
        Ok(true)
    }
}

impl<R: Read> Read for IcyReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(kind) = self.failed {
            return Err(kind.into());
        }
        if self.metaint == 0 {
            return self.inner.read(buf);
        }
        if buf.is_empty() {
            return Ok(0);
        }
        if self.until_metadata == 0 {
            match self.read_metadata() {
                Ok(true) => self.until_metadata = self.metaint,
                Ok(false) => return Ok(0),
                Err(error) => {
                    // The position inside the block is lost, so the stream cannot continue.
                    self.failed = Some(error.kind());
                    return Err(error);
                }
            }
        }
        let limit = buf.len().min(self.until_metadata);
        let n = self.inner.read(&mut buf[..limit])?;
        self.until_metadata -= n;
        Ok(n)
    }
}

/// Extracts the `StreamTitle` value from one metadata block, cleaned. None when absent or empty.
pub fn parse_stream_title(block: &[u8]) -> Option<String> {
    const KEY: &[u8] = b"StreamTitle='";
    let start = block.windows(KEY.len()).position(|w| w == KEY)? + KEY.len();
    let rest = &block[start..];
    let ends = || (0..rest.len()).filter(|&i| rest[i..].starts_with(b"';"));
    // Titles may hold apostrophes and even `';`, so the value ends where the next field starts,
    // or else at the last `';`.
    let next_field = |i: &usize| {
        let after = &rest[i + 2..];
        let name = after.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        name > 0 && after[name..].starts_with(b"='")
    };
    let end = ends().find(next_field).or_else(|| ends().next_back())?;
    Some(clean_capped(&decode_text(&rest[..end]), MAX_TITLE_CHARS)).filter(|title| !title.is_empty())
}

/// UTF-8, or Windows-1252 when the bytes are not valid UTF-8.
fn decode_text(bytes: &[u8]) -> String {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', //
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => bytes
            .iter()
            .map(|&b| match b {
                0x80..=0x9f => HIGH[usize::from(b - 0x80)],
                _ => char::from(b),
            })
            .collect(),
    }
}

/// Makes server text safe to draw and limits its length.
fn clean_capped(text: &str, max_chars: usize) -> String {
    let mut text = clean_text(text);
    if let Some((end, _)) = text.char_indices().nth(max_chars) {
        text.truncate(end);
        text.truncate(text.trim_end().len());
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const BOUND: Duration = Duration::from_secs(5);

    fn options() -> StreamOptions {
        StreamOptions {
            connect_timeout: Duration::from_millis(500),
            read_timeout: Duration::from_millis(400),
            ..StreamOptions::default()
        }
    }

    /// Serves `respond(request path)` for every connection; returns the base URL.
    fn serve(respond: impl Fn(&str) -> Vec<u8> + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { break };
                let request = read_request(&mut socket);
                let path = request.split(' ').nth(1).unwrap_or("").to_string();
                let _ = socket.write_all(&respond(&path));
            }
        });
        base
    }

    fn read_request(socket: &mut TcpStream) -> String {
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") && socket.read(&mut byte).unwrap_or(0) == 1 {
            request.push(byte[0]);
        }
        String::from_utf8_lossy(&request).into_owned()
    }

    fn reply(head: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!("{}\r\n\r\n", head.replace('\n', "\r\n")).into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn fixed(head: &'static str, body: &'static [u8]) -> String {
        serve(move |_| reply(head, body))
    }

    fn block(text: &[u8]) -> Vec<u8> {
        let units = text.len().div_ceil(16);
        let mut out = vec![units as u8];
        out.extend_from_slice(text);
        out.resize(1 + units * 16, 0);
        out
    }

    /// Audio 0..40 in chunks of 8 with metadata between them, and the titles it carries.
    fn icy_body() -> (Vec<u8>, Vec<u8>, Vec<String>) {
        let audio: Vec<u8> = (0..40).collect();
        let metadata: [&[u8]; 5] = [
            b"StreamTitle='Guns N' Roses - Sweet Child O' Mine';StreamUrl='';",
            b"",
            b"StreamTitle='Guns N' Roses - Sweet Child O' Mine';",
            b"StreamTitle='Beyonc\xe9 \x96 Halo';",
            b"StreamTitle='\x1b[2JLast';",
        ];
        let mut body = Vec::new();
        for (chunk, meta) in audio.chunks(8).zip(metadata) {
            body.extend_from_slice(chunk);
            body.extend(block(meta));
        }
        let titles = ["Guns N' Roses - Sweet Child O' Mine", "Beyoncé – Halo", "Last"];
        (body, audio, titles.map(String::from).to_vec())
    }

    fn drain(mut reader: impl Read, buffer: usize) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut chunk = vec![0; buffer];
        loop {
            match reader.read(&mut chunk)? {
                0 => return Ok(out),
                n => out.extend_from_slice(&chunk[..n]),
            }
        }
    }

    fn error_of(url: &str) -> String {
        let start = Instant::now();
        let error = open(url, &options()).err().expect("open should fail");
        assert!(start.elapsed() < BOUND, "took {:?}", start.elapsed());
        format!("{error:#}")
    }

    struct OneByte<R>(R);

    impl<R: Read> Read for OneByte<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let limit = buf.len().min(1);
            self.0.read(&mut buf[..limit])
        }
    }

    #[test]
    fn icy_reader_handles_any_read_size() {
        let (body, audio, titles) = icy_body();
        for (buffer, short) in [(1, false), (3, false), (4096, false), (1, true), (4096, true)] {
            let (sender, receiver) = mpsc::channel();
            let inner: Box<dyn Read> =
                if short { Box::new(OneByte(body.as_slice())) } else { Box::new(body.as_slice()) };
            assert_eq!(drain(IcyReader::new(inner, 8, sender), buffer).unwrap(), audio);
            assert_eq!(receiver.try_iter().collect::<Vec<_>>(), titles);
        }
    }

    #[test]
    fn icy_reader_ignores_a_gone_receiver_and_reports_truncation() {
        let (body, audio, _) = icy_body();
        let (sender, receiver) = mpsc::channel();
        drop(receiver);
        assert_eq!(drain(IcyReader::new(body.as_slice(), 8, sender), 16).unwrap(), audio);

        let (sender, _receiver) = mpsc::channel();
        let mut reader = IcyReader::new(&b"abcd\x05short"[..], 4, sender);
        let mut buffer = [0; 16];
        assert_eq!(reader.read(&mut buffer).unwrap(), 4);
        for _ in 0..2 {
            assert_eq!(reader.read(&mut buffer).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        }
    }

    #[test]
    fn stream_titles_are_parsed_and_cleaned() {
        let title = |b: &[u8]| parse_stream_title(b);
        assert_eq!(title(b"StreamTitle='a';b';\0\0").as_deref(), Some("a';b"));
        assert_eq!(title(b"StreamTitle='x';StreamUrl='y';").as_deref(), Some("x"));
        assert_eq!(title(b"StreamTitle='';StreamUrl='';"), None);
        assert_eq!(title(b"StreamTitle='cut off"), None);
        assert_eq!(title(b"StreamUrl='';"), None);
        let long = format!("StreamTitle='{}';", "é".repeat(600));
        assert_eq!(title(long.as_bytes()).unwrap().chars().count(), 512);
    }

    #[test]
    fn plays_a_stream_with_metadata() {
        let (body, audio, titles) = icy_body();
        let base = serve(move |_| {
            reply(
                "HTTP/1.1 200 OK\nContent-Type: Audio/MPEG; x=1\nicy-name:  My\u{1b}[1m Radio \n\
                 icy-br: 128, 128\nicy-metaint: 8",
                &body,
            )
        });
        let mut stream = open(&format!("{base}/live"), &options()).unwrap();
        assert_eq!(stream.mime.as_deref(), Some("audio/mpeg"));
        assert_eq!(stream.extension.as_deref(), Some("mp3"));
        assert_eq!(stream.name.as_deref(), Some("My Radio"));
        assert_eq!(stream.bitrate_kbps, Some(128));
        assert_eq!(stream.url, format!("{base}/live"));
        assert!(!stream.source.is_seekable());
        assert_eq!(stream.source.byte_len(), None);
        assert_eq!(stream.source.seek(SeekFrom::Start(0)).unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert_eq!(drain(&mut stream.source, 5).unwrap(), audio);
        assert_eq!(stream.titles.try_iter().collect::<Vec<_>>(), titles);
    }

    #[test]
    fn sends_the_expected_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://user:pw@{}/a%20b/é?q=1#frag", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let request = read_request(&mut socket);
            socket.write_all(&reply("HTTP/1.0 200 OK\nContent-Type: audio/aacp", b"x")).unwrap();
            request
        });
        assert_eq!(open(&url, &options()).unwrap().extension.as_deref(), Some("aac"));
        let request = server.join().unwrap();
        assert!(request.starts_with("GET /a%20b/%C3%A9?q=1 HTTP/1.0\r\n"), "{request}");
        assert!(request.contains("\r\nIcy-MetaData: 1\r\n"));
        assert!(request.contains(&format!("\r\nUser-Agent: {USER_AGENT}\r\n")));
        assert!(!request.contains("user:pw"));
    }

    #[test]
    fn plays_a_stream_without_metadata_and_a_legacy_status_line() {
        for head in [
            "HTTP/1.0 200 OK\nContent-Type: application/ogg",
            "ICY 200 OK\ncontent-type:audio/ogg\nicy-metaint:0",
            "HTTP/1.1 200 OK\nContent-Type: audio/ogg\nContent-Length: 10",
        ] {
            let url = fixed(head, b"0123456789");
            let stream = open(&url, &options()).unwrap();
            assert_eq!(stream.extension.as_deref(), Some("ogg"));
            assert_eq!(drain(stream.source, 3).unwrap(), b"0123456789");
        }
    }

    #[test]
    fn malformed_metaint_is_an_error() {
        for value in ["-1", "abc", "1048577", "99999999999999999999999", "", "8.5"] {
            let url = serve(move |_| {
                reply(&format!("ICY 200 OK\ncontent-type: audio/mpeg\nicy-metaint: {value}"), b"data")
            });
            assert!(error_of(&url).contains("icy-metaint"), "{value}");
        }
    }

    #[test]
    fn broken_connections_end_in_an_error_or_end_of_stream() {
        // A metadata block that promises more than is sent.
        let url = fixed("ICY 200 OK\nicy-metaint: 4", b"abcd\x10StreamTitle='");
        let stream = open(&url, &options()).unwrap();
        assert!(drain(stream.source, 64).is_err());

        let url = fixed("ICY 200 OK\nicy-metaint: 100", b"abcd");
        assert_eq!(drain(open(&url, &options()).unwrap().source, 64).unwrap(), b"abcd");

        let url = fixed("HTTP/1.0 200 OK\nContent-Type: audio/mpeg\nContent-Length: 100", b"abcd");
        let error = drain(open(&url, &options()).unwrap().source, 64).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);

        for partial in [&b""[..], b"HTTP/1.0 200 OK\r\nContent-", b"garbage\r\n\r\n"] {
            let url = serve(move |_| partial.to_vec());
            error_of(&url);
        }
    }

    #[test]
    fn a_stalled_stream_times_out_and_stays_failed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            socket.write_all(&reply("ICY 200 OK", b"abc")).unwrap();
            thread::sleep(BOUND);
        });
        let mut source = open(&url, &options()).unwrap().source;
        let mut buffer = [0; 16];
        assert_eq!(source.read(&mut buffer).unwrap(), 3);
        let start = Instant::now();
        for _ in 0..2 {
            assert_eq!(source.read(&mut buffer).unwrap_err().kind(), io::ErrorKind::TimedOut);
        }
        assert!(start.elapsed() < BOUND);
    }

    #[test]
    fn a_silent_server_times_out() {
        // The listener's backlog accepts the connection; nothing ever answers.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        error_of(&format!("http://{address}/"));
        error_of(&format!("https://{address}/"));
    }

    #[test]
    fn a_trickling_or_oversized_header_is_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            while socket.write_all(b"H").is_ok() {
                thread::sleep(Duration::from_millis(50));
            }
        });
        error_of(&url);

        let url = serve(|_| reply(&format!("ICY 200 OK\nx: {}", "a".repeat(70_000)), b""));
        assert!(error_of(&url).contains("64 KiB"));
        let url = serve(|_| reply(&format!("ICY 200 OK{}", "\nx: y".repeat(101)), b""));
        assert!(error_of(&url).contains("header lines"));
    }

    #[test]
    fn follows_redirects_up_to_the_limit() {
        let chain = |path: &str| {
            let location = match path {
                "/start" => "a/one",
                "/a/one" => "../two?x=1",
                "/two?x=1" => "/three",
                "/three" => "?four",
                "/three?four" => "end.mp3",
                "/end.mp3" => return reply("HTTP/1.0 200 OK", b"done"),
                _ => return reply("HTTP/1.0 404 Not Found", b""),
            };
            reply(&format!("HTTP/1.0 302 Found\nLocation: {location}"), b"")
        };
        let base = serve(chain);
        let stream = open(&format!("{base}/start"), &options()).unwrap();
        assert_eq!(stream.url, format!("{base}/end.mp3"));
        assert_eq!(stream.extension.as_deref(), Some("mp3"));
        assert_eq!(drain(stream.source, 8).unwrap(), b"done");

        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        let url = serve(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            reply("HTTP/1.0 301 Moved\nLocation: /again", b"")
        });
        assert!(error_of(&url).contains("too many redirects"));
        assert_eq!(requests.load(Ordering::SeqCst), 6);

        let url = fixed("HTTP/1.0 302 Found\nLocation: file:///etc/passwd", b"");
        assert!(error_of(&url).contains("only http"));
        assert!(error_of(&fixed("HTTP/1.0 302 Found", b"")).contains("Location"));
        assert!(error_of(&fixed("HTTP/1.0 404 Not Found", b"")).contains("404"));
    }

    #[test]
    fn non_audio_content_is_an_error() {
        for (head, body) in [
            ("HTTP/1.0 200 OK\nContent-Type: image/png", &b"\x89PNG"[..]),
            ("HTTP/1.0 200 OK\nContent-Type: application/json", b"{}"),
            ("HTTP/1.0 200 OK\nContent-Type: text/html", b"<html>\nhttp://example.invalid/\n</html>"),
            ("HTTP/1.0 200 OK\nContent-Type: text/plain", b"nothing here"),
        ] {
            error_of(&fixed(head, body));
        }
    }

    #[test]
    fn follows_station_playlists() {
        for (path, mime) in [
            ("/listen.pls", "application/octet-stream"),
            ("/listen", "audio/x-scpls"),
            ("/listen", "text/plain"),
            ("/listen.m3u", "audio/mpeg"),
            ("/listen", "audio/x-mpegurl"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let target = format!("{base}/stream");
            let list = if path.ends_with("pls") || mime == "audio/x-scpls" || mime == "text/plain" {
                format!("[playlist]\nFile1={target}\nNumberOfEntries=1\n")
            } else {
                format!("#EXTM3U\n#EXTINF:-1,Station\nlocal.mp3\n{target}\n")
            };
            thread::spawn(move || {
                for socket in listener.incoming() {
                    let Ok(mut socket) = socket else { break };
                    let response = if read_request(&mut socket).starts_with("GET /stream ") {
                        reply("ICY 200 OK\ncontent-type: audio/mpeg", b"audio")
                    } else {
                        reply(&format!("HTTP/1.0 200 OK\nContent-Type: {mime}"), list.as_bytes())
                    };
                    let _ = socket.write_all(&response);
                }
            });
            let stream = open(&format!("{base}{path}"), &options()).unwrap();
            assert_eq!(stream.url, target);
            assert_eq!(drain(stream.source, 8).unwrap(), b"audio");
        }
    }

    #[test]
    fn bad_station_playlists_are_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/loop.m3u", listener.local_addr().unwrap());
        let body = format!("{url}\n");
        thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { break };
                read_request(&mut socket);
                let _ = socket.write_all(&reply("HTTP/1.0 200 OK", body.as_bytes()));
            }
        });
        assert!(error_of(&url).contains("too many nested"));

        let hls = fixed(
            "HTTP/1.0 200 OK\nContent-Type: application/vnd.apple.mpegurl",
            b"#EXTM3U\n#EXT-X-TARGETDURATION:6\nsegment.ts\n",
        );
        assert!(error_of(&hls).contains("HLS"));
        let huge = serve(|_| reply("HTTP/1.0 200 OK\nContent-Type: text/plain", &vec![b'#'; 300_000]));
        assert!(error_of(&huge).contains("256 KiB"));
        let file = fixed("HTTP/1.0 200 OK\nContent-Type: audio/x-mpegurl", b"file:///etc/passwd\n");
        assert!(error_of(&file).contains("no stream URL"));
    }

    #[test]
    fn only_http_and_https_urls_are_accepted() {
        for url in [
            "file:///etc/passwd",
            "ftp://127.0.0.1/a",
            "127.0.0.1",
            "http://",
            "http:///path",
            "http://127.0.0.1/a b",
            "http://127.0.0.1/\r\nX: y",
        ] {
            assert!(Url::parse(url).is_err(), "{url:?}");
            error_of(url);
        }
        assert!(Url::parse("HtTpS://example.invalid").is_ok());
        error_of("http://127.0.0.1:99999/");
        let url = fixed("ICY 200 OK", b"a");
        assert!(open(&url.replace("http", "HTTP"), &options()).is_ok());
    }
}
