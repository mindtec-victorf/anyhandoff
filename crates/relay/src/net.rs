//! HTTP login and the WebSocket bridge. All logic lives in `Hub` and `Auth`; this only moves bytes.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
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
}

impl AppState {
    pub fn new(hub: Hub, auth: Auth, clock: Arc<dyn Fn() -> u64 + Send + Sync>) -> AppState {
        AppState { hub: Arc::new(Mutex::new(hub)), auth: Arc::new(auth), clock, socks: Arc::default(), next: Arc::new(AtomicU64::new(1)), dist: None, public: None }
    }

    pub fn with_dist(mut self, dir: std::path::PathBuf) -> AppState { self.dist = Some(dir); self }
    /// The address the installer hands out instead of the request's `Host` (`HANDOFF_PUBLIC_URL`).
    pub fn with_public(mut self, url: String) -> AppState { self.public = Some(url); self }

    fn deliver(&self, outs: Vec<Out>) {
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

/// One of the programs, from `HANDOFF_DIST`; any other name is 404.
async fn download(State(st): State<AppState>, axum::extract::Path(name): axum::extract::Path<String>) -> Response {
    let (Some(file), Some(dir)) = (crate::install::download_name(&name), st.dist.as_ref()) else { return StatusCode::NOT_FOUND.into_response() };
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

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/auth/code", post(code))
        .route("/auth/verify", post(verify))
        .route("/ws", get(ws))
        .route("/install", get(install))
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
    axum::serve(listener, router(state)).await?;
    Ok(())
}

fn fail(status: StatusCode, code: &str) -> Response { (status, Json(json!({ "error": code }))).into_response() }

fn auth_error(e: AuthError) -> Response {
    match e {
        AuthError::BadEmail => fail(StatusCode::BAD_REQUEST, "bad_email"),
        AuthError::NotAllowed => fail(StatusCode::FORBIDDEN, "not_allowed"),
        AuthError::TooSoon => fail(StatusCode::TOO_MANY_REQUESTS, "too_soon"),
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

async fn code(State(s): State<AppState>, Json(r): Json<CodeReq>) -> Response {
    match s.auth.request_code((s.clock)(), &r.email) { Ok(()) => StatusCode::NO_CONTENT.into_response(), Err(e) => auth_error(e) }
}

async fn verify(State(s): State<AppState>, Json(r): Json<VerifyReq>) -> Response {
    match s.auth.verify((s.clock)(), &r.email, &r.code) { Ok(token) => Json(json!({ "token": token })).into_response(), Err(e) => auth_error(e) }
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
            Ok(msg) => s.hub.lock().unwrap().handle((s.clock)(), sid, msg),
            Err(_) => vec![Out::To(sid, ServerMsg::Error { code: "bad_json".into() })],
        };
        s.deliver(outs);
    }
    let outs = s.hub.lock().unwrap().disconnect((s.clock)(), sid);
    s.deliver(outs);
    s.socks.lock().unwrap().remove(&sid);
    writer.abort();
}
