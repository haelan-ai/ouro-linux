// SPDX-License-Identifier: MPL-2.0

//! HTTP/1.0 GETs, over TLS or plain TCP, following redirects, as model
//! hubs send a download on to their CDN. HTTP/1.0, so a body comes whole,
//! never chunked. TLS is rustls's, knowing public sites by Mozilla's root
//! certificates (`webpki-roots`).
//!
//! [`fetch`] and [`open`] read a file, as the inference plugin does a
//! model's, which it trusts only once its SHA-256 matches. [`probe`] reads
//! no body: it says what each step found, the address, the TLS agreed, the
//! status and where a redirect led, or which step failed and why, as the
//! network plugin's fetch check answers.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};

/// Redirects followed before giving up.
const REDIRECTS: usize = 8;

/// How long the server may go quiet.
const QUIET: Duration = Duration::from_secs(60);

/// The body at `url`, at most `limit` bytes, whole in memory. `progress`
/// hears the bytes so far and the size, when the server says it, as they
/// come.
pub fn fetch(
    url: &str,
    limit: u64,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, String> {
    let mut body = open(url, limit)?;
    let mut bytes = Vec::with_capacity(body.length.unwrap_or(0).min(limit) as usize);
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = body.read(&mut buf).map_err(|err| err.to_string())?;
        if n == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&buf[..n]);
        progress(bytes.len() as u64, body.length);
    }
}

/// A public artifact at exactly the signed HTTPS address. The address
/// appears in history, so accept neither userinfo nor query credentials.
pub fn direct(url: &str, limit: u64) -> Result<Body, String> {
    if !url.starts_with("https://")
        || url.contains(['@', '?', '#', '\\'])
        || !url.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err("expected a direct HTTPS URL without credentials, query or fragment".into());
    }
    match get(&Url::parse(url)?, limit)? {
        Answer::Body(body) => Ok(body),
        Answer::Moved(_) => Err("expected a direct HTTPS URL without redirects".into()),
    }
}

/// The body at `url`, once its headers are in, following redirects: to
/// read as it comes, so a file never has to fit in memory.
pub fn open(url: &str, limit: u64) -> Result<Body, String> {
    let mut url = url.to_owned();
    for _ in 0..=REDIRECTS {
        let target = Url::parse(&url)?;
        match get(&target, limit)? {
            Answer::Body(body) => return Ok(body),
            Answer::Moved(location) => url = target.join(&location)?,
        }
    }
    Err(format!("{url} redirects more than {REDIRECTS} times"))
}

/// A file as it comes: up to the length the server gave, or else until it
/// closes, and never more than the limit it was opened with. Reading fails
/// rather than end short of the length.
pub struct Body {
    /// Its length, when the server said it.
    pub length: Option<u64>,
    reader: BufReader<Box<dyn Stream>>,
    read: u64,
    limit: u64,
}

impl Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = match self.length {
            Some(length) => length - self.read,
            None => self.limit.saturating_add(1).saturating_sub(self.read),
        };
        if left == 0 {
            return Ok(0);
        }
        let most = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let n = self.reader.read(&mut buf[..most])?;
        if n == 0 {
            return match self.length {
                Some(length) => Err(io::Error::other(format!(
                    "the file ended at {} of its {length} bytes",
                    self.read
                ))),
                None => Ok(0),
            };
        }
        self.read += n as u64;
        if self.read > self.limit {
            return Err(io::Error::other(format!(
                "the file is more than the {} bytes there's room for",
                self.limit
            )));
        }
        Ok(n)
    }
}

/// What a GET gave.
enum Answer {
    Body(Body),
    Moved(String),
}

/// A URL's parts.
#[derive(Debug, PartialEq)]
struct Url {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

impl Url {
    fn parse(url: &str) -> Result<Url, String> {
        let (secure, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
            (Some(rest), _) => (true, rest),
            (None, Some(rest)) => (false, rest),
            _ => return Err(format!("{url} isn't an http:// or https:// URL")),
        };
        let (authority, path) = match rest.find('/') {
            Some(at) => (&rest[..at], &rest[at..]),
            None => (rest, "/"),
        };
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (
                host,
                port.parse().map_err(|_| format!("{url} has a bad port"))?,
            ),
            None => (authority, if secure { 443 } else { 80 }),
        };
        if host.is_empty() {
            return Err(format!("{url} has no host"));
        }
        Ok(Url {
            secure,
            host: host.to_owned(),
            port,
            path: path.to_owned(),
        })
    }

