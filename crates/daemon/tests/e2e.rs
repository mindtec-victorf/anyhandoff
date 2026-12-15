//! A real relay and two real daemons in one process; only the chats are faked (FakeAgents, FakeCourier).
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use daemon::paths::Paths;
use daemon::ports::{Agents, Courier};
use daemon::runtime::{Ports, run};
use daemon::store::{Config, DaemonStore};
use futures_util::{SinkExt, StreamExt};
use local::{LocalChat, LocalEvent, LocalReq};
use proto::msg::PairState;
use proto::timing::Timings;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

#[derive(Default)]
struct Capture(Mutex<HashMap<String, String>>);
impl relay::auth::Mailer for Capture {
    fn send_code(&self, email: &str, code: &str) -> anyhow::Result<()> { self.0.lock().unwrap().insert(email.into(), code.into()); Ok(()) }
}

struct Chats(Mutex<Vec<String>>);
impl Agents for Chats {
    fn list(&self) -> Option<Vec<LocalChat>> { Some(self.0.lock().unwrap().iter().map(|n| LocalChat { name: n.clone(), session_id: n.clone(), busy: false, app: false }).collect()) }
}

#[derive(Default)]
struct Posted(Mutex<Vec<(String, String, String)>>);
impl Courier for Posted {
    fn deliver(&self, sender: &str, chat: &str, text: &str) -> Result<(), String> {
        // a slow first word exposes deliveries that overtake each other
        if text.starts_with("um\n") { std::thread::sleep(Duration::from_millis(300)); }
        self.0.lock().unwrap().push((sender.into(), chat.into(), text.into()));
        Ok(())
    }
}

type Ui = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn relay() -> (String, Arc<Capture>) {
    let store = Arc::new(relay::store::MemStore::default());
    let mail = Arc::new(Capture::default());
    let clock = Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64);
    let state = relay::net::AppState::new(relay::hub::Hub::new(Timings::default(), store.clone()), relay::auth::Auth::new(store, mail.clone()), clock);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(relay::net::serve(l, state));
    (base, mail)
}

/// Starts a daemon with one fake chat; returns its UI socket, its chats and what it posted.
async fn daemon(base: &str, dir: &std::path::Path, chat: &str) -> (Ui, Arc<Chats>, Arc<Posted>) {
    let store = DaemonStore::new(Paths::new(dir.to_path_buf())).unwrap();
    store.set_config(&Config { relay: base.into(), email: None });
    let (chats, posted) = (Arc::new(Chats(Mutex::new(vec![chat.into()]))), Arc::new(Posted::default()));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/local", l.local_addr().unwrap());
    let secret = store.local_secret();
    tokio::spawn(run(store, Ports { agents: chats.clone(), courier: posted.clone() }, l));
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert("authorization", format!("Bearer {secret}").parse().unwrap());
    let (ui, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    (ui, chats, posted)
}

async fn send(ui: &mut Ui, r: LocalReq) { ui.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await.unwrap(); }

async fn wait<R>(ui: &mut Ui, mut pick: impl FnMut(&LocalEvent) -> Option<R>) -> R {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let Some(Ok(Message::Text(t))) = ui.next().await else { panic!("ui closed") };
            if let Some(r) = pick(&serde_json::from_str(&t).unwrap()) { return r; }
        }
    }).await.expect("timed out")
}

async fn posted_until(p: &Posted, n: usize) -> Vec<(String, String, String)> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop { let v = p.0.lock().unwrap().clone(); if v.len() >= n { return v; } tokio::time::sleep(Duration::from_millis(20)).await; }
    }).await.expect("nothing posted")
}

async fn login(ui: &mut Ui, mail: &Capture, email: &str) {
    send(ui, LocalReq::Login { email: email.into() }).await;
    wait(ui, |e| matches!(e, LocalEvent::CodeSent).then_some(())).await;
    let code = mail.0.lock().unwrap()[email].clone();
    send(ui, LocalReq::Code { email: email.into(), code }).await;
    wait(ui, |e| matches!(e, LocalEvent::State { email: Some(_), .. }).then_some(())).await;
}

#[tokio::test]
async fn two_daemons_pair_and_their_chats_talk() {
    let (base, mail) = relay().await;
    let (dv, dc) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mut v, _vchats, vposted) = daemon(&base, dv.path(), "Docs FA").await;
    let (mut c, cchats, cposted) = daemon(&base, dc.path(), "Telas do FA").await;
    login(&mut v, &mail, "v@m.com").await;
    login(&mut c, &mail, "c@m.com").await;

    let file = dv.path().join("tela-listagem.png");
    std::fs::write(&file, [9u8, 9, 9]).unwrap();
    send(&mut v, LocalReq::Pair { to: "c@m.com".into(), summary: "Vamos colaborar".into(), message: "oi".into(), files: vec![file.display().to_string()], my_chat: "Docs FA".into(), new: false, my_chat_id: String::new() }).await;

    let pkg = wait(&mut c, |e| match e { LocalEvent::Incoming { pkg, summary, files: 1, .. } if summary == "Vamos colaborar" => Some(pkg.clone()), _ => None }).await;
    send(&mut c, LocalReq::OnScreen { pkg: pkg.clone() }).await;
    send(&mut c, LocalReq::Accept { pkg, chat: "Telas do FA".into() }).await;

    let conn = wait(&mut v, |e| match e { LocalEvent::Pairing { state: PairState::Paired { conn }, .. } => Some(conn.id.clone()), _ => None }).await;
    let first = posted_until(&cposted, 1).await;
    assert_eq!((first[0].0.as_str(), first[0].1.as_str()), ("v: Docs FA", "Telas do FA"));
    assert!(first[0].2.contains("tela-listagem.png") && first[0].2.contains(&conn));
    let told = posted_until(&vposted, 1).await;
    assert_eq!((told[0].0.as_str(), told[0].1.as_str()), ("Handoff", "Docs FA"));
    assert!(told[0].2.contains("Pareado com c@m.com"));

    send(&mut v, LocalReq::Say { conn: conn.clone(), text: "Botão fixo?".into() }).await;
    let got = posted_until(&cposted, 2).await;
    assert_eq!((got[1].0.as_str(), got[1].1.as_str()), ("v: Docs FA", "Telas do FA"));
    assert!(got[1].2.starts_with("Botão fixo?") && got[1].2.contains(&format!("say {conn} ")));

    send(&mut v, LocalReq::Say { conn: conn.clone(), text: "um".into() }).await;
    send(&mut v, LocalReq::Say { conn: conn.clone(), text: "dois".into() }).await;
    let got = posted_until(&cposted, 4).await;
    assert!(got[2].2.starts_with("um\n") && got[3].2.starts_with("dois\n"), "same-chat deliveries keep their order: {got:?}");

    cchats.0.lock().unwrap().clear();
    send(&mut v, LocalReq::Say { conn, text: "ainda aí?".into() }).await;
    let back = posted_until(&vposted, 2).await;
    assert_eq!((back[1].0.as_str(), back[1].1.as_str()), ("c: Telas do FA", "Docs FA"));
    assert!(back[1].2.contains("indisponível"));
}
