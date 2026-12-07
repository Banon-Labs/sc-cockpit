//! HTTPS GET for the self-update (SPEC §9): hyper's HTTP/1.1 client over
//! rustls with the system's certificate store (as `social_net` does for the
//! relay). Follows a few redirects (GitHub's release links redirect to its
//! download host), refuses anything that is not https, and stops reading at a
//! size limit. Every request sends `User-Agent: sc-cockpit/<version>`; that
//! and the IP address are what the release host sees (docs/PRIVACY.md).

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Empty};
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response, StatusCode, Uri};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Longest wait for the response head or for the next piece of the body.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

pub fn user_agent() -> String {
    format!("sc-cockpit/{}", env!("CARGO_PKG_VERSION"))
}

pub struct Client {
    tls: tokio_rustls::TlsConnector,
    /// Only the tests talk plain http, to a server on 127.0.0.1.
    allow_http: bool,
}

impl Client {
    pub fn new() -> Result<Client, String> {
        let mut roots = rustls::RootCertStore::empty();
        let found = rustls_native_certs::load_native_certs();
        let (added, _) = roots.add_parsable_certificates(found.certs);
        if added == 0 {
            return Err(format!("no system TLS certificates found{}", found.errors.first().map(|e| format!(" ({e})")).unwrap_or_default()));
        }
        let mut cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Client { tls: tokio_rustls::TlsConnector::from(Arc::new(cfg)), allow_http: false })
    }

    #[cfg(test)]
    pub fn plain_http_for_tests() -> Client {
        let mut c = Client::new().unwrap_or_else(|_| {
            let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(rustls::RootCertStore::empty())
                .with_no_client_auth();
            Client { tls: tokio_rustls::TlsConnector::from(Arc::new(cfg)), allow_http: false }
        });
        c.allow_http = true;
        c
    }

    /// GET `url`, handing the body to `sink` piece by piece; more than
    /// `limit` bytes is refused.
    pub async fn get(&self, url: &str, limit: u64, mut sink: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
        let mut uri: Uri = url.parse().map_err(|e| format!("{url}: {e}"))?;
        for _ in 0..=MAX_REDIRECTS {
            let resp = self.request(&uri).await?;
            let status = resp.status();
            if status.is_redirection() && status != StatusCode::NOT_MODIFIED {
                let loc = resp.headers().get(hyper::header::LOCATION).and_then(|v| v.to_str().ok()).ok_or_else(|| format!("{uri}: redirect without a location"))?;
                uri = follow(&uri, loc)?;
                continue;
            }
            if status != StatusCode::OK {
                return Err(format!("{uri}: HTTP {status}"));
            }
            if let Some(n) = resp.headers().get(hyper::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok())
                && n > limit
            {
                return Err(format!("{uri}: {n} bytes is more than the {limit} allowed; refused"));
            }
            let mut body = resp.into_body();
            let mut got = 0u64;
            loop {
                let frame = tokio::time::timeout(IDLE_TIMEOUT, body.frame()).await.map_err(|_| format!("{uri}: no data for {} s", IDLE_TIMEOUT.as_secs()))?;
                let Some(frame) = frame else { return Ok(()) };
                let frame = frame.map_err(|e| format!("{uri}: {e}"))?;
                if let Some(data) = frame.data_ref() {
                    got += data.len() as u64;
                    if got > limit {
                        return Err(format!("{uri}: more than the {limit} bytes allowed; refused"));
                    }
                    sink(data)?;
                }
            }
        }
        Err(format!("{url}: more than {MAX_REDIRECTS} redirects"))
    }

    pub async fn get_bytes(&self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        self.get(url, limit, |b| {
            out.extend_from_slice(b);
            Ok(())
        })
        .await?;
        Ok(out)
    }

    async fn request(&self, uri: &Uri) -> Result<Response<Incoming>, String> {
        let https = match uri.scheme_str() {
            Some("https") => true,
            Some("http") if self.allow_http => false,
            _ => return Err(format!("{uri}: only https is used for updates; refused")),
        };
        let host = uri.host().ok_or_else(|| format!("{uri}: no host"))?.to_owned();
        let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
        let authority = uri.authority().map(|a| a.as_str().to_owned()).unwrap_or_else(|| host.clone());
        let path = uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
        let req = Request::get(path)
            .header(hyper::header::HOST, authority)
            .header(hyper::header::USER_AGENT, user_agent())
            .header(hyper::header::ACCEPT, "*/*")
            .body(Empty::<Bytes>::new())
            .map_err(|e| e.to_string())?;
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host.as_str(), port)))
            .await
            .map_err(|_| format!("{host}: no connection within {} s", CONNECT_TIMEOUT.as_secs()))?
            .map_err(|e| format!("{host}: {e}"))?;
        if https {
            let name = rustls::pki_types::ServerName::try_from(host.clone()).map_err(|e| format!("{host}: {e}"))?;
            let tls = tokio::time::timeout(CONNECT_TIMEOUT, self.tls.connect(name, tcp)).await.map_err(|_| format!("{host}: TLS timed out"))?.map_err(|e| format!("{host}: TLS: {e}"))?;
            send(TokioIo::new(tls), req, &host).await
        } else {
            send(TokioIo::new(tcp), req, &host).await
        }
    }
}

async fn send<IO>(io: IO, req: Request<Empty<Bytes>>, host: &str) -> Result<Response<Incoming>, String>
where
    IO: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io).await.map_err(|e| format!("{host}: {e}"))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    tokio::time::timeout(IDLE_TIMEOUT, sender.send_request(req)).await.map_err(|_| format!("{host}: no answer within {} s", IDLE_TIMEOUT.as_secs()))?.map_err(|e| format!("{host}: {e}"))
}