    /// Where `location`, from a redirect here, points.
    fn join(&self, location: &str) -> Result<String, String> {
        if location.contains("://") {
            return Ok(location.to_owned());
        }
        if !location.starts_with('/') {
            return Err(format!(
                "a redirect to {location:?}, which this can't follow"
            ));
        }
        let scheme = if self.secure { "https" } else { "http" };
        Ok(format!("{scheme}://{}:{}{location}", self.host, self.port))
    }
}

/// A connection, plain or TLS.
trait Stream: Read + Write + Send {}

impl<S: Read + Write + Send> Stream for S {}

/// TLS as rustls does it, knowing public sites by Mozilla's roots: made
/// once.
fn tls() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    Arc::clone(CONFIG.get_or_init(|| {
        let roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        Arc::new(
            ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("aws-lc-rs has the default versions")
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    }))
}

/// What a GET's head said, with the connection, to read its body from.
struct Head {
    address: SocketAddr,
    tls: Option<Tls>,
    status: u16,
    length: Option<u64>,
    location: Option<String>,
    reader: BufReader<Box<dyn Stream>>,
}

/// The TLS a connection agreed: its version and cipher suite, in rustls's
/// words, such as `TLSv1_3` and `TLS13_AES_128_GCM_SHA256`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tls {
    pub version: String,
    pub cipher: String,
}

/// A GET to `url`, up to the end of its head: its first address, a TCP
/// connection there, TLS if it's https, the request, and the status and
/// headers. The server may go quiet for `quiet` at each step.
fn head(url: &Url, quiet: Duration) -> Result<Head, String> {
    let address = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|err| format!("looking up {}: {err}", url.host))?
        .next()
        .ok_or_else(|| format!("{} has no address", url.host))?;
    let failed = |err: io::Error| format!("fetching from {} at {address}: {err}", url.host);
    let mut tcp = TcpStream::connect_timeout(&address, quiet).map_err(failed)?;
    tcp.set_read_timeout(Some(quiet)).map_err(failed)?;
    tcp.set_write_timeout(Some(quiet)).map_err(failed)?;
    let (mut stream, tls): (Box<dyn Stream>, _) = if url.secure {
        let name = ServerName::try_from(url.host.clone())
            .map_err(|_| format!("{} isn't a name TLS can check", url.host))?;
        let mut connection = ClientConnection::new(tls(), name)
            .map_err(|err| format!("TLS with {}: {err}", url.host))?;
        // The handshake first, on its own, so what it agreed, or why it
        // failed, such as a certificate not yet valid by this clock, is
        // told as TLS's.
        while connection.is_handshaking() {
            connection
                .complete_io(&mut tcp)
                .map_err(|err| format!("TLS with {} at {address}: {err}", url.host))?;
        }
        let agreed = Tls {
            version: connection
                .protocol_version()
                .map_or_else(|| "unknown".to_owned(), |version| format!("{version:?}")),
            cipher: connection.negotiated_cipher_suite().map_or_else(
                || "unknown".to_owned(),
                |suite| format!("{:?}", suite.suite()),
            ),
        };
        (Box::new(StreamOwned::new(connection, tcp)), Some(agreed))
    } else {
        (Box::new(tcp), None)
    };
    write!(
        stream,
        "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: node\r\nAccept: */*\r\n\r\n",
        url.path, url.host
    )
    .map_err(failed)?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(failed)?;
    let status: u16 = line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| format!("{} gave no HTTP status: {line:?}", url.host))?;
    let mut length = None;
    let mut location = None;
    loop {
        line.clear();
        reader.read_line(&mut line).map_err(failed)?;
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            let value = value.trim();
            match name.to_ascii_lowercase().as_str() {
                "content-length" => length = value.parse::<u64>().ok(),
                "location" => location = Some(value.to_owned()),
                _ => {}
            }
        }
    }
    Ok(Head {
        address,
        tls,
        status,
        length,
        location,
        reader,
    })
}

