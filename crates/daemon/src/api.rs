//! The local WebSocket the tray app and handoff-mcp talk to. Guarded by ~/.handoff/local.secret.
use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use local::{LocalEvent, LocalReq};
use proto::msg::ServerMsg;
use tokio::sync::{broadcast, mpsc};

/// Everything the gate's loop consumes.
#[derive(Debug)]
pub enum GateInput {
    Local(LocalReq),
    Relay(ServerMsg),
    Delivery { pkg: Option<String>, chat: String, result: Result<(), String> },
    /// The periodic check that delivers parked texts whose chat is open again.
    Tick,
}

#[derive(Clone)]
struct Api { secret: String, gate: mpsc::Sender<GateInput>, events: broadcast::Sender<LocalEvent> }

pub async fn serve(listener: tokio::net::TcpListener, secret: String, gate: mpsc::Sender<GateInput>, events: broadcast::Sender<LocalEvent>) -> anyhow::Result<()> {
    let app = Router::new().route("/local", get(upgrade)).with_state(Api { secret, gate, events });
    axum::serve(listener, app).await?;
    Ok(())
}

async fn upgrade(State(api): State<Api>, headers: HeaderMap, up: WebSocketUpgrade) -> Response {
    let ok = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) == Some(api.secret.as_str());
    if !ok { return StatusCode::UNAUTHORIZED.into_response(); }
    up.on_upgrade(move |sock| client(api, sock))
}

async fn client(api: Api, sock: WebSocket) {
    let (mut sink, mut stream) = sock.split();
    let mut events = api.events.subscribe();
    let (direct_tx, mut direct_rx) = mpsc::channel::<LocalEvent>(8);
    let writer = tokio::spawn(async move {
        loop {
            let ev = tokio::select! {
                e = events.recv() => match e { Ok(e) => e, Err(broadcast::error::RecvError::Lagged(_)) => continue, Err(_) => break },
                e = direct_rx.recv() => match e { Some(e) => e, None => break },
            };
            let Ok(text) = serde_json::to_string(&ev) else { continue };
            if sink.send(Message::Text(text.into())).await.is_err() { break }
        }
    });
    while let Some(Ok(m)) = stream.next().await {
        let Message::Text(t) = m else { continue };
        match serde_json::from_str::<LocalReq>(&t) {
            Ok(req) => if api.gate.send(GateInput::Local(req)).await.is_err() { break },
            Err(_) => { let _ = direct_tx.send(LocalEvent::Error { code: "bad_json".into() }).await; }
        }
    }
    writer.abort();
}

#[cfg(test)]
mod tests {
    use tokio::sync::{broadcast, mpsc};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use futures_util::SinkExt;

    use super::*;

    async fn start() -> (String, mpsc::Receiver<GateInput>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/local", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel(8);
        let (events, _) = broadcast::channel(8);
        tokio::spawn(serve(listener, "s3cret".into(), tx, events));
        (url, rx)
    }

    #[tokio::test]
    async fn local_api_refuses_without_the_secret() {
        let (url, _rx) = start().await;
        assert!(tokio_tungstenite::connect_async(url).await.is_err());
    }

    #[tokio::test]
    async fn local_api_turns_text_into_requests() {
        let (url, mut rx) = start().await;
        let mut req = url.into_client_request().unwrap();
        req.headers_mut().insert("authorization", "Bearer s3cret".parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        ws.send(tokio_tungstenite::tungstenite::Message::Text(r#"{"t":"conns"}"#.into())).await.unwrap();
        let got = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(got, GateInput::Local(local::LocalReq::Conns)));
    }
}