/// The URL a redirect from `from` to `location` points at.
fn follow(from: &Uri, location: &str) -> Result<Uri, String> {
    if location.starts_with('/') && !location.starts_with("//") {
        let scheme = from.scheme_str().unwrap_or("https");
        let auth = from.authority().map(|a| a.as_str()).unwrap_or_default();
        return format!("{scheme}://{auth}{location}").parse().map_err(|e| format!("redirect to {location}: {e}"));
    }
    let u: Uri = location.parse().map_err(|e| format!("redirect to {location}: {e}"))?;
    if u.scheme().is_none() || u.host().is_none() {
        return Err(format!("redirect to {location}: not a full URL"));
    }
    Ok(u)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A one-request-per-connection HTTP/1.1 server on 127.0.0.1 answering
    /// from `routes` (path -> raw response). Returns its base URL.
    pub async fn serve(routes: BTreeMap<String, Vec<u8>>) -> String {
        serve_with(move |path| routes.get(path).cloned()).await
    }

    /// As `serve`, answering from `route(path)`.
    pub async fn serve_with(route: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static) -> String {
        let route = std::sync::Arc::new(route);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else { return };
                let route = route.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    assert!(head.contains(&format!("user-agent: {}", user_agent())), "{head}");
                    let resp = route(&path).unwrap_or_else(|| b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec());
                    let _ = s.write_all(&resp).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        base
    }

    pub fn ok(body: &[u8]) -> Vec<u8> {
        let mut r = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len()).into_bytes();
        r.extend_from_slice(body);
        r
    }

    pub fn chunked(body: &[u8]) -> Vec<u8> {
        let mut r = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n".to_vec();
        for c in body.chunks(1000) {
            r.extend_from_slice(format!("{:x}\r\n", c.len()).as_bytes());
            r.extend_from_slice(c);
            r.extend_from_slice(b"\r\n");
        }
        r.extend_from_slice(b"0\r\n\r\n");
        r
    }

    pub fn redirect(to: &str) -> Vec<u8> {
        format!("HTTP/1.1 302 Found\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").into_bytes()
    }

    #[tokio::test]
    async fn get_follows_redirects_and_limits() {
        let big = b"0123456789".repeat(500);
        let mut routes = BTreeMap::new();
        routes.insert("/a".to_owned(), ok(b"hello"));
        routes.insert("/chunked".to_owned(), chunked(&big));
        routes.insert("/r1".to_owned(), redirect("/r2"));
        routes.insert("/r2".to_owned(), redirect("/a"));
        routes.insert("/loop".to_owned(), redirect("/loop"));
        let base = serve(routes).await;
        let c = Client::plain_http_for_tests();
        assert_eq!(c.get_bytes(&format!("{base}/a"), 100).await.unwrap(), b"hello");
        assert_eq!(c.get_bytes(&format!("{base}/r1"), 100).await.unwrap(), b"hello");
        assert_eq!(c.get_bytes(&format!("{base}/chunked"), 10_000).await.unwrap(), big);
        assert!(c.get_bytes(&format!("{base}/chunked"), 4_000).await.unwrap_err().contains("refused"));
        assert!(c.get_bytes(&format!("{base}/a"), 3).await.unwrap_err().contains("refused"));
        assert!(c.get_bytes(&format!("{base}/missing"), 100).await.unwrap_err().contains("404"));
        assert!(c.get_bytes(&format!("{base}/loop"), 100).await.unwrap_err().contains("redirects"));
    }

    #[tokio::test]
    async fn plain_http_is_refused_outside_tests() {
        let mut routes = BTreeMap::new();
        routes.insert("/a".to_owned(), ok(b"hello"));
        let base = serve(routes).await;
        let mut c = Client::plain_http_for_tests();
        c.allow_http = false;
        assert!(c.get_bytes(&format!("{base}/a"), 100).await.unwrap_err().contains("only https"));
        assert!(c.get_bytes("ftp://example.invalid/x", 100).await.unwrap_err().contains("only https"));
    }

    /// Contacts GitHub, so it runs only when asked:
    /// `cargo test -p sc-cockpit live_release_host -- --ignored`. TLS with the
    /// system's roots and the redirect must work; before the first release
    /// the feed itself is a 404.
    #[tokio::test]
    #[ignore]
    async fn live_release_host() {
        let c = Client::new().unwrap();
        let url = sc_cockpit_core::update::RELEASE_FEED_URL.unwrap();
        match c.get_bytes(url, sc_cockpit_core::update::FEED_LIMIT).await {
            Ok(b) => println!("feed: {} bytes", b.len()),
            Err(e) => assert!(e.contains(": HTTP "), "not an HTTP status, so TLS or the connection failed: {e}"),
        }
        assert!(!c.get_bytes("https://github.com/", 16).await.unwrap_err().contains("TLS"));
    }

    #[test]
    fn redirect_targets() {
        let from: Uri = "https://github.com/o/r/releases/latest/download/f.json".parse().unwrap();
        assert_eq!(follow(&from, "/o/r/releases/download/v1/f.json").unwrap().to_string(), "https://github.com/o/r/releases/download/v1/f.json");
        assert_eq!(follow(&from, "https://objects.example/x?y=1").unwrap().to_string(), "https://objects.example/x?y=1");
        assert!(follow(&from, "relative/path").is_err());
        assert!(follow(&from, "//evil.example/x").is_err());
    }
}
