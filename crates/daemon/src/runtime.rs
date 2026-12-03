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

/// How often parked texts are checked against the open chats.
const PARKED_CHECK: Duration = Duration::from_secs(20);

/// At most this many `claude -p` deliveries run at once, across all chats.
const MAX_PARALLEL_DELIVERIES: usize = 3;

struct Job { pkg: Option<String>, sender: String, chat: String, text: String }

/// One FIFO worker per chat keeps a chat's messages in order; a semaphore caps the processes overall.
struct Deliveries { queues: std::collections::HashMap<String, mpsc::UnboundedSender<Job>>, limit: Arc<tokio::sync::Semaphore>, courier: Arc<dyn Courier>, back: mpsc::Sender<GateInput> }

/// One line per delivery step in `deliveries.log`: the daemon runs hidden, this is how a failure is seen.
pub fn log_delivery(store: &DaemonStore, chat: &str, what: &str) {
    use std::io::Write;
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(store.paths.file("deliveries.log")) {
        let _ = writeln!(f, "{ms} {chat} {}", what.replace('\n', " "));
    }
}

impl Deliveries {
    fn push(&mut self, job: Job) {
        let tx = self.queues.entry(job.chat.clone()).or_insert_with(|| {
            let (tx, mut rx) = mpsc::unbounded_channel::<Job>();
            let (limit, courier, back) = (self.limit.clone(), self.courier.clone(), self.back.clone());
            tokio::spawn(async move {
                while let Some(j) = rx.recv().await {
                    let _permit = limit.acquire().await;
                    let (c, chat) = (courier.clone(), j.chat.clone());
                    let result = tokio::task::spawn_blocking(move || c.deliver(&j.sender, &j.chat, &j.text)).await.unwrap_or_else(|e| Err(e.to_string()));
                    let _ = back.send(GateInput::Delivery { pkg: j.pkg, chat, result }).await;
                }
            });
            tx
        });
        let _ = tx.send(job);
    }
}

pub async fn run(store: DaemonStore, ports: Ports, local: tokio::net::TcpListener) -> anyhow::Result<()> {
    let (gate_tx, mut gate_rx) = mpsc::channel::<GateInput>(256);
    let (events, _) = broadcast::channel::<LocalEvent>(256);
    let relay_tx: RelayTx = Arc::default();
    let relink = Arc::new(Notify::new());

    tokio::spawn(api::serve(local, store.local_secret(), gate_tx.clone(), events.clone()));
    tokio::spawn(relay_loop(store.clone(), gate_tx.clone(), relay_tx.clone(), relink.clone()));
    let tick_tx = gate_tx.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(PARKED_CHECK);
        loop { every.tick().await; if tick_tx.send(GateInput::Tick).await.is_err() { break } }
    });

    let mut gate = Gate::new(store.clone(), ports.agents.clone());
    let mut deliveries = Deliveries { queues: Default::default(), limit: Arc::new(tokio::sync::Semaphore::new(MAX_PARALLEL_DELIVERIES)), courier: ports.courier.clone(), back: gate_tx.clone() };
    while let Some(input) = gate_rx.recv().await {
        let actions = match input {
            GateInput::Local(LocalReq::Login { email }) => { login_code(store.clone(), email, events.clone()); continue }
            GateInput::Local(LocalReq::Code { email, code }) => { login_verify(store.clone(), email, code, events.clone(), relink.clone()); continue }
            GateInput::Local(LocalReq::SetRelay { url }) => {
                if switch_relay(&store, &url) {
                    relink.notify_one();
                    gate.signed_out();
                    let _ = events.send(gate.state_event());
                } else {
                    let _ = events.send(LocalEvent::Error { code: "bad_relay_url".into() });
                }
                continue
            }
            GateInput::Local(LocalReq::Logout) => {
                store.set_token(None);
                relink.notify_one();
                gate.signed_out();
                let _ = events.send(gate.state_event());
                continue
            }
            GateInput::Local(req) => gate.on_local(req),
            GateInput::Relay(msg) => gate.on_relay(msg),
            GateInput::Tick => gate.tick(),
            GateInput::Delivery { pkg, chat, result } => {
                log_delivery(&store, &chat, &match &result { Ok(()) => "entregue".to_string(), Err(e) => format!("falhou: {e}") });
                gate.on_delivery(pkg, chat, result)
            }
        };
        for a in actions {
            match a {
                Action::Relay(m) => {
                    let tx = relay_tx.lock().unwrap().clone();
                    match tx { Some(tx) => { let _ = tx.send(m).await; } None => { let _ = events.send(LocalEvent::Error { code: "offline".into() }); } }
                }
                Action::Ui(e) => { let _ = events.send(e); }
                Action::Deliver { pkg, sender, chat, text } => { log_delivery(&store, &chat, "começou"); deliveries.push(Job { pkg, sender, chat, text }) }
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

/// Points this PC at another relay: its accounts are not the old one's, so the token and the
/// e-mail go; the relay loop reconnects there. `false` (nothing changed) for a broken address.
pub(crate) fn switch_relay(store: &DaemonStore, url: &str) -> bool {
    let url = url.trim().trim_end_matches('/');
    let ok = (url.starts_with("http://") || url.starts_with("https://")) && url.len() > 8 && !url.contains(char::is_whitespace);
    if !ok { return false }
    let mut cfg = store.config();
    cfg.relay = url.to_string();
    cfg.email = None;
    store.set_config(&cfg);
    store.set_token(None);
    true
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

#[cfg(test)]
mod tests {
    #[test]
    fn every_delivery_leaves_a_line_in_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::DaemonStore::new(Paths::new(dir.path().join("h"))).unwrap();
        super::log_delivery(&store, "[IFS] CasasTemporada", "começou");
        super::log_delivery(&store, "[IFS] CasasTemporada", &format!("{:?}", Err::<(), _>("timeout")));
        let log = std::fs::read_to_string(store.paths.file("deliveries.log")).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("[IFS] CasasTemporada") && lines[0].ends_with("começou"));
        assert!(lines[1].contains("timeout"));
    }

    use crate::paths::Paths;
    use crate::store::DaemonStore;

    #[test]
    fn changing_relay_signs_out() {
        let dir = tempfile::tempdir().unwrap();
        let store = DaemonStore::new(Paths::new(dir.path().join("h"))).unwrap();
        let mut cfg = store.config(); cfg.email = Some("v@m.com".into()); store.set_config(&cfg);
        store.set_token(Some("t0k3n"));
        assert!(super::switch_relay(&store, "http://10.0.0.9:8787"));
        assert_eq!(store.config().relay, "http://10.0.0.9:8787");
        assert_eq!(store.config().email, None, "an account of the old relay");
        assert_eq!(store.token(), None);
        // a broken address changes nothing
        assert!(!super::switch_relay(&store, "ftp://x y"));
        assert_eq!(store.config().relay, "http://10.0.0.9:8787");
    }
}
