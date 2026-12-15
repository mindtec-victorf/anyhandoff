//! Two real clients against a real relay on a free port, with short timings.
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use proto::msg::{ClientMsg, FailReason, Kind, PairState, ServerMsg, Stage, Status};
use proto::seal::{KeyPair, open, seal};
use proto::timing::Timings;
use relay::auth::{Auth, Mailer};
use relay::hub::Hub;
use relay::net::{AppState, serve};
use relay::store::MemStore;

#[derive(Default)]
struct Capture(Mutex<std::collections::HashMap<String, String>>);
impl Mailer for Capture {
    fn send_code(&self, email: &str, code: &str) -> anyhow::Result<()> { self.0.lock().unwrap().insert(email.into(), code.into()); Ok(()) }
}

// offline_ms leaves room for a busy machine running the whole suite in parallel
const T: Timings = Timings { ceil_ms: 300, decide_ms: 600, grace_ms: 100, heartbeat_ms: 50, offline_ms: 1_500 };

async fn relay() -> (String, Arc<Capture>) { relay_with(T).await }

/// Big packages take longer than T's 200 ms offline window to move in a debug build; they get the real one.
const T_BIG: Timings = Timings { offline_ms: 6_000, ..T };

async fn relay_with(t: Timings) -> (String, Arc<Capture>) {
    let store = Arc::new(MemStore::default());
    let mail = Arc::new(Capture::default());
    let clock = Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64);
    let state = AppState::new(Hub::new(t, store.clone()), Auth::new(store, mail.clone()), clock);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve(listener, state));
    (base, mail)
}

async fn login(base: &str, mail: &Capture, email: &str, keys: &KeyPair) -> client::Session {
    client::request_code(base, email).await.unwrap();
    let code = mail.0.lock().unwrap()[email].clone();
    let token = client::verify(base, email, &code).await.unwrap();
    client::connect_with(base, &token, keys, Status::Available, T.heartbeat_ms).await.unwrap()
}

/// Next message that `pick` accepts, skipping the rest; fails after 10 s (a 17 MiB package in a
/// debug build on a busy machine takes more than 2).
async fn wait<R>(s: &mut client::Session, mut pick: impl FnMut(&ServerMsg) -> Option<R>) -> R {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop { let m = s.rx.recv().await.expect("session closed"); if let Some(r) = pick(&m) { return r; } }
    }).await.expect("timed out")
}

async fn pubkey_of(s: &mut client::Session, email: &str) -> String {
    s.tx.send(ClientMsg::PubkeyOf { email: email.into() }).await.unwrap();
    wait(s, |m| match m { ServerMsg::Pubkey { pubkey: Some(k), .. } => Some(k.clone()), _ => None }).await
}

#[tokio::test]
async fn alice_pairs_with_bob_and_they_chat() {
    let (base, mail) = relay().await;
    let (vk, ck) = (KeyPair::generate(), KeyPair::generate());
    let mut v = login(&base, &mail, "v@m.com", &vk).await;
    let mut c = login(&base, &mail, "c@m.com", &ck).await;

    let cpub = pubkey_of(&mut v, "c@m.com").await;
    v.tx.send(ClientMsg::Send { pkg: "p1".into(), to: "c@m.com".into(), kind: Kind::Pairing, from_chat: "Docs FA".into(),
        summary: seal(&vk, &cpub, "pkg:p1:summary", 1, b"Vamos colaborar").unwrap(), body: seal(&vk, &cpub, "pkg:p1:body", 1, b"{}").unwrap() }).await.unwrap();

    let summary = wait(&mut c, |m| match m { ServerMsg::Incoming { summary, .. } => Some(summary.clone()), _ => None }).await;
    assert_eq!(open(&ck, &summary, "pkg:p1:summary").unwrap().data, b"Vamos colaborar");
    for stage in [Stage::Delivered, Stage::OnScreen] { c.tx.send(ClientMsg::Receipt { pkg: "p1".into(), stage }).await.unwrap(); }
    c.tx.send(ClientMsg::Accept { pkg: "p1".into(), chat: "Telas do FA".into() }).await.unwrap();

    let paired = |m: &ServerMsg| match m { ServerMsg::Pairing { state: PairState::Paired { conn }, .. } => Some(conn.clone()), _ => None };
    let conn = wait(&mut v, paired).await;
    assert_eq!(wait(&mut c, paired).await, conn);
    assert_eq!((conn.a_chat.as_str(), conn.b_chat.as_str()), ("Docs FA", "Telas do FA"));

    let vpub = pubkey_of(&mut c, "v@m.com").await;
    v.tx.send(ClientMsg::Peer { conn: conn.id.clone(), text: seal(&vk, &cpub, &format!("peer:{}", conn.id), 2, "Botão fixo?".as_bytes()).unwrap(), files: None }).await.unwrap();
    let text = wait(&mut c, |m| match m { ServerMsg::Peer { text, .. } => Some(text.clone()), _ => None }).await;
    let opened = open(&ck, &text, &format!("peer:{}", conn.id)).unwrap();
    assert_eq!((opened.data.as_slice(), opened.from), ("Botão fixo?".as_bytes(), vk.public_b64()));
    assert!(!vpub.is_empty());

    c.tx.send(ClientMsg::End { conn: conn.id.clone() }).await.unwrap();
    let ended = |m: &ServerMsg| matches!(m, ServerMsg::Ended { .. }).then_some(());
    wait(&mut v, ended).await;
    wait(&mut c, ended).await;
}

