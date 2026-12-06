//! `sc-cockpit-relay [--listen ADDR] [--tls-cert PEM --tls-key PEM]`: run the
//! relay (`docs/RELAY.md`). With a certificate it speaks TLS itself (wss://),
//! so no proxy (and no proxy access log) is needed; without, plain ws:// for
//! local tests.

const USAGE: &str = "usage: sc-cockpit-relay [--listen ADDR] [--tls-cert CERT.pem --tls-key KEY.pem]   (default 127.0.0.1:7878, plain)";

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let mut listen = "127.0.0.1:7878".to_owned();
    let (mut cert, mut key) = (None, None);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match (a.as_str(), args.next()) {
            ("--listen", Some(v)) => listen = v,
            ("--tls-cert", Some(v)) => cert = Some(std::path::PathBuf::from(v)),
            ("--tls-key", Some(v)) => key = Some(std::path::PathBuf::from(v)),
            _ => {
                eprintln!("{USAGE}");
                return std::process::ExitCode::FAILURE;
            }
        }
    }
    let tls = match (&cert, &key) {
        (Some(c), Some(k)) => match sc_cockpit_relay::server::tls_acceptor(c, k) {
            Ok(a) => Some(a),
            Err(e) => {
                eprintln!("{e}");
                return std::process::ExitCode::FAILURE;
            }
        },
        (None, None) => None,
        _ => {
            eprintln!("--tls-cert and --tls-key go together\n{USAGE}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{listen}: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let scheme = if tls.is_some() { "wss" } else { "ws" };
    eprintln!("relay listening on {scheme}://{}", listener.local_addr().map(|a| a.to_string()).unwrap_or(listen));
    match sc_cockpit_relay::server::serve_with(listener, tls).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
