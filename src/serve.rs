//! Accepting connections. `axum::serve` would do, but it has no limits at
//! all: a client could open any number of connections and hold each one
//! open for ever without sending a request. This loop adds a cap on open
//! connections and a deadline for the request line and headers, which also
//! closes connections that sit idle between requests.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};
use parking_lot::Mutex;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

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
/// flight finish. `arrived` counts connections.
pub async fn run(listener: TcpListener, app: Router, limits: Limits, arrived: Arc<AtomicU64>, stop: impl Future<Output = ()>) {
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
        arrived.fetch_add(1, Ordering::Relaxed);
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

/// The ports Aoede listens on. Usually one; while the port is being changed
/// from the page, the old and the new, so nobody is cut off before the
/// reverse proxy has been pointed at the new one.
pub struct Listeners {
    router: OnceLock<Router>,
    limits: Limits,
    open: Mutex<Vec<Open>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    shutdown: watch::Sender<bool>,
}

struct Open {
    addr: SocketAddr,
    arrived: Arc<AtomicU64>,
    stop: Option<oneshot::Sender<()>>,
}

/// One open port, for the page.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Port {
    pub address: String,
    pub port: u16,
    /// Connections since it opened (a reverse proxy's included).
    pub arrived: u64,
}

impl Listeners {
    pub fn new(limits: Limits) -> Self {
        Self { router: OnceLock::new(), limits, open: Mutex::default(), tasks: Mutex::default(), shutdown: watch::channel(false).0 }
    }

    /// The app to serve; set once, before the first `open`.
    pub fn set_router(&self, router: Router) {
        let _ = self.router.set(router);
    }

    /// Starts listening on `addr` as well.
    pub async fn open(&self, addr: SocketAddr) -> Result<()> {
        let router = self.router.get().context("no app to serve yet")?.clone();
        let listener = TcpListener::bind(addr).await.with_context(|| format!("listening on {addr}"))?;
        // The real port, should `addr` have asked for any free one (0).
        let addr = listener.local_addr()?;
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let mut shutdown = self.shutdown.subscribe();
        let arrived = Arc::new(AtomicU64::new(0));
        let stop = async move {
            tokio::select! {
                _ = stop_rx => {}
                _ = shutdown.wait_for(|down| *down) => {}
            }
        };
        let task = tokio::spawn(run(listener, router, self.limits, arrived.clone(), stop));
        self.open.lock().push(Open { addr, arrived, stop: Some(stop_tx) });
        self.tasks.lock().push(task);
        tracing::info!("listening on http://{addr}");
        Ok(())
    }

    pub fn ports(&self) -> Vec<Port> {
        self.open
            .lock()
            .iter()
            .map(|o| Port { address: o.addr.to_string(), port: o.addr.port(), arrived: o.arrived.load(Ordering::Relaxed) })
            .collect()
    }

    /// Stops listening on every port but `keep`. Requests in flight finish.
    pub fn close_all_but(&self, keep: u16) {
        let mut open = self.open.lock();
        for o in open.iter_mut().filter(|o| o.addr.port() != keep) {
            if let Some(stop) = o.stop.take() {
                let _ = stop.send(());
                tracing::info!("stopped listening on http://{}", o.addr);
            }
        }
        open.retain(|o| o.addr.port() == keep);
    }

    /// Stops listening on `port` only (a change that was called off).
    pub fn close(&self, port: u16) {
        let mut open = self.open.lock();
        if open.len() < 2 {
            return; // never the last one
        }
        for o in open.iter_mut().filter(|o| o.addr.port() == port) {
            if let Some(stop) = o.stop.take() {
                let _ = stop.send(());
            }
        }
        open.retain(|o| o.addr.port() != port);
    }

    /// Stops everything and waits for requests in flight.
    pub async fn shut_down(&self) {
        let _ = self.shutdown.send(true);
        let tasks: Vec<_> = self.tasks.lock().drain(..).collect();
        for t in tasks {
            let _ = t.await;
        }
    }
}