#[tokio::test]
async fn ignoring_the_box_ends_in_no_answer() {
    let (base, mail) = relay().await;
    let (vk, ck) = (KeyPair::generate(), KeyPair::generate());
    let mut v = login(&base, &mail, "v@m.com", &vk).await;
    let mut c = login(&base, &mail, "c@m.com", &ck).await;
    let cpub = pubkey_of(&mut v, "c@m.com").await;
    v.tx.send(ClientMsg::Send { pkg: "p1".into(), to: "c@m.com".into(), kind: Kind::Pairing, from_chat: "x".into(),
        summary: seal(&vk, &cpub, "pkg:p1:summary", 1, b"s").unwrap(), body: seal(&vk, &cpub, "pkg:p1:body", 1, b"b").unwrap() }).await.unwrap();
    wait(&mut c, |m| matches!(m, ServerMsg::Incoming { .. }).then_some(())).await;
    c.tx.send(ClientMsg::Receipt { pkg: "p1".into(), stage: Stage::OnScreen }).await.unwrap();
    let no_answer = |m: &ServerMsg| matches!(m, ServerMsg::Pairing { state: PairState::Failed { reason: FailReason::NoAnswer, .. }, .. }).then_some(());
    wait(&mut v, no_answer).await;
    wait(&mut c, no_answer).await;
}

async fn send_loose(base: &str, mail: &Capture, size: usize) -> (client::Session, client::Session) {
    let (vk, ck) = (KeyPair::generate(), KeyPair::generate());
    let mut v = login(base, mail, "v@m.com", &vk).await;
    let c = login(base, mail, "c@m.com", &ck).await;
    let cpub = pubkey_of(&mut v, "c@m.com").await;
    v.tx.send(ClientMsg::Send { pkg: "big".into(), to: "c@m.com".into(), kind: Kind::Loose, from_chat: "x".into(),
        summary: seal(&vk, &cpub, "pkg:big:summary", 1, b"s").unwrap(), body: proto::seal::Sealed("b".repeat(size)) }).await.unwrap();
    (v, c)
}

#[tokio::test]
async fn a_17_mib_package_is_delivered() {
    let (base, mail) = relay_with(T_BIG).await;
    let (_v, mut c) = send_loose(&base, &mail, 17 * 1024 * 1024).await;
    wait(&mut c, |m| matches!(m, ServerMsg::Incoming { .. }).then_some(())).await;
}

#[tokio::test]
async fn a_package_over_the_limit_gets_too_large_and_the_session_survives() {
    let (base, mail) = relay_with(T_BIG).await;
    let (mut v, _c) = send_loose(&base, &mail, proto::timing::MAX_SEALED_BYTES + 1024 * 1024).await;
    wait(&mut v, |m| matches!(m, ServerMsg::Error { code } if code == "too_large").then_some(())).await;
    v.tx.send(ClientMsg::PubkeyOf { email: "c@m.com".into() }).await.unwrap();
    wait(&mut v, |m| matches!(m, ServerMsg::Pubkey { .. }).then_some(())).await;
}

