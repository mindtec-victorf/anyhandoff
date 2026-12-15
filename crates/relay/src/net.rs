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
    /// Admin page sessions: SHA-256 of the cookie's token -> (admin e-mail, expiry in ms). Lost on restart.
    admin: Arc<Mutex<HashMap<String, (String, u64)>>>,
    events: Option<(String, Option<String>)>,
}

const ADMIN_COOKIE: &str = "handoff_admin";
const ADMIN_MS: u64 = 12 * 3_600_000;
const DOWNLOAD_PAGE: &str = include_str!("../assets/download.html");
const ADMIN_PAGE: &str = include_str!("../assets/admin.html");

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
        AppState { hub: Arc::new(Mutex::new(hub)), auth: Arc::new(auth), clock, socks: Arc::default(), next: Arc::new(AtomicU64::new(1)), dist: None, public: None, limit: Arc::default(), login: proto::msg::LoginBy::Host, restricted: false, releases: crate::install::RELEASES.into(), admin: Arc::default(), events: None }
    }

    pub fn with_dist(mut self, dir: std::path::PathBuf) -> AppState { self.dist = Some(dir); self }
    /// The address the installer hands out instead of the request's `Host` (`HANDOFF_PUBLIC_URL`).
    pub fn with_public(mut self, url: String) -> AppState { self.public = Some(url); self }
    /// How `/info` describes logging in: codes by e-mail or from whoever hosts the relay, and whether only a list
    /// of addresses may log in.
    pub fn with_login(mut self, login: proto::msg::LoginBy, restricted: bool) -> AppState { self.login = login; self.restricted = restricted; self }

    /// Where `/download/` sends a PC for the programs when `dist` does not hold all five (`HANDOFF_RELEASES`).
    /// The admins `admin_list` shows.
    fn admins(&self) -> Vec<String> { self.auth.admins() }

    pub fn with_releases(mut self, url: String) -> AppState { self.releases = url.trim_end_matches('/').into(); self }

    /// Sends the hub's events to the Cloud at `url` every 5 seconds, with `token` as Bearer (`HANDOFF_CLOUD_EVENTS`,
    /// `HANDOFF_CLOUD_TOKEN`). Without it the hub keeps only the latest `events::MAX_WAITING` events and sends none.
    pub fn with_events(mut self, url: String, token: Option<String>) -> AppState { self.events = Some((url, token)); self }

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
                Out::To(sid, msg) => if let Some(tx) = socks.get(&sid) {
                    let text = serde_json::to_string(&msg).expect("server msg json");
                    if text.len() > 1024 * 1024 { let _ = tx.send(Push::Text(serde_json::to_string(&ServerMsg::Expect { bytes: text.len() as u64 }).expect("expect json"))); }
                    let _ = tx.send(Push::Text(text));
                },
                Out::Close(sid) => if let Some(tx) = socks.remove(&sid) { let _ = tx.send(Push::Close); },
            }
        }
    }
}

