//! The WebSocket side: one task per connection, the challenge and `Hello`,
//! then messages through the hub. Logs carry no keys, addresses or sizes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use futures_util::{SinkExt, StreamExt};
use sc_cockpit_social::identity::verify_hello;
use sc_cockpit_social::wire::{self, ClientMsg, MAX_FRAME, ServerMsg};
use sc_cockpit_social::Key;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::hub::{HELLO_TIMEOUT, Hub, Out};

const QUEUE: usize = 256;

#[derive(Default)]
struct State {
    hub: Hub,
    routes: HashMap<Key, (u64, mpsc::Sender<ServerMsg>)>,
}

impl State {
    fn deliver(&self, out: Out) {
        for (k, m) in out {
            if let Some((_, tx)) = self.routes.get(&k) {
                // A client that does not read its queue loses messages, not the relay's memory.
                let _ = tx.try_send(m);
            }
        }
    }
}

type Shared = Arc<Mutex<State>>;

/// Why a connection ended, as a fixed category. Library error texts are never
/// logged: they can carry sizes (tungstenite's "Message too long: N > M"),
/// addresses (I/O errors) or certificate details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    TlsFailed,
    TlsTimeout,
    Handshake,
    TooLarge,
    Protocol,
    Io,
    Closed,
    Undecodable,
    TextFrame,
    Random,
    Other,
}

impl Ended {
    pub fn as_str(self) -> &'static str {
        match self {
            Ended::TlsFailed => "tls handshake failed",
            Ended::TlsTimeout => "tls handshake timed out",
            Ended::Handshake => "websocket handshake failed",
            Ended::TooLarge => "message over the size limit",
            Ended::Protocol => "websocket protocol error",
            Ended::Io => "connection i/o error",
            Ended::Closed => "connection already closed",
            Ended::Undecodable => "undecodable message",
            Ended::TextFrame => "text frames are not part of the protocol",
            Ended::Random => "system random source failed",
            Ended::Other => "websocket error",
        }
    }
}

/// The category of a WebSocket error; the error's own text is dropped.
pub fn classify(e: &tokio_tungstenite::tungstenite::Error) -> Ended {
    use tokio_tungstenite::tungstenite::Error as E;
    match e {
        E::Capacity(_) | E::WriteBufferFull(_) => Ended::TooLarge,
        E::Protocol(_) | E::Utf8(_) => Ended::Protocol,
        E::Io(_) => Ended::Io,
        E::ConnectionClosed | E::AlreadyClosed => Ended::Closed,
        E::Tls(_) => Ended::TlsFailed,
        _ => Ended::Other,
    }
}

/// Plain WebSocket.
pub async fn serve(listener: TcpListener) -> std::io::Result<()> {
    serve_with(listener, None).await
}

/// TLS configuration from PEM files: the certificate chain and its key.
pub fn tls_acceptor(cert: &std::path::Path, key: &std::path::Path) -> Result<tokio_rustls::TlsAcceptor, String> {
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer};
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert).map_err(|e| format!("{}: {e}", cert.display()))?.collect::<Result<_, _>>().map_err(|e| format!("{}: {e}", cert.display()))?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("{}: {e}", key.display()))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| e.to_string())?;
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(config)))
}

/// WebSocket, over TLS when an acceptor is given.
pub async fn serve_with(listener: TcpListener, tls: Option<tokio_rustls::TlsAcceptor>) -> std::io::Result<()> {
    let state: Shared = Arc::default();
    let ids = Arc::new(AtomicU64::new(1));
    // Members offline past the grace period leave their parties.
    let ticker = state.clone();
    tokio::spawn(async move {
        let mut beat = tokio::time::interval(std::time::Duration::from_secs(5));
        loop {
            beat.tick().await;
            let mut s = ticker.lock().expect("state lock");
            let out = s.hub.tick(Instant::now());
            s.deliver(out);
        }
    });
    loop {
        let (stream, _addr) = listener.accept().await?;
        let (state, id, tls) = (state.clone(), ids.fetch_add(1, Ordering::Relaxed), tls.clone());
        tokio::spawn(async move {
            let r = match tls {
                Some(acc) => match tokio::time::timeout(HELLO_TIMEOUT, acc.accept(stream)).await {
                    Ok(Ok(s)) => connection(s, state, id).await,
                    Ok(Err(_)) => Err(Ended::TlsFailed),
                    Err(_) => Err(Ended::TlsTimeout),
                },
                None => connection(stream, state, id).await,
            };
            if let Err(e) = r {
                eprintln!("connection ended: {}", e.as_str());
            }
        });
    }
}