#[tokio::test]
async fn token_in_the_query_string_is_refused() {
    let (base, mail) = relay().await;
    client::request_code(&base, "v@m.com").await.unwrap();
    let code = mail.0.lock().unwrap()["v@m.com"].clone();
    let token = client::verify(&base, "v@m.com", &code).await.unwrap();
    let url = format!("{}/ws?token={token}", client::http_to_ws(&base));
    assert!(tokio_tungstenite::connect_async(url).await.is_err());
}

/// A plain HTTP/1.1 GET: (status, body bytes).
async fn http_get(base: &str, path: &str) -> (u16, Vec<u8>) {
    let (status, _, body) = http_raw(base, path).await;
    (status, body)
}

/// A plain HTTP/1.1 GET: (status, the response headers as text).
async fn http_head(base: &str, path: &str) -> (u16, String) {
    let (status, head, _) = http_raw(base, path).await;
    (status, head)
}

/// A plain HTTP/1.1 GET: (status, the response headers as text, body bytes).
async fn http_raw(base: &str, path: &str) -> (u16, String, Vec<u8>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let host = base.trim_start_matches("http://");
    let mut s = tokio::net::TcpStream::connect(host).await.unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    let mut buf = vec![];
    s.read_to_end(&mut buf).await.unwrap();
    let head_end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let status = String::from_utf8_lossy(&buf[9..12]).parse().unwrap();
    (status, String::from_utf8_lossy(&buf[..head_end]).into_owned(), buf[head_end..].to_vec())
}

#[tokio::test]
async fn install_and_download_are_served() {
    let dist = tempfile::tempdir().unwrap();
    for p in relay::install::PROGRAMS { std::fs::write(dist.path().join(p), b"MZ0").unwrap() }
    std::fs::write(dist.path().join("handoff.exe"), b"MZ1").unwrap();
    std::fs::write(dist.path().join("relay.redb"), b"secret").unwrap();
    let store = Arc::new(MemStore::default());
    let clock = Arc::new(|| 0u64);
    let state = AppState::new(Hub::new(T, store.clone()), Auth::new(store, Arc::new(Capture::default())), clock).with_dist(dist.path().to_path_buf());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve(listener, state));
    let (status, body) = http_get(&base, "/install").await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&body).contains(&base), "the script names this relay");
    assert_eq!(http_get(&base, "/download/handoff.exe").await, (200, b"MZ1".to_vec()));
    assert_eq!(http_get(&base, "/download/relay.redb").await.0, 404);
    assert_eq!(http_get(&base, "/download/..%2Frelay.redb").await.0, 404);
}

#[tokio::test]
async fn without_a_full_build_downloads_go_to_the_official_release() {
    let dist = tempfile::tempdir().unwrap();
    std::fs::write(dist.path().join("handoff.exe"), b"MZ1").unwrap();
    let store = Arc::new(MemStore::default());
    let state = AppState::new(Hub::new(T, store.clone()), Auth::new(store, Arc::new(Capture::default())), Arc::new(|| 0u64))
        .with_dist(dist.path().to_path_buf()).with_releases("https://example.com/rel/".into());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve(listener, state));
    let (status, head) = http_head(&base, "/download/handoff.exe").await;
    assert_eq!(status, 307);
    assert!(head.to_ascii_lowercase().contains("location: https://example.com/rel/handoff.exe"), "{head}");
    assert_eq!(http_get(&base, "/download/relay.redb").await.0, 404);
}

/// A plain HTTP/1.1 request with `extra` header lines and a JSON `body`: (status, response headers, body text).
async fn http_send(base: &str, method: &str, path: &str, extra: &str, body: &str) -> (u16, String, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let host = base.trim_start_matches("http://");
    let mut s = tokio::net::TcpStream::connect(host).await.unwrap();
    let req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}\r\n{body}", body.len());
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = vec![];
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).to_string();
    let (head, rest) = text.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), head.to_string(), rest.to_string())
}