/// The one-line installer (`irm <relay>/install | iex`), pointing back at this relay.
async fn install(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let host = headers.get(axum::http::header::HOST).and_then(|h| h.to_str().ok());
    match crate::install::installer_base(st.public.as_deref(), host) {
        Some(base) => ([(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")], crate::install::install_script(&base, &st.releases)).into_response(),
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// The download page: what Handoff is and the three steps to install it, with the one-line installer pointing at
/// this relay (the same address `install` uses).
async fn home(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let host = headers.get(axum::http::header::HOST).and_then(|h| h.to_str().ok());
    match crate::install::installer_base(st.public.as_deref(), host) {
        Some(base) => page(DOWNLOAD_PAGE.replace("{{RELAY}}", &base)),
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// An HTML page that is never cached nor framed.
fn page(html: String) -> Response {
    use axum::http::header;
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store"), (header::X_FRAME_OPTIONS, "DENY")], html).into_response()
}

/// Whether the request's `Origin` names the same host as its `Host` header; a request without `Origin` is refused.
fn same_origin(headers: &HeaderMap) -> bool {
    let get = |h: axum::http::header::HeaderName| headers.get(h).and_then(|v| v.to_str().ok());
    let origin = get(axum::http::header::ORIGIN).and_then(|o| o.split_once("://")).map(|(_, rest)| rest);
    origin.is_some_and(|o| Some(o) == get(axum::http::header::HOST))
}

fn digest(token: &str) -> String { use sha2::Digest; base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, sha2::Sha256::digest(token.as_bytes())) }

/// Who is acting as admin: `cloud` when `Authorization: Bearer` carries the token set by `with_events`, else the
/// admin e-mail of the request's session cookie, while the session is under 12 hours old and the address is still an
/// admin; expired sessions are forgotten on the way.
fn admin_of(s: &AppState, headers: &HeaderMap) -> Option<String> {
    let bearer = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    let cloud = s.events.as_ref().and_then(|(_, t)| t.as_deref()).filter(|t| !t.is_empty());
    if let (Some(b), Some(t)) = (bearer, cloud) { return (digest(b) == digest(t)).then(|| "cloud".to_string()) }
    let token = headers.get_all(axum::http::header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(ADMIN_COOKIE).and_then(|r| r.strip_prefix('=')))?;
    let now = (s.clock)();
    let mut sessions = s.admin.lock().unwrap();
    sessions.retain(|_, (_, exp)| *exp > now);
    sessions.get(&digest(token)).map(|(e, _)| e.clone()).filter(|e| s.auth.is_admin(e))
}

/// The admin page's list: the signed-in admin, the entries it added, the ones from the relay's configuration and
/// the admins.
fn admin_list(s: &AppState, me: &str) -> Response {
    Json(json!({ "eu": me, "extras": s.auth.extra_allow(), "fixas": s.auth.fixed_allow(), "admins": s.admins() })).into_response()
}

#[derive(Deserialize)]
struct EntryReq { entrada: String }

/// `POST /admin/api/codigo {email}`: sends a login code when the address is an admin, and answers 204 either way, so
/// the page never tells who is an admin. Only from the relay's own page.
async fn admin_code(State(s): State<AppState>, headers: HeaderMap, Json(r): Json<CodeReq>) -> Response {
    if !same_origin(&headers) { return fail(StatusCode::FORBIDDEN, "origin") }
    if !s.auth.is_admin(&r.email) { return StatusCode::NO_CONTENT.into_response() }
    match s.auth.request_code((s.clock)(), &r.email) { Ok(()) => StatusCode::NO_CONTENT.into_response(), Err(e) => auth_error(e) }
}

/// `POST /admin/api/entrar {email, code}`: for an admin with the right code, a 12-hour session in an HttpOnly,
/// SameSite=Strict cookie limited to `/admin` (and Secure on a public relay); a non-admin always gets `wrong_code`.
async fn admin_login(State(s): State<AppState>, headers: HeaderMap, Json(r): Json<VerifyReq>) -> Response {
    if !same_origin(&headers) { return fail(StatusCode::FORBIDDEN, "origin") }
    if !s.auth.is_admin(&r.email) { return fail(StatusCode::UNAUTHORIZED, "wrong_code") }
    let email = match s.auth.check_code((s.clock)(), &r.email, &r.code) { Ok(e) => e, Err(e) => return auth_error(e) };
    let mut raw = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut raw);
    let token = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, raw);
    s.admin.lock().unwrap().insert(digest(&token), (email.clone(), (s.clock)() + ADMIN_MS));
    let secure = if s.public.is_some() { "; Secure" } else { "" };
    let cookie = format!("{ADMIN_COOKIE}={token}; Path=/admin; HttpOnly; SameSite=Strict; Max-Age={}{secure}", ADMIN_MS / 1000);
    ([(axum::http::header::SET_COOKIE, cookie)], admin_list(&s, &email)).into_response()
}

/// `POST /admin/api/sair`: ends the session of the request's cookie.
async fn admin_logout(State(s): State<AppState>, headers: HeaderMap) -> Response {
    if !same_origin(&headers) { return fail(StatusCode::FORBIDDEN, "origin") }
    if let Some(t) = headers.get_all(axum::http::header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(ADMIN_COOKIE).and_then(|r| r.strip_prefix('='))) { s.admin.lock().unwrap().remove(&digest(t)); }
    ([(axum::http::header::SET_COOKIE, format!("{ADMIN_COOKIE}=; Path=/admin; Max-Age=0"))], StatusCode::NO_CONTENT).into_response()
}

/// `GET /admin/api/lista`: the list for a signed-in admin; `no_session` (401) otherwise.
async fn admin_get(State(s): State<AppState>, headers: HeaderMap) -> Response {
    match admin_of(&s, &headers) { Some(me) => admin_list(&s, &me), None => fail(StatusCode::UNAUTHORIZED, "no_session") }
}

/// `POST /admin/api/lista {entrada}` adds an address or `@domain` (`bad_email` when it is neither); `DELETE` with the
/// same body takes one of the added entries out. Both need a signed-in admin on the relay's own page and answer the
/// list as it is after the change.
async fn admin_edit(State(s): State<AppState>, method: axum::http::Method, headers: HeaderMap, Json(r): Json<EntryReq>) -> Response {
    if !same_origin(&headers) { return fail(StatusCode::FORBIDDEN, "origin") }
    let Some(me) = admin_of(&s, &headers) else { return fail(StatusCode::UNAUTHORIZED, "no_session") };
    if method == axum::http::Method::DELETE { s.auth.remove_allow(&r.entrada); }
    else if let Err(e) = s.auth.add_allow(&r.entrada) { return auth_error(e) }
    let now = (s.clock)();
    let outs = {
        let mut hub = s.hub.lock().unwrap();
        let gone: Vec<String> = hub.online().into_iter().filter(|e| !s.auth.allowed(e)).collect();
        gone.iter().flat_map(|e| hub.kick(now, e)).collect::<Vec<_>>()
    };
    s.deliver(outs);
    admin_list(&s, &me)
}

#[derive(Deserialize)]
struct PairReq { email: String, par: String }

/// `POST /admin/api/encerrar {email, par}`: ends the connections between the two addresses and cancels the pairing
/// requests between them (`Hub::end_pair`), answering 204; `no_such_pair` (404) when nothing links them. Needs an
/// admin on the relay's own page.
async fn admin_end(State(s): State<AppState>, headers: HeaderMap, Json(r): Json<PairReq>) -> Response {
    if !same_origin(&headers) { return fail(StatusCode::FORBIDDEN, "origin") }
    if admin_of(&s, &headers).is_none() { return fail(StatusCode::UNAUTHORIZED, "no_session") }
    let ended = s.hub.lock().unwrap().end_pair((s.clock)(), &r.email.to_lowercase(), &r.par.to_lowercase());
    match ended { Some(outs) => { s.deliver(outs); StatusCode::NO_CONTENT.into_response() } None => fail(StatusCode::NOT_FOUND, "no_such_pair") }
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
        .route("/admin/api/codigo", post(admin_code))
        .route("/admin/api/entrar", post(admin_login))
        .route_layer(axum::middleware::from_fn_with_state(state.clone(), limited));
    Router::new()
        .merge(login)
        .route("/ws", get(ws))
        .route("/install", get(install))
        .route("/info", get(|State(s): State<AppState>| async move { Json(s.info()) }))
        .route("/version", get(|State(s): State<AppState>| async move { axum::response::Redirect::temporary(&format!("{}/version", s.releases)) }))
        .route("/download/{name}", get(download))
        .route("/", get(home))
        .route("/orb.png", get(|| async { ([(axum::http::header::CONTENT_TYPE, "image/png"), (axum::http::header::CACHE_CONTROL, "public, max-age=86400")], crate::auth::ORB_PNG) }))
        .route("/admin", get(|| async { page(ADMIN_PAGE.to_string()) }))
        .route("/admin/api/lista", get(admin_get).post(admin_edit).delete(admin_edit))
        .route("/admin/api/sair", post(admin_logout))
        .route("/admin/api/encerrar", post(admin_end))
        .with_state(state)
}

/// Serves until the listener closes, with the hub's clock ticking every 500 ms and, when `with_events` set a
/// target, the queued events going to the Cloud every 5 seconds. A batch the Cloud does not take goes back to the
/// queue for the next round and the failure is written to stderr.
pub async fn serve(listener: tokio::net::TcpListener, state: AppState) -> anyhow::Result<()> {
    if let Some((url, token)) = state.events.clone() {
        let hub = state.hub.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(5));
            loop {
                every.tick().await;
                let batch = hub.lock().unwrap().drain_events();
                if batch.is_empty() { continue }
                if let Err(e) = crate::events::post(&url, token.as_deref(), &batch).await {
                    eprintln!("eventos para o Cloud: {e:#}");
                    hub.lock().unwrap().requeue_events(batch);
                }
            }
        });
    }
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
/// The address the socket came from (`client_ip`) goes to the hub for the session's `entrada` event.
async fn ws(State(s): State<AppState>, peer: Option<axum::Extension<ConnectInfo<std::net::SocketAddr>>>, headers: HeaderMap, up: WebSocketUpgrade) -> Response {
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    let Some(email) = token.and_then(|t| s.auth.email_for(t)) else { return fail(StatusCode::UNAUTHORIZED, "bad_token") };
    // room for a package just over the limit to reach the Hub and get `too_large` instead of a dropped socket
    let limit = 2 * MAX_SEALED_BYTES;
    let ip = client_ip(&headers, peer.map(|c| c.0.0.ip()), s.public.is_some()).map(|ip| ip.to_string());
    up.max_message_size(limit).max_frame_size(limit).on_upgrade(move |sock| session(s, email, ip, sock))
}

async fn session(s: AppState, email: String, ip: Option<String>, sock: WebSocket) {
    let sid = SessionId(s.next.fetch_add(1, Ordering::Relaxed));
    let (tx, mut rx) = mpsc::unbounded_channel();
    s.socks.lock().unwrap().insert(sid, tx);
    let outs = {
        let mut hub = s.hub.lock().unwrap();
        let outs = hub.connect((s.clock)(), sid, &email);
        if let Some(ip) = ip { hub.set_ip(sid, ip) }
        outs
    };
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
