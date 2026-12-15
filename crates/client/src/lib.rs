//! Client library: login, live session, heartbeats. Used by the gatekeeper and the tray app.
use std::time::Duration;

use anyhow::{Context, bail};
use futures_util::{SinkExt, StreamExt};
use proto::msg::{ClientMsg, ServerMsg, Status};
use proto::seal::KeyPair;
use proto::timing::{MAX_SEALED_BYTES, Timings};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// A live connection: send with `tx`, read the relay with `rx`. Dropping it closes the socket.
pub struct Session {
    pub tx: mpsc::Sender<ClientMsg>,
    pub rx: mpsc::Receiver<ServerMsg>,
}

pub fn http_to_ws(base: &str) -> String {
    let base = base.trim_end_matches('/');
    if let Some(rest) = base.strip_prefix("https://") { format!("wss://{rest}") }
    else if let Some(rest) = base.strip_prefix("http://") { format!("ws://{rest}") }
    else { base.to_string() }
}

async fn post(base: &str, path: &str, body: serde_json::Value) -> anyhow::Result<reqwest::Response> {
    Ok(reqwest::Client::new().post(format!("{}{path}", base.trim_end_matches('/'))).json(&body).send().await?)
}

pub async fn request_code(base: &str, email: &str) -> anyhow::Result<()> {
    let r = post(base, "/auth/code", serde_json::json!({ "email": email })).await?;
    if !r.status().is_success() { bail!("request_code: {} {}", r.status(), r.text().await.unwrap_or_default()) }
    Ok(())
}

pub async fn verify(base: &str, email: &str, code: &str) -> anyhow::Result<String> {
    let r = post(base, "/auth/verify", serde_json::json!({ "email": email, "code": code })).await?;
    if !r.status().is_success() { bail!("verify: {} {}", r.status(), r.text().await.unwrap_or_default()) }
    let v: serde_json::Value = r.json().await?;
    Ok(v["token"].as_str().context("verify: no token")?.to_string())
}

/// What the relay at `base` says about itself (`GET /info`), within 5 s.
pub async fn info(base: &str) -> anyhow::Result<proto::msg::RelayInfo> {
    let r = reqwest::Client::builder().timeout(Duration::from_secs(5)).build()?.get(format!("{}/info", base.trim_end_matches('/'))).send().await?;
    if !r.status().is_success() { bail!("info: {}", r.status()) }
    Ok(r.json().await?)
}

pub async fn connect(base: &str, token: &str, keys: &KeyPair, status: Status) -> anyhow::Result<Session> {
    connect_with(base, token, keys, status, Timings::default().heartbeat_ms).await
}

/// As `connect`, with the heartbeat interval spelled out (tests run the relay on short timings). Every beat sends a
/// `Heartbeat` and a WebSocket ping; the session ends (its `rx` closes) when nothing at all, not even a pong, arrives
/// for 10 beats or 30 s, whichever is longer, so a connection left dead by a network change is noticed and the caller
/// reconnects; a message announced by `Expect` gets as long as it takes at `MIN_UPLOAD_BYTES_PER_S`.
pub async fn connect_with(base: &str, token: &str, keys: &KeyPair, status: Status, heartbeat_ms: u64) -> anyhow::Result<Session> {
    let silence = Duration::from_millis(10 * heartbeat_ms).max(Duration::from_secs(30));
    open_session(base, token, keys, status, heartbeat_ms, silence).await
}

/// The session behind `connect_with`, ending after `silence` with nothing received.
async fn open_session(base: &str, token: &str, keys: &KeyPair, status: Status, heartbeat_ms: u64, silence: Duration) -> anyhow::Result<Session> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = format!("{}/ws", http_to_ws(base)).into_client_request()?;
    req.headers_mut().insert("authorization", format!("Bearer {token}").parse()?);
    let limit = 4 * MAX_SEALED_BYTES;
    let config = WebSocketConfig::default().max_message_size(Some(limit)).max_frame_size(Some(limit));
    let (ws, _) = tokio_tungstenite::connect_async_with_config(req, Some(config), false).await?;
    let (mut sink, mut stream) = ws.split();
    let hello = ClientMsg::Hello { pubkey: keys.public_b64(), status };
    sink.send(Message::Text(serde_json::to_string(&hello)?.into())).await?;

    let (tx, mut out_rx) = mpsc::channel::<ClientMsg>(64);
    let (in_tx, rx) = mpsc::channel::<ServerMsg>(64);
    tokio::spawn(async move {
        let mut beat = tokio::time::interval(Duration::from_millis(heartbeat_ms));
        loop {
            let msg = tokio::select! {
                m = out_rx.recv() => match m { Some(m) => m, None => break },
                _ = beat.tick() => {
                    if sink.send(Message::Ping(Vec::new().into())).await.is_err() { break }
                    ClientMsg::Heartbeat
                }
            };
            let Ok(text) = serde_json::to_string(&msg) else { continue };
            if text.len() > 1024 * 1024 {
                let expect = serde_json::to_string(&ClientMsg::Expect { bytes: text.len() as u64 }).expect("expect json");
                if sink.send(Message::Text(expect.into())).await.is_err() { break }
            }
            if sink.send(Message::Text(text.into())).await.is_err() { break }
        }
        let _ = sink.close().await;
    });
    tokio::spawn(async move {
        let mut wait = silence;
        while let Ok(Some(Ok(m))) = tokio::time::timeout(wait, stream.next()).await {
            wait = silence;
            let Message::Text(t) = m else { continue };
            let Ok(msg) = serde_json::from_str::<ServerMsg>(&t) else { continue };
            if let ServerMsg::Expect { bytes } = msg {
                wait = silence.max(Duration::from_millis(bytes.min(4 * MAX_SEALED_BYTES as u64) * 1000 / proto::timing::MIN_UPLOAD_BYTES_PER_S));
                continue;
            }
            if in_tx.send(msg).await.is_err() { break }
        }
    });
    Ok(Session { tx, rx })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures_util::StreamExt;
    use proto::msg::Status;
    use proto::seal::KeyPair;

    use super::{http_to_ws, open_session};

    /// A WebSocket server on a free port; `alive` keeps reading the socket (so it answers pings), otherwise it
    /// reads only the Hello and then neither reads nor writes, as a peer behind a network that went away.
    async fn server(alive: bool) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let _hello = ws.next().await;
            if alive { while ws.next().await.is_some() {} } else { tokio::time::sleep(Duration::from_secs(60)).await; drop(ws) }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn a_silent_relay_ends_the_session() {
        let mut s = open_session(&server(false).await, "t", &KeyPair::generate(), Status::Available, 50, Duration::from_millis(500)).await.unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(2), s.rx.recv()).await;
        assert!(matches!(ended, Ok(None)), "the session must close by itself: {ended:?}");
    }

    #[tokio::test]
    async fn an_idle_relay_that_answers_pings_keeps_the_session() {
        let mut s = open_session(&server(true).await, "t", &KeyPair::generate(), Status::Available, 50, Duration::from_millis(500)).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(600), s.rx.recv()).await.is_err(), "still open after twelve beats");
    }

    #[test]
    fn http_becomes_ws() {
        assert_eq!(http_to_ws("http://127.0.0.1:8787/"), "ws://127.0.0.1:8787");
        assert_eq!(http_to_ws("https://relay.example.com"), "wss://relay.example.com");
    }
}
