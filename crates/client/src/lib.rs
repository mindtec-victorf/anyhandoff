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

pub async fn connect(base: &str, token: &str, keys: &KeyPair, status: Status) -> anyhow::Result<Session> {
    connect_with(base, token, keys, status, Timings::default().heartbeat_ms).await
}

/// As `connect`, with the heartbeat interval spelled out (tests run the relay on short timings).
pub async fn connect_with(base: &str, token: &str, keys: &KeyPair, status: Status, heartbeat_ms: u64) -> anyhow::Result<Session> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = format!("{}/ws", http_to_ws(base)).into_client_request()?;
    req.headers_mut().insert("authorization", format!("Bearer {token}").parse()?);
    // a full mailbox listing or a 20 MiB package must fit in one message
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
                _ = beat.tick() => ClientMsg::Heartbeat,
            };
            let Ok(text) = serde_json::to_string(&msg) else { continue };
            if sink.send(Message::Text(text.into())).await.is_err() { break }
        }
        let _ = sink.close().await;
    });
    tokio::spawn(async move {
        while let Some(Ok(m)) = stream.next().await {
            let Message::Text(t) = m else { continue };
            let Ok(msg) = serde_json::from_str::<ServerMsg>(&t) else { continue };
            if in_tx.send(msg).await.is_err() { break }
        }
    });
    Ok(Session { tx, rx })
}

#[cfg(test)]
mod tests {
    use super::http_to_ws;

    #[test]
    fn http_becomes_ws() {
        assert_eq!(http_to_ws("http://127.0.0.1:8787/"), "ws://127.0.0.1:8787");
        assert_eq!(http_to_ws("https://relay.example.com"), "wss://relay.example.com");
    }
}