/// Whether a status sends the client on, to its `Location`.
fn redirects(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn get(url: &Url, limit: u64) -> Result<Answer, String> {
    let head = head(url, QUIET)?;
    match head.status {
        200 => {}
        status if redirects(status) => {
            return head
                .location
                .map(Answer::Moved)
                .ok_or_else(|| format!("{} redirected nowhere", url.host));
        }
        status => return Err(format!("{} answered {status}", url.host)),
    }
    if head.length.is_some_and(|length| length > limit) {
        return Err(format!(
            "the file is {} bytes, more than the {limit} there's room for",
            head.length.unwrap_or_default()
        ));
    }

    Ok(Answer::Body(Body {
        length: head.length,
        reader: head.reader,
        read: 0,
        limit,
    }))
}

/// What one GET of a fetch found: where it went, the address it reached,
/// the TLS it agreed, the status, the length the server gave, where a
/// redirect pointed, and how long it took.
#[derive(Clone, Debug, PartialEq)]
pub struct Hop {
    pub url: String,
    pub address: SocketAddr,
    pub tls: Option<Tls>,
    pub status: u16,
    pub length: Option<u64>,
    pub location: Option<String>,
    pub seconds: f64,
}

/// How long a server may go quiet at each step of a probe.
pub const PROBE_QUIET: Duration = Duration::from_secs(10);

/// What a fetch of `url` finds at each step, as [`open`] would follow it,
/// reading no body: each GET, up to the first that doesn't redirect. If a
/// step fails, the GETs before it and why it did.
pub fn probe(url: &str) -> Result<Vec<Hop>, (Vec<Hop>, String)> {
    let mut hops = Vec::new();
    let mut url = url.to_owned();
    for _ in 0..=REDIRECTS {
        let target = match Url::parse(&url) {
            Ok(target) => target,
            Err(why) => return Err((hops, why)),
        };
        let started = Instant::now();
        let head = match head(&target, PROBE_QUIET) {
            Ok(head) => head,
            Err(why) => return Err((hops, why)),
        };
        let moved = redirects(head.status);
        hops.push(Hop {
            url: url.clone(),
            address: head.address,
            tls: head.tls,
            status: head.status,
            length: head.length,
            location: head.location.clone(),
            seconds: started.elapsed().as_secs_f64(),
        });
        if !moved {
            return Ok(hops);
        }
        let Some(location) = head.location else {
            return Err((hops, format!("{} redirected nowhere", target.host)));
        };
        url = match target.join(&location) {
            Ok(next) => next,
            Err(why) => return Err((hops, why)),
        };
    }
    Err((hops, format!("{url} redirects more than {REDIRECTS} times")))
}

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, thread};

    use super::*;

    #[test]
    fn reads_urls() {
        assert_eq!(
            Url::parse("http://models.test:8080/a/b.gguf").unwrap(),
            Url {
                secure: false,
                host: "models.test".into(),
                port: 8080,
                path: "/a/b.gguf".into()
            }
        );
        assert_eq!(Url::parse("http://models.test").unwrap().path, "/");
        let hub = Url::parse("https://huggingface.co/x").unwrap();
        assert!(hub.secure && hub.port == 443);
        assert_eq!(
            hub.join("/cdn/y").unwrap(),
            "https://huggingface.co:443/cdn/y"
        );
        assert!(Url::parse("ftp://x/y").is_err());
        assert!(Url::parse("http://:80/").is_err());
        let url = Url::parse("http://h:1/a").unwrap();
        assert_eq!(url.join("/b").unwrap(), "http://h:1/b");
        assert_eq!(url.join("http://cdn/c").unwrap(), "http://cdn/c");
        assert!(url.join("relative").is_err());
    }

    /// Serves `answers` in turn, one a connection.
    fn serve(answers: Vec<Vec<u8>>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for answer in answers {
                let (stream, _) = listener.accept().unwrap();
                // The whole request, then the answer, then the end.
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let mut stream = reader.into_inner();
                stream.write_all(&answer).unwrap();
                let _ = stream.shutdown(std::net::Shutdown::Write);
            }
        });
        port
    }

    #[test]
    fn follows_redirects_to_the_file() {
        let file = vec![7u8; 3_000_000];
        let mut ok =
            format!("HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", file.len()).into_bytes();
        ok.extend(&file);
        let port = serve(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /cdn/model.gguf\r\n\r\n".to_vec(),
            ok,
        ]);
        let mut seen = Vec::new();
        let got = fetch(
            &format!("http://127.0.0.1:{port}/model.gguf"),
            10_000_000,
            &mut |n, size| seen.push((n, size)),
        )
        .unwrap();
        assert_eq!(got, file);
        assert_eq!(seen.last(), Some(&(3_000_000, Some(3_000_000))));
    }

    #[test]
    fn opens_a_file_to_read_as_it_comes() {
        let port = serve(vec![
            b"HTTP/1.0 200 OK\r\nContent-Length: 6\r\n\r\nabcdef".to_vec(),
            b"HTTP/1.0 200 OK\r\n\r\nabc".to_vec(),
        ]);
        let mut body = open(&format!("http://127.0.0.1:{port}/x"), 100).unwrap();
        assert_eq!(body.length, Some(6));
        let mut first = [0; 4];
        body.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"abcd");
        let mut rest = Vec::new();
        body.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"ef");

        // With no length, up to where the server closes, within the limit.
        let mut body = open(&format!("http://127.0.0.1:{port}/x"), 2).unwrap();
        assert_eq!(body.length, None);
        let err = body.read_to_end(&mut Vec::new()).unwrap_err();
        assert!(err.to_string().contains("room"), "{err}");
    }

    #[test]
    #[ignore = "needs the internet"]
    fn fetches_over_https_from_a_model_hub() {
        // A small file at a pinned commit, by its redirect to the hub's CDN.
        let url = "https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/resolve/09816acd5d99df7be770d85ea30822623dab342c/README.md";
        let got = fetch(url, 1 << 20, &mut |_, _| {}).unwrap();
        assert!(String::from_utf8_lossy(&got).contains("SmolLM2"));
    }

    #[test]
    fn refuses_what_doesnt_come_whole() {
        let port = serve(vec![b"HTTP/1.0 404 Not Found\r\n\r\n".to_vec()]);
        let err = fetch(&format!("http://127.0.0.1:{port}/x"), 100, &mut |_, _| {}).unwrap_err();
        assert!(err.contains("404"), "{err}");

        let port = serve(vec![
            b"HTTP/1.0 200 OK\r\nContent-Length: 10\r\n\r\nabc".to_vec(),
        ]);
        let err = fetch(&format!("http://127.0.0.1:{port}/x"), 100, &mut |_, _| {}).unwrap_err();
        assert!(err.contains("ended at 3"), "{err}");

        let port = serve(vec![
            b"HTTP/1.0 200 OK\r\nContent-Length: 1000\r\n\r\n".to_vec(),
        ]);
        let err = fetch(&format!("http://127.0.0.1:{port}/x"), 100, &mut |_, _| {}).unwrap_err();
        assert!(err.contains("room"), "{err}");
    }
    #[test]
    fn a_probe_says_what_each_step_found_and_reads_no_body() {
        let port = serve(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /cdn/model.gguf\r\n\r\n".to_vec(),
            b"HTTP/1.0 200 OK\r\nContent-Length: 6\r\n\r\nabcdef".to_vec(),
        ]);
        let hops = probe(&format!("http://127.0.0.1:{port}/model.gguf")).unwrap();
        assert_eq!(hops.len(), 2);
        assert_eq!(hops[0].status, 302);
        assert_eq!(hops[0].location.as_deref(), Some("/cdn/model.gguf"));
        assert_eq!(
            hops[1].url,
            format!("http://127.0.0.1:{port}/cdn/model.gguf")
        );
        assert_eq!((hops[1].status, hops[1].length), (200, Some(6)));
        assert!(hops.iter().all(|hop| hop.tls.is_none()));

        // A status that isn't a redirect ends it, as an answer.
        let port = serve(vec![b"HTTP/1.0 404 Not Found\r\n\r\n".to_vec()]);
        let hops = probe(&format!("http://127.0.0.1:{port}/x")).unwrap();
        assert_eq!(hops[0].status, 404);

        // A step that fails says which, after the ones that didn't.
        let port = serve(vec![b"HTTP/1.1 302 Found\r\n\r\n".to_vec()]);
        let (hops, why) = probe(&format!("http://127.0.0.1:{port}/x")).unwrap_err();
        assert_eq!(hops.len(), 1);
        assert!(why.contains("redirected nowhere"), "{why}");
        let (hops, why) = probe("http://127.0.0.1:1/x").unwrap_err();
        assert!(hops.is_empty() && why.contains("127.0.0.1:1"), "{why}");
    }
}
