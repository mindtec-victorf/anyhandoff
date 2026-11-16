//! The WebSocket to handoffd. Events become `Ui::on_event`; requests from the UI go out. Reconnects every 2 s.
use std::path::PathBuf;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use local::{LocalEvent, LocalReq};
use rune::AppHandle;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::State;

fn state_dir() -> PathBuf {
    std::env::var_os("HANDOFF_DIR").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default()).join(".handoff"))
}

/// Starts handoffd.exe from the app's own folder, hidden, when it isn't answering yet.
fn start_daemon() {
    let Some(exe) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("handoffd.exe"))) else { return };
    if !exe.exists() { return }
    let mut cmd = std::process::Command::new(exe);
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); } // CREATE_NO_WINDOW
    let _ = cmd.spawn();
}

/// Runs the link on its own thread; returns where the UI sends requests.
pub fn start(handle: AppHandle<State>) -> mpsc::UnboundedSender<LocalReq> {
    let (tx, mut rx) = mpsc::unbounded_channel::<LocalReq>();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("tokio");
        rt.block_on(async move {
            let url = std::env::var("HANDOFF_LOCAL").unwrap_or_else(|_| "ws://127.0.0.1:8788/local".into());
            let mut tried_daemon = false;
            loop {
                let secret = std::fs::read_to_string(state_dir().join("local.secret")).unwrap_or_default();
                let ws = async {
                    let mut req = url.as_str().into_client_request().ok()?;
                    req.headers_mut().insert("authorization", format!("Bearer {}", secret.trim()).parse().ok()?);
                    tokio_tungstenite::connect_async(req).await.ok().map(|(ws, _)| ws)
                }.await;
                let Some(ws) = ws else {
                    if !tried_daemon { tried_daemon = true; start_daemon(); }
                    handle.update(|s, tx| { s.ui.connected(false); s.after(); moving(tx); });
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                };
                handle.update(|s, tx| { s.ui.connected(true); s.pin_hint_once(); s.send(vec![LocalReq::Conns]); s.after(); moving(tx); });
                let (mut sink, mut stream) = ws.split();
                loop {
                    tokio::select! {
                        m = stream.next() => match m {
                            Some(Ok(Message::Text(t))) => if let Ok(ev) = serde_json::from_str::<LocalEvent>(&t) {
                                handle.update(move |s, tx| { s.t = s.now(); let r = s.ui.on_event(ev, s.t); s.send(r); s.after(); moving(tx); });
                            },
                            Some(Ok(_)) => {}
                            _ => break,
                        },
                        r = rx.recv() => match r {
                            Some(r) => if sink.send(Message::Text(serde_json::to_string(&r).unwrap_or_default().into())).await.is_err() { break },
                            None => return,
                        },
                    }
                }
                handle.update(|s, tx| { s.ui.connected(false); s.after(); moving(tx); });
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    });
    tx
}

/// What the network brings animates like a click would: without this Rune lands it at once
/// (the "animation only plays with the mouse over it" of the spike).
fn moving(tx: &mut rune::Tx) { tx.animated(); tx.motion(crate::SPRING); tx.wake_after(std::time::Duration::from_millis(16)); }
