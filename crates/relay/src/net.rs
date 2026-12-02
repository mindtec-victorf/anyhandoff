//! HTTP login and the WebSocket bridge. All logic lives in `Hub` and `Auth`; this only moves bytes.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Request, State};
use axum::middleware::Next;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use proto::msg::{ClientMsg, ServerMsg};
use proto::timing::MAX_SEALED_BYTES;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;

use crate::auth::{Auth, AuthError};
use crate::screen::{Event, log};
use crate::hub::{Hub, Out, SessionId};

enum Push { Text(String), Close }

#[derive(Clone)]
pub struct AppState {
    pub hub: Arc<Mutex<Hub>>,
    pub auth: Arc<Auth>,
    pub clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    socks: Arc<Mutex<HashMap<SessionId, mpsc::UnboundedSender<Push>>>>,
    next: Arc<AtomicU64>,
    /// Where `/download/` reads the programs from (`HANDOFF_DIST`); none = nothing to download.
    dist: Option<std::path::PathBuf>,
    public: Option<String>,
    limit: Arc<IpLimit>,
    login: proto::msg::LoginBy,
    restricted: bool,
    releases: String,
}

pub const AUTH_PER_MINUTE: usize = 10;

#[derive(Default)]
pub struct IpLimit { hits: Mutex<HashMap<std::net::IpAddr, Vec<u64>>> }

impl IpLimit {
    /// Counts a request from `ip` at `now_ms`: true while `ip` made fewer than `AUTH_PER_MINUTE` in the minute
    /// before, false (and not counted) after. Addresses with nothing in the last minute are forgotten.
    pub fn allow(&self, ip: std::net::IpAddr, now_ms: u64) -> bool {
        let mut hits = self.hits.lock().unwrap();
        hits.retain(|_, t| { t.retain(|at| now_ms.saturating_sub(*at) < 60_000); !t.is_empty() });
        let t = hits.entry(ip).or_default();
        if t.len() >= AUTH_PER_MINUTE { return false }
        t.push(now_ms);
        true
    }
}

/// The address a request came from: behind a proxy (a public relay), the last `X-Forwarded-For` entry, the one
/// the proxy itself added; otherwise the TCP peer. `None` when neither is known.
pub fn client_ip(headers: &HeaderMap, peer: Option<std::net::IpAddr>, behind_proxy: bool) -> Option<std::net::IpAddr> {
    if !behind_proxy { return peer }
    headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).last()
        .and_then(|ip| ip.trim().parse().ok())
}

impl AppState {
    pub fn new(hub: Hub, auth: Auth, clock: Arc<dyn Fn() -> u64 + Send + Sync>) -> AppState {
        AppState { hub: Arc::new(Mutex::new(hub)), auth: Arc::new(auth), clock, socks: Arc::default(), next: Arc::new(AtomicU64::new(1)), dist: None, public: None, limit: Arc::default(), login: proto::msg::LoginBy::Host, restricted: false, releases: crate::install::RELEASES.into() }
    }

    pub fn with_dist(mut self, dir: std::path::PathBuf) -> AppState { self.dist = Some(dir); self }
    /// The address the installer hands out instead of the request's `Host` (`HANDOFF_PUBLIC_URL`).
    pub fn with_public(mut self, url: String) -> AppState { self.public = Some(url); self }
    /// How `/info` describes logging in: codes by e-mail or from whoever hosts the relay, and whether only a list
    /// of addresses may log in.
    pub fn with_login(mut self, login: proto::msg::LoginBy, restricted: bool) -> AppState { self.login = login; self.restricted = restricted; self }

    /// Where `/download/` sends a PC for the programs when `dist` does not hold all five (`HANDOFF_RELEASES`).
    pub fn with_releases(mut self, url: String) -> AppState { self.releases = url.trim_end_matches('/').into(); self }