async fn connection<S: AsyncRead + AsyncWrite + Unpin>(stream: S, state: Shared, id: u64) -> Result<(), Ended> {
    let config = WebSocketConfig::default().max_message_size(Some(MAX_FRAME)).max_frame_size(Some(MAX_FRAME));
    let mut ws = tokio_tungstenite::accept_async_with_config(stream, Some(config)).await.map_err(|_| Ended::Handshake)?;
    let mut nonce = [0u8; 32];
    getrandom::fill(&mut nonce).map_err(|_| Ended::Random)?;
    ws.send(Message::binary(wire::encode(&ServerMsg::Challenge { nonce }))).await.map_err(|e| classify(&e))?;

    let first = tokio::time::timeout(HELLO_TIMEOUT, ws.next()).await;
    let hello = match first {
        Ok(Some(Ok(Message::Binary(b)))) => wire::decode::<ClientMsg>(&b),
        _ => None,
    };
    let Some(ClientMsg::Hello { public, sig, visible }) = hello else {
        let _ = ws.send(Message::binary(wire::encode(&ServerMsg::Refused { reason: "expected Hello".into() }))).await;
        return Ok(());
    };
    if !verify_hello(&public, &nonce, &sig) {
        let _ = ws.send(Message::binary(wire::encode(&ServerMsg::Refused { reason: "bad signature".into() }))).await;
        return Ok(());
    }
    let me = public.identity;
    let (tx, mut rx) = mpsc::channel(QUEUE);
    {
        let mut s = state.lock().expect("state lock");
        // Replacing the route drops the old connection's sender, which ends it.
        s.routes.insert(me, (id, tx));
        let (out, _) = s.hub.connect(id, public, visible, Instant::now());
        s.deliver(out);
    }
    let result = loop {
        tokio::select! {
            incoming = ws.next() => match incoming {
                Some(Ok(Message::Binary(b))) => {
                    let Some(msg) = wire::decode::<ClientMsg>(&b) else { break Err(Ended::Undecodable) };
                    let mut s = state.lock().expect("state lock");
                    let out = s.hub.handle(me, msg, Instant::now());
                    s.deliver(out);
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => break Ok(()),
                Some(Ok(_)) => break Err(Ended::TextFrame),
                Some(Err(e)) => break Err(classify(&e)),
            },
            outgoing = rx.recv() => match outgoing {
                Some(m) => {
                    if let Err(e) = ws.send(Message::binary(wire::encode(&m))).await {
                        break Err(classify(&e));
                    }
                }
                None => break Ok(()), // replaced by a newer connection
            },
        }
    };
    let mut s = state.lock().expect("state lock");
    if s.routes.get(&me).is_some_and(|(rid, _)| *rid == id) {
        s.routes.remove(&me);
    }
    let out = s.hub.disconnect(id, me, Instant::now());
    s.deliver(out);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::Error as E;
    use tokio_tungstenite::tungstenite::error::{CapacityError, ProtocolError};

    #[test]
    fn logged_reasons_carry_no_sizes_or_addresses() {
        let big = E::Capacity(CapacityError::MessageTooLong { size: 99_999, max_size: MAX_FRAME });
        assert!(big.to_string().contains("99999"), "the library text has the size");
        assert_eq!(classify(&big), Ended::TooLarge);
        let io = E::Io(std::io::Error::other("10.1.2.3:4567 reset"));
        assert_eq!(classify(&io), Ended::Io);
        assert_eq!(classify(&E::Protocol(ProtocolError::ResetWithoutClosingHandshake)), Ended::Protocol);
        assert_eq!(classify(&E::ConnectionClosed), Ended::Closed);
        for e in [Ended::TlsFailed, Ended::TlsTimeout, Ended::Handshake, Ended::TooLarge, Ended::Protocol, Ended::Io, Ended::Closed, Ended::Undecodable, Ended::TextFrame, Ended::Random, Ended::Other] {
            let s = e.as_str();
            assert!(!s.chars().any(|c| c.is_ascii_digit() || c == ':'), "{s}");
        }
    }
}
