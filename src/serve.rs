//! Accepting connections. `axum::serve` would do, but it has no limits at
//! all: a client could open any number of connections and hold each one
//! open for ever without sending a request. This loop adds a cap on open
//! connections and a deadline for the request line and headers, which also
//! closes connections that sit idle between requests.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::{Extension, Router};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper::server::conn::http1::Builder;
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// How long a client may take to send a request's headers, counted from
    /// the moment the server starts waiting for them.
    pub headers: Duration,
    /// Connections open at once; further ones are closed straight away.
    pub connections: usize,
    /// How long requests in flight get to finish when the server stops.
    pub drain: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        // The header deadline doubles as the idle limit between requests.
        // It is longer than the two minutes a reverse proxy such as Caddy
        // keeps an idle connection, so the proxy is the one to close it and
        // never sends a request down a connection this side just dropped.
        Self { headers: Duration::from_secs(150), connections: 256, drain: Duration::from_secs(10) }
    }
}

/// Serves `app` on `listener` until `stop` completes, then lets requests in
/// flight finish.
pub async fn run(listener: TcpListener, app: Router, limits: Limits, stop: impl Future<Output = ()>) {
    let mut builder = Builder::new();
    builder.timer(TokioTimer::new()).header_read_timeout(limits.headers);
    let graceful = GracefulShutdown::new();
    let slots = Arc::new(Semaphore::new(limits.connections));
    tokio::pin!(stop);
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = &mut stop => break,
        };
        let (stream, peer): (_, SocketAddr) = match accepted {
            Ok(pair) => pair,
            Err(e) => {
                // Usually "too many open files"; give it a moment to pass.
                tracing::warn!("could not accept a connection: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            tracing::warn!("refused connection from {}: {} are open already", peer.ip(), limits.connections);
            continue;
        };
        // The guard reads the peer's address from here.
        let service = TowerToHyperService::new(app.clone().layer(Extension(ConnectInfo(peer))));
        let connection = graceful.watch(builder.serve_connection(TokioIo::new(stream), service));
        tokio::spawn(async move {
            // An error here is the client's side going away; nothing to do.
            let _ = connection.await;
            drop(slot);
        });
    }
    drop(listener);
    tokio::select! {
        () = graceful.shutdown() => {}
        () = tokio::time::sleep(limits.drain) => tracing::warn!("stopping with requests still in flight"),
    }
}