    /// Whether `/download/` serves the five programs from `dist` instead of sending to `releases`.
    fn own_build(&self) -> bool { self.dist.as_deref().is_some_and(crate::install::complete) }

    /// What `/info` answers: this program and version, how codes arrive, whether login is restricted to a list,
    /// that `/download/` offers the five programs, and whether they are this relay's own build (`dist`) or the
    /// official release.
    pub fn info(&self) -> proto::msg::RelayInfo {
        proto::msg::RelayInfo { service: "handoff-relay".into(), version: env!("CARGO_PKG_VERSION").into(), login: self.login, restricted: self.restricted, programs: 5, own_build: self.own_build() }
    }

    /// Hands each of `outs` to its session's socket (closing the ones told to close), and logs each new pairing once.
    fn deliver(&self, outs: Vec<Out>) {
        let mut paired = std::collections::HashSet::new();
        for o in &outs {
            if let Out::To(_, ServerMsg::Pairing { state: proto::msg::PairState::Paired { conn }, .. }) = o {
                if paired.insert(conn.id.clone()) { log(Event::Paired { a: conn.a.clone(), b: conn.b.clone() }) }
            }
        }
        let mut socks = self.socks.lock().unwrap();
        for o in outs {
            match o {
                Out::To(sid, msg) => if let Some(tx) = socks.get(&sid) { let _ = tx.send(Push::Text(serde_json::to_string(&msg).expect("server msg json"))); },
                Out::Close(sid) => if let Some(tx) = socks.remove(&sid) { let _ = tx.send(Push::Close); },
            }
        }
    }
}