#[tokio::test]
async fn the_cloud_acts_as_admin_with_its_token() {
    let store = Arc::new(MemStore::default());
    let auth = Auth::new(store.clone(), Arc::new(Capture::default())).with_allow(&["@base.com".into()]);
    let state = AppState::new(Hub::new(T, store), auth, Arc::new(|| 1_000u64)).with_events("http://127.0.0.1:9/api/eventos".into(), Some("segredo".into()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve(listener, state));
    let cloud = format!("Origin: {base}
Authorization: Bearer segredo
");

    assert_eq!(http_send(&base, "GET", "/admin/api/lista", "Authorization: Bearer errado
", "").await.0, 401);
    let (status, _, list) = http_send(&base, "GET", "/admin/api/lista", &cloud, "").await;
    assert_eq!((status, serde_json::from_str::<serde_json::Value>(&list).unwrap()["eu"].clone()), (200, serde_json::json!("cloud")));
    assert_eq!(http_send(&base, "POST", "/admin/api/lista", &cloud, r#"{"entrada":"amigo@x.com"}"#).await.0, 200);
    assert_eq!(http_send(&base, "POST", "/admin/api/encerrar", &cloud, r#"{"email":"a@base.com","par":"b@base.com"}"#).await.0, 404);
    assert_eq!(http_send(&base, "POST", "/admin/api/encerrar", "Authorization: Bearer segredo
", r#"{"email":"a@base.com","par":"b@base.com"}"#).await.0, 403);
}

#[tokio::test]
async fn an_admin_signs_in_by_code_and_lets_a_friend_in() {
    let store = Arc::new(MemStore::default());
    let mail = Arc::new(Capture::default());
    let auth = Auth::new(store.clone(), mail.clone()).with_allow(&["@base.com".into()]).with_admins(&["admin@if.com".into()]);
    let state = AppState::new(Hub::new(T, store.clone()), auth, Arc::new(|| 1_000u64));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve(listener, state));
    let origin = format!("Origin: {base}\r\n");

    let (status, home) = http_get(&base, "/").await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&home).contains(&format!("irm {base}/install | iex")));
    assert_eq!(http_get(&base, "/admin").await.0, 200);

    assert_eq!(http_send(&base, "POST", "/admin/api/codigo", "Origin: http://evil.com\r\n", r#"{"email":"admin@if.com"}"#).await.0, 403);
    assert_eq!(http_send(&base, "POST", "/admin/api/codigo", &origin, r#"{"email":"x@base.com"}"#).await.0, 204);
    assert!(mail.0.lock().unwrap().is_empty(), "no code for a non-admin");
    assert_eq!(http_send(&base, "GET", "/admin/api/lista", "", "").await.0, 401);

    assert_eq!(http_send(&base, "POST", "/admin/api/codigo", &origin, r#"{"email":"Admin@IF.com"}"#).await.0, 204);
    let code = mail.0.lock().unwrap()["admin@if.com"].clone();
    let (status, head, _) = http_send(&base, "POST", "/admin/api/entrar", &origin, &format!(r#"{{"email":"admin@if.com","code":"{code}"}}"#)).await;
    assert_eq!(status, 200);
    let set = head.lines().find(|l| l.to_ascii_lowercase().starts_with("set-cookie:")).unwrap().to_string();
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict") && set.contains("Path=/admin"), "{set}");
    let cookie = format!("Cookie: {}\r\n", set.split_once(':').unwrap().1.trim().split(';').next().unwrap());

    assert_eq!(http_send(&base, "POST", "/admin/api/lista", &cookie, r#"{"entrada":"amigo@x.com"}"#).await.0, 403, "needs the page's origin");
    let (status, _, list) = http_send(&base, "POST", "/admin/api/lista", &format!("{cookie}{origin}"), r#"{"entrada":"Amigo@X.com"}"#).await;
    assert_eq!(status, 200);
    let list: serde_json::Value = serde_json::from_str(&list).unwrap();
    assert_eq!(list["extras"], serde_json::json!(["amigo@x.com"]));
    assert_eq!(list["fixas"], serde_json::json!(["@base.com"]));
    assert_eq!(http_send(&base, "POST", "/auth/code", "", r#"{"email":"amigo@x.com"}"#).await.0, 204, "the friend gets a login code");

    let (_, _, list) = http_send(&base, "DELETE", "/admin/api/lista", &format!("{cookie}{origin}"), r#"{"entrada":"amigo@x.com"}"#).await;
    assert_eq!(serde_json::from_str::<serde_json::Value>(&list).unwrap()["extras"], serde_json::json!([]));
    assert_eq!(http_send(&base, "POST", "/auth/code", "", r#"{"email":"amigo@x.com"}"#).await.0, 403);

    assert_eq!(http_send(&base, "POST", "/admin/api/sair", &format!("{cookie}{origin}"), "").await.0, 204);
    assert_eq!(http_send(&base, "GET", "/admin/api/lista", &cookie, "").await.0, 401);
}
