//! Checks made on every request before any handler runs: who may connect,
//! which host names are answered, and the security headers on the way out.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State as AxState};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::State;
use crate::config::{Config, canonical};

/// Who is asking, worked out once per request.
#[derive(Debug, Clone)]
pub struct Client {
    pub ip: String,
    pub agent: String,
    /// The browser reached us over HTTPS (as reported by a trusted proxy).
    pub https: bool,
}

/// The real client address: the peer, unless the peer is a trusted proxy,
/// in which case the right-most forwarded address that is not itself a
/// trusted proxy. (Left-most entries can be forged by the client.)
pub fn client_ip(cfg: &Config, peer: IpAddr, forwarded: Option<&str>) -> IpAddr {
    let peer = canonical(peer);
    if !cfg.trusted_proxies.iter().any(|n| n.contains(peer)) {
        return peer;
    }
    forwarded
        .into_iter()
        .flat_map(|h| h.rsplit(','))
        .filter_map(|part| part.trim().parse::<IpAddr>().ok())
        .map(canonical)
        .find(|ip| !cfg.trusted_proxies.iter().any(|n| n.contains(*ip)))
        .unwrap_or(peer)
}

/// The host a request names, without port, lower-case.
pub fn host_name(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    if let Some(rest) = h.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("").to_string();
    }
    match h.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name.to_string(),
        _ => h,
    }
}

/// With `AOEDE_HOSTS` set, only those names are answered (IP addresses and
/// `localhost` always are). This stops another website from pointing its own
/// name at the server ("DNS rebinding").
fn host_allowed(cfg: &Config, host: &str) -> bool {
    if cfg.hosts.is_empty() {
        return true;
    }
    let name = host_name(host);
    name == "localhost" || name.parse::<IpAddr>().is_ok() || cfg.hosts.contains(&name)
}

/// Covers reading the request and starting the answer, not sending it: a
/// two-hour mix streams for as long as it plays. Generous, so a large
/// upload over a slow link still fits.
const REQUEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(300);

fn refuse(status: StatusCode, text: &'static str) -> Response {
    (status, text).into_response()
}

pub async fn guard(AxState(state): AxState<State>, mut req: Request, next: Next) -> Response {
    let cfg = &state.cfg;
    // Absent only when the router is driven directly (tests).
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), |c| c.0.ip());
    let peer = canonical(peer);
    // Programs on the server itself (the install script's health check, a
    // local proxy) may always connect.
    if !cfg.allow_from.is_empty() && !peer.is_loopback() && !cfg.allow_from.iter().any(|n| n.contains(peer)) {
        tracing::warn!("refused connection from {peer}: not in AOEDE_ALLOW_FROM");
        return refuse(StatusCode::FORBIDDEN, "Forbidden");
    }
    // Everything needed from the headers is copied out here, so nothing
    // borrows the request while the handler runs.
    let (host, forwarded, proto, agent) = {
        let text = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        (text("host").unwrap_or_default(), text("x-forwarded-for"), text("x-forwarded-proto"), text("user-agent").unwrap_or_default())
    };
    if !host_allowed(cfg, &host) {
        return refuse(StatusCode::MISDIRECTED_REQUEST, "This host name is not served here");
    }
    let from_proxy = cfg.trusted_proxies.iter().any(|n| n.contains(peer));
    let https = from_proxy && proto.is_some_and(|p| p.eq_ignore_ascii_case("https"));
    let client = Client { ip: client_ip(cfg, peer, forwarded.as_deref()).to_string(), agent, https };
    let is_api = req.uri().path().starts_with("/api/");
    req.extensions_mut().insert(client);
    // A deadline for the whole request, body included, so a client that
    // stops halfway does not hold its place for ever.
    let mut res = match tokio::time::timeout(REQUEST_DEADLINE, next.run(req)).await {
        Ok(res) => res,
        Err(_) => refuse(StatusCode::REQUEST_TIMEOUT, "The request took too long"),
    };
    secure(&mut res, https, is_api);
    res
}

fn secure(res: &mut Response<Body>, https: bool, private: bool) {
    let h = res.headers_mut();
    let mut set = |name: header::HeaderName, value: &'static str| {
        h.entry(name).or_insert(HeaderValue::from_static(value));
    };
    // Only Aoede's own files may run or load; tags and artwork read from
    // music files can never bring script with them. Audio plays from Aoede
    // itself (or from a blob the player assembled).
    set(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; \
         connect-src 'self'; font-src 'self'; manifest-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
    );
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::X_FRAME_OPTIONS, "DENY");
    set(header::REFERRER_POLICY, "no-referrer");
    set(header::HeaderName::from_static("cross-origin-opener-policy"), "same-origin");
    set(header::HeaderName::from_static("cross-origin-resource-policy"), "same-origin");
    set(header::HeaderName::from_static("permissions-policy"), "camera=(), microphone=(), geolocation=()");
    if private {
        set(header::CACHE_CONTROL, "no-store");
    }
    if https {
        set(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Net;

    fn cfg() -> Config {
        let mut c = Config::for_tests("/nonexistent".into());
        c.trusted_proxies = vec![Net::parse("10.0.0.1").unwrap()];
        c.hosts = vec!["music.example.com".into()];
        c
    }

    #[test]
    fn forwarded_address_is_believed_only_from_the_proxy() {
        let c = cfg();
        let proxy: IpAddr = "10.0.0.1".parse().unwrap();
        let stranger: IpAddr = "10.0.0.7".parse().unwrap();
        assert_eq!(client_ip(&c, proxy, Some("1.1.1.1, 100.64.0.5")).to_string(), "100.64.0.5");
        assert_eq!(client_ip(&c, proxy, Some("100.64.0.5, 10.0.0.1")).to_string(), "100.64.0.5");
        assert_eq!(client_ip(&c, stranger, Some("100.64.0.5")).to_string(), "10.0.0.7");
        assert_eq!(client_ip(&c, proxy, None).to_string(), "10.0.0.1");
    }

    #[test]
    fn hosts() {
        let c = cfg();
        assert!(host_allowed(&c, "music.example.com:443"));
        assert!(host_allowed(&c, "Music.Example.com"));
        assert!(host_allowed(&c, "10.0.0.9:3050") && host_allowed(&c, "[::1]:3050") && host_allowed(&c, "localhost"));
        assert!(!host_allowed(&c, "evil.example.net"));
    }
}