/// The one-line installer (`irm <relay>/install | iex`), pointing back at this relay.
async fn install(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let host = headers.get(axum::http::header::HOST).and_then(|h| h.to_str().ok());
    match crate::install::installer_base(st.public.as_deref(), host) {
        Some(base) => ([(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")], crate::install::install_script(&base)).into_response(),
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// One of the programs: read from `dist` when it holds all five, else a temporary redirect to the same name under
/// `releases`; any other name is 404.
async fn download(State(st): State<AppState>, axum::extract::Path(name): axum::extract::Path<String>) -> Response {
    let Some(file) = crate::install::download_name(&name) else { return StatusCode::NOT_FOUND.into_response() };
    let Some(dir) = st.dist.as_ref().filter(|_| st.own_build()) else {
        return axum::response::Redirect::temporary(&format!("{}/{file}", st.releases)).into_response();
    };
    match tokio::fs::read(dir.join(file)).await {
        Ok(bytes) => ([(axum::http::header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Answers trays asking the local network "who's there?" (`proto::discovery`); ignores the rest.
pub async fn answer_discovery(sock: tokio::net::UdpSocket) {
    let mut buf = [0u8; 64];
    loop {
        // Windows reports an earlier reply's ICMP "port unreachable" here: keep answering (a pause, never a spin)
        let Ok((n, from)) = sock.recv_from(&mut buf).await else { tokio::time::sleep(std::time::Duration::from_millis(50)).await; continue };
        if &buf[..n] == proto::discovery::ASK { let _ = sock.send_to(proto::discovery::ANSWER, from).await; }
    }
}

/// Answers `too_many_requests` (429) to an address past `AUTH_PER_MINUTE` login requests in a minute; passes the
/// rest on.
async fn limited(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let peer = req.extensions().get::<ConnectInfo<std::net::SocketAddr>>().map(|c| c.0.ip());
    match client_ip(req.headers(), peer, s.public.is_some()) {
        Some(ip) if !s.limit.allow(ip, (s.clock)()) => { log(Event::Limited(ip.to_string())); fail(StatusCode::TOO_MANY_REQUESTS, "too_many_requests") }
        _ => next.run(req).await,
    }
}

pub fn router(state: AppState) -> Router {
    let login = Router::new()
        .route("/auth/code", post(code))
        .route("/auth/verify", post(verify))
        .route_layer(axum::middleware::from_fn_with_state(state.clone(), limited));
    Router::new()
        .merge(login)
        .route("/ws", get(ws))
        .route("/install", get(install))
        .route("/info", get(|State(s): State<AppState>| async move { Json(s.info()) }))
        .route("/download/{name}", get(download))
        .with_state(state)
}

/// Serves until the listener closes, with the hub's clock ticking every 500 ms.
pub async fn serve(listener: tokio::net::TcpListener, state: AppState) -> anyhow::Result<()> {
    let ticker = state.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_millis(500));
        loop {
            every.tick().await;
            let outs = ticker.hub.lock().unwrap().tick((ticker.clock)());
            ticker.deliver(outs);
        }
    });
    axum::serve(listener, router(state).into_make_service_with_connect_info::<std::net::SocketAddr>()).await?;
    Ok(())
}

fn fail(status: StatusCode, code: &str) -> Response { (status, Json(json!({ "error": code }))).into_response() }

fn auth_error(e: AuthError) -> Response {
    match e {
        AuthError::BadEmail => fail(StatusCode::BAD_REQUEST, "bad_email"),
        AuthError::NotAllowed => fail(StatusCode::FORBIDDEN, "not_allowed"),
        AuthError::TooSoon => fail(StatusCode::TOO_MANY_REQUESTS, "too_soon"),
        AuthError::DailyLimit => fail(StatusCode::TOO_MANY_REQUESTS, "daily_limit"),
        AuthError::NoCode => fail(StatusCode::UNAUTHORIZED, "no_code"),
        AuthError::Expired => fail(StatusCode::UNAUTHORIZED, "expired"),
        AuthError::WrongCode => fail(StatusCode::UNAUTHORIZED, "wrong_code"),
        AuthError::TooManyAttempts => fail(StatusCode::UNAUTHORIZED, "too_many_attempts"),
    }
}

#[derive(Deserialize)]
struct CodeReq { email: String }
#[derive(Deserialize)]
struct VerifyReq { email: String, code: String }

/// Sends a login code to the e-mail asked for, logging it as sent (by e-mail) or refused (not on the list).
async fn code(State(s): State<AppState>, Json(r): Json<CodeReq>) -> Response {
    let res = s.auth.request_code((s.clock)(), &r.email);
    if let Some(email) = crate::auth::normalize_email(&r.email) {
        match &res {
            Ok(()) if s.login == proto::msg::LoginBy::Email => log(Event::CodeSent(email)),
            Err(AuthError::NotAllowed) => log(Event::Refused { email, why: "fora da lista" }),
            _ => {}
        }
    }
    match res { Ok(()) => StatusCode::NO_CONTENT.into_response(), Err(e) => auth_error(e) }
}

/// Trades a login code for a token, logging the login or why the code was refused.
async fn verify(State(s): State<AppState>, Json(r): Json<VerifyReq>) -> Response {
    let res = s.auth.verify((s.clock)(), &r.email, &r.code);
    if let Some(email) = crate::auth::normalize_email(&r.email) {
        match &res {
            Ok(_) => log(Event::LoggedIn(email)),
            Err(AuthError::WrongCode) => log(Event::Refused { email, why: "código errado" }),
            Err(AuthError::Expired) => log(Event::Refused { email, why: "código vencido" }),
            Err(AuthError::TooManyAttempts) => log(Event::Refused { email, why: "tentativas demais" }),
            _ => {}
        }
    }
    match res { Ok(token) => Json(json!({ "token": token })).into_response(), Err(e) => auth_error(e) }
}

/// The console line a client message makes, if any: a pairing request, a package (with its sealed size), a text
/// between linked chats (naming the other side of the connection) or an ending.
fn event_of(s: &AppState, email: &str, msg: &ClientMsg) -> Option<Event> {
    match msg {
        ClientMsg::Send { to, kind: proto::msg::Kind::Pairing, .. } => Some(Event::Calling { from: email.into(), to: to.clone() }),
        ClientMsg::Send { to, summary, body, .. } => Some(Event::Package { from: email.into(), to: to.clone(), bytes: summary.0.len() + body.0.len() }),
        ClientMsg::Peer { conn, .. } => {
            let c = s.hub.lock().unwrap().store.conns_of(email).into_iter().find(|c| &c.id == conn)?;
            Some(Event::Text { from: email.into(), to: if c.a == email { c.b } else { c.a } })
        }
        ClientMsg::End { .. } => Some(Event::Ended { by: email.into() }),
        _ => None,
    }
}

/// The token travels in `Authorization: Bearer`, never in the URL, so proxies don't log it.
async fn ws(State(s): State<AppState>, headers: HeaderMap, up: WebSocketUpgrade) -> Response {
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    let Some(email) = token.and_then(|t| s.auth.email_for(t)) else { return fail(StatusCode::UNAUTHORIZED, "bad_token") };
    // room for a package just over the limit to reach the Hub and get `too_large` instead of a dropped socket
    let limit = 2 * MAX_SEALED_BYTES;
    up.max_message_size(limit).max_frame_size(limit).on_upgrade(move |sock| session(s, email, sock))
}

async fn session(s: AppState, email: String, sock: WebSocket) {
    let sid = SessionId(s.next.fetch_add(1, Ordering::Relaxed));
    let (tx, mut rx) = mpsc::unbounded_channel();
    s.socks.lock().unwrap().insert(sid, tx);
    let outs = s.hub.lock().unwrap().connect((s.clock)(), sid, &email);
    s.deliver(outs);
    log(Event::Online(email.clone()));

    let (mut sink, mut stream) = sock.split();
    let writer = tokio::spawn(async move {
        while let Some(p) = rx.recv().await {
            match p {
                Push::Text(t) => if sink.send(Message::Text(t.into())).await.is_err() { break },
                Push::Close => { let _ = sink.send(Message::Close(None)).await; break }
            }
        }
    });
    while let Some(Ok(m)) = stream.next().await {
        let Message::Text(t) = m else { continue };
        let outs = match serde_json::from_str::<ClientMsg>(&t) {
            Ok(msg) => {
                if let Some(ev) = event_of(&s, &email, &msg) { log(ev) }
                s.hub.lock().unwrap().handle((s.clock)(), sid, msg)
            }
            Err(_) => vec![Out::To(sid, ServerMsg::Error { code: "bad_json".into() })],
        };
        s.deliver(outs);
    }
    let outs = s.hub.lock().unwrap().disconnect((s.clock)(), sid);
    s.deliver(outs);
    s.socks.lock().unwrap().remove(&sid);
    log(Event::Offline(email));
    writer.abort();
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use axum::http::HeaderMap;

    use super::{AUTH_PER_MINUTE, IpLimit, client_ip};

    #[test]
    fn an_address_is_cut_after_the_minute_quota_and_let_back_later() {
        let (l, a, b): (IpLimit, IpAddr, IpAddr) = (IpLimit::default(), "1.2.3.4".parse().unwrap(), "5.6.7.8".parse().unwrap());
        for _ in 0..AUTH_PER_MINUTE { assert!(l.allow(a, 1_000)) }
        assert!(!l.allow(a, 2_000));
        assert!(l.allow(b, 2_000), "others are not affected");
        assert!(l.allow(a, 61_001));
    }

    #[test]
    fn behind_a_proxy_only_the_entry_it_added_counts() {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "6.6.6.6, 9.9.9.9".parse().unwrap());
        let peer = Some("10.0.0.2".parse().unwrap());
        assert_eq!(client_ip(&h, peer, true), Some("9.9.9.9".parse().unwrap()));
        assert_eq!(client_ip(&h, peer, false), peer, "a relay facing the network trusts no header");
        assert_eq!(client_ip(&HeaderMap::new(), peer, true), None);
    }
}
