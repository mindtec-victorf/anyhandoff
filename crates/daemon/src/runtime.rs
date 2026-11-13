//! The daemon's loop: one task owns the Gate; the relay link, the local API and deliveries feed it.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use local::{LocalEvent, LocalReq};
use proto::msg::{ClientMsg, ServerMsg, Status};
use tokio::sync::{Notify, broadcast, mpsc};

use crate::api::{self, GateInput};
use crate::gate::{Action, Gate};
use crate::ports::{Agents, Courier};
use crate::store::DaemonStore;

pub struct Ports { pub agents: Arc<dyn Agents>, pub courier: Arc<dyn Courier> }

type RelayTx = Arc<Mutex<Option<mpsc::Sender<ClientMsg>>>>;

pub async fn run(store: DaemonStore, ports: Ports, local: tokio::net::TcpListener) -> anyhow::Result<()> {
    let (gate_tx, mut gate_rx) = mpsc::channel::<GateInput>(256);
    let (events, _) = broadcast::channel::<LocalEvent>(256);
    let relay_tx: RelayTx = Arc::default();
    let relink = Arc::new(Notify::new());

    tokio::spawn(api::serve(local, store.local_secret(), gate_tx.clone(), events.clone()));
    tokio::spawn(relay_loop(store.clone(), gate_tx.clone(), relay_tx.clone(), relink.clone()));

    let mut gate = Gate::new(store.clone(), ports.agents.clone());
    while let Some(input) = gate_rx.recv().await {
        let actions = match input {
            GateInput::Local(LocalReq::Login { email }) => { login_code(store.clone(), email, events.clone()); continue }
            GateInput::Local(LocalReq::Code { email, code }) => { login_verify(store.clone(), email, code, events.clone(), relink.clone()); continue }
            GateInput::Local(LocalReq::Logout) => {
                store.set_token(None);
                relink.notify_one();
                let _ = events.send(LocalEvent::State { email: None, dnd: false, conns: vec![], mailbox: 0 });
                continue
            }
            GateInput::Local(req) => gate.on_local(req),
            GateInput::Relay(msg) => gate.on_relay(msg),
            GateInput::Delivery { pkg, chat, result } => gate.on_delivery(pkg, chat, result),
        };
        for a in actions {
            match a {
                Action::Relay(m) => {
                    let tx = relay_tx.lock().unwrap().clone();
                    match tx { Some(tx) => { let _ = tx.send(m).await; } None => { let _ = events.send(LocalEvent::Error { code: "offline".into() }); } }
                }
                Action::Ui(e) => { let _ = events.send(e); }
                Action::Deliver { pkg, sender, chat, text } => {
                    let (courier, back) = (ports.courier.clone(), gate_tx.clone());
                    tokio::spawn(async move {
                        let c = chat.clone();
                        let result = tokio::task::spawn_blocking(move || courier.deliver(&sender, &c, &text)).await.unwrap_or_else(|e| Err(e.to_string()));
                        let _ = back.send(GateInput::Delivery { pkg, chat, result }).await;
                    });
                }
            }
        }
    }
    Ok(())
}

fn login_code(store: DaemonStore, email: String, events: broadcast::Sender<LocalEvent>) {
    tokio::spawn(async move {
        let ev = match client::request_code(&store.config().relay, &email).await {
            Ok(()) => LocalEvent::CodeSent,
            Err(e) => LocalEvent::LoginError { code: e.to_string() },
        };
        let _ = events.send(ev);
    });
}

fn login_verify(store: DaemonStore, email: String, code: String, events: broadcast::Sender<LocalEvent>, relink: Arc<Notify>) {
    tokio::spawn(async move {
        match client::verify(&store.config().relay, &email, &code).await {
            Ok(token) => {
                store.set_token(Some(&token));
                let mut cfg = store.config();
                cfg.email = Some(email);
                store.set_config(&cfg);
                relink.notify_one();
            }
            Err(e) => { let _ = events.send(LocalEvent::LoginError { code: e.to_string() }); }
        }
    });
}

/// Keeps one relay session alive while there is a token; reconnects with backoff 1 s → 30 s.
async fn relay_loop(store: DaemonStore, gate: mpsc::Sender<GateInput>, relay_tx: RelayTx, relink: Arc<Notify>) {
    let mut backoff = Duration::from_secs(1);
    loop {
        if let Some(token) = store.token() {
            if let Ok(mut s) = client::connect(&store.config().relay, &token, &store.keys(), Status::Available).await {
                backoff = Duration::from_secs(1);
                *relay_tx.lock().unwrap() = Some(s.tx.clone());
                loop {
                    tokio::select! {
                        m = s.rx.recv() => match m {
                            Some(ServerMsg::Kicked) => { store.set_token(None); break }
                            Some(m) => if gate.send(GateInput::Relay(m)).await.is_err() { return },
                            None => break,
                        },
                        _ = relink.notified() => break,
                    }
                }
                *relay_tx.lock().unwrap() = None;
                continue;
            }
        }
        tokio::select! { _ = tokio::time::sleep(backoff) => {}, _ = relink.notified() => {} }
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}
