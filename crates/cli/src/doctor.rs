use std::path::PathBuf;
use std::time::Duration;

use local::{LocalEvent, LocalReq};

use crate::{next, open, send};

#[derive(Clone, Debug, PartialEq)]
pub enum ClaudeCheck { Missing, NotLoggedIn(String), Ok }

#[derive(Clone, Debug, PartialEq)]
pub struct Facts { pub daemon: bool, pub relay: Option<(String, bool)>, pub relay_info: Option<proto::msg::RelayInfo>, pub email: Option<String>, pub claude: (PathBuf, ClaudeCheck), pub chats: usize }

/// One `OK`/`PESSOA`/`ERRO <item>: <texto>` line per item, in the order daemon, relay, conta, claude, chats,
/// and whether every line is `OK`. With the daemon down there is only the daemon line. A relay that described
/// itself adds its version, where login codes arrive and whether only a list may log in.
pub fn lines(f: &Facts) -> (Vec<String>, bool) {
    if !f.daemon { return (vec!["ERRO daemon: o handoffd não responde em 127.0.0.1:8788".into()], false) }
    let mut l = vec!["OK daemon: o handoffd responde".to_string()];
    l.push(match &f.relay {
        Some((url, true)) => match &f.relay_info {
            Some(i) => format!("OK relay: {url} (handoff-relay {}, código {}{})", i.version,
                if i.login == proto::msg::LoginBy::Email { "por e-mail" } else { "com quem hospeda" },
                if i.restricted { ", só e-mails liberados" } else { "" }),
            None => format!("OK relay: {url}"),
        },
        Some((url, false)) => format!("ERRO relay: {url} não responde"),
        None => "PESSOA relay: nenhum relay configurado; peça o convite de instalação a quem hospeda o relay".into(),
    });
    l.push(match &f.email {
        Some(e) => format!("OK conta: {e}"),
        None => format!("PESSOA conta: clique na bolinha e entre com seu e-mail; {}", match f.relay_info.as_ref().map(|i| i.login) {
            Some(proto::msg::LoginBy::Email) => "o código chega no seu e-mail",
            _ => "o código aparece para quem hospeda o relay",
        }),
    });
    let (bin, check) = &f.claude;
    l.push(match check {
        ClaudeCheck::Ok => format!("OK claude: {}", bin.display()),
        ClaudeCheck::Missing => format!("ERRO claude: {} não encontrado; instale o Claude Code com irm https://claude.ai/install.ps1 | iex", bin.display()),
        ClaudeCheck::NotLoggedIn(why) => format!("PESSOA claude: abra um terminal, rode claude, faça /login e aceite a confiança da pasta ({why})"),
    });
    l.push(match f.chats {
        0 => "PESSOA chats: nenhum chat do Claude visível; abra um chat e dê um nome a ele com /rename".into(),
        n => format!("OK chats: {n} visíveis"),
    });
    let ok = l.iter().all(|x| x.starts_with("OK "));
    (l, ok)
}

/// Checks this PC and prints `lines`; true when everything is OK. Waits at most 3 s for the daemon,
/// 5 s for the relay, 60 s for `claude` and 30 s for the chat list.
pub async fn run() -> bool {
    let (l, ok) = lines(&gather().await);
    for x in &l { println!("{x}") }
    ok
}

/// The facts behind `lines`: daemon and account through the local API, the relay from `HANDOFF_RELAY` or the
/// Handoff folder's `config.json`, `claude` from `local::claude::current()` asked a one-word question.
async fn gather() -> Facts {
    let claude = (local::claude::current(), ClaudeCheck::Missing);
    let Ok(Ok(mut ws)) = tokio::time::timeout(Duration::from_secs(3), open()).await else {
        return Facts { daemon: false, relay: None, relay_info: None, email: None, claude, chats: 0 };
    };
    let email = async {
        send(&mut ws, &LocalReq::Conns).await.ok()?;
        loop { if let LocalEvent::State { email, .. } = next(&mut ws).await.ok()? { return email } }
    };
    let email = tokio::time::timeout(Duration::from_secs(5), email).await.ok().flatten();
    let chats = async {
        send(&mut ws, &LocalReq::ListChats).await.ok()?;
        loop { if let LocalEvent::Chats { chats } = next(&mut ws).await.ok()? { return Some(chats.len()) } }
    };
    let chats = tokio::time::timeout(Duration::from_secs(30), chats).await.ok().flatten().unwrap_or(0);
    let url = relay_url();
    let relay_info = match &url { Some(u) => client::info(u).await.ok(), None => None };
    let relay = match url { Some(u) => { let up = relay_info.is_some() || reachable(&u).await; Some((u, up)) } None => None };
    let check = probe(&claude.0).await;
    Facts { daemon: true, relay, relay_info, email, claude: (claude.0, check), chats }
}

/// The relay the daemon uses: the `relay` field of `config.json` in the Handoff folder, else `HANDOFF_RELAY`.
/// The daemon writes `HANDOFF_RELAY` into `config.json` when it starts, so a stale variable in this shell never wins.
fn relay_url() -> Option<String> {
    let cfg = std::fs::read_to_string(crate::handoff_dir().join("config.json")).ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()?["relay"].as_str().map(str::to_string));
    cfg.or_else(|| std::env::var("HANDOFF_RELAY").ok())
}

/// Whether the relay at `url` answers within 5 s: `GET /install` returns 200 for `http`, a TCP connection opens for `https`.
async fn reachable(url: &str) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (tls, rest) = match url.split_once("://") { Some((scheme, r)) => (scheme == "https", r), None => (false, url) };
    let host = rest.split('/').next().unwrap_or_default().to_string();
    let addr = if host.contains(':') { host.clone() } else { format!("{host}:{}", if tls { 443 } else { 80 }) };
    let check = async {
        let mut s = tokio::net::TcpStream::connect(&addr).await.ok()?;
        if tls { return Some(true) }
        s.write_all(format!("GET /install HTTP/1.0\r\nHost: {host}\r\n\r\n").as_bytes()).await.ok()?;
        let mut buf = [0u8; 12];
        s.read_exact(&mut buf).await.ok()?;
        Some(buf.starts_with(b"HTTP/1.") && buf.ends_with(b" 200"))
    };
    tokio::time::timeout(Duration::from_secs(5), check).await.ok().flatten().unwrap_or(false)
}

/// Asks `bin -p --model haiku` to answer "ok", from the user's home, within 60 s: `Missing` when it cannot be started
/// because it does not exist, `NotLoggedIn` with `local::claude::failure` when it exits with an error or stays silent.
async fn probe(bin: &PathBuf) -> ClaudeCheck {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(["-p", "--model", "haiku"]).current_dir(crate::home()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ClaudeCheck::Missing,
        Err(e) => return ClaudeCheck::NotLoggedIn(format!("não abriu: {e}")),
    };
    if let Some(mut stdin) = child.stdin.take() { let _ = stdin.write_all("responda só ok".as_bytes()).await; }
    match tokio::time::timeout(Duration::from_secs(60), child.wait_with_output()).await {
        Ok(Ok(o)) if o.status.success() => ClaudeCheck::Ok,
        Ok(Ok(o)) => ClaudeCheck::NotLoggedIn(local::claude::failure(o.status.code(), &String::from_utf8_lossy(&o.stdout), &String::from_utf8_lossy(&o.stderr))),
        Ok(Err(e)) => ClaudeCheck::NotLoggedIn(format!("falhou: {e}")),
        Err(_) => ClaudeCheck::NotLoggedIn("não respondeu em 60 s".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> Facts {
        Facts { daemon: true, relay: Some(("http://192.168.15.14:8787".into(), true)), relay_info: None, email: Some("predator@ifsolucoes.com".into()), claude: ("C:/u/.local/bin/claude.exe".into(), ClaudeCheck::Ok), chats: 2 }
    }

    #[test] fn all_good_is_ok() { let (l, ok) = lines(&good()); assert!(ok); assert!(l.iter().all(|x| x.starts_with("OK "))); assert!(l.iter().any(|x| x == "OK conta: predator@ifsolucoes.com")); }
    #[test] fn daemon_down_is_one_error() { let (l, ok) = lines(&Facts { daemon: false, ..good() }); assert!(!ok); assert_eq!(l, vec!["ERRO daemon: o handoffd não responde em 127.0.0.1:8788".to_string()]); }
    #[test] fn relay_down_names_the_address() { let (l, _) = lines(&Facts { relay: Some(("http://192.168.15.14:8787".into(), false)), ..good() }); assert!(l.contains(&"ERRO relay: http://192.168.15.14:8787 não responde".to_string())); }
    #[test] fn no_account_asks_a_person() { let (l, ok) = lines(&Facts { email: None, ..good() }); assert!(!ok); assert!(l.iter().any(|x| x.starts_with("PESSOA conta:"))); }
    #[test] fn claude_without_login_asks_a_person() { let (l, _) = lines(&Facts { claude: ("C:/u/.local/bin/claude.exe".into(), ClaudeCheck::NotLoggedIn("Please run /login".into())), ..good() }); assert!(l.iter().any(|x| x.starts_with("PESSOA claude:") && x.contains("/login"))); }
    #[test] fn missing_claude_and_no_chats_are_errors() { let (l, _) = lines(&Facts { claude: ("claude".into(), ClaudeCheck::Missing), chats: 0, ..good() }); assert!(l.iter().any(|x| x.starts_with("ERRO claude:"))); assert!(l.iter().any(|x| x.starts_with("PESSOA chats:"))); }
    #[test] fn a_relay_that_describes_itself_says_where_codes_go() {
        let info = proto::msg::RelayInfo { service: "handoff-relay".into(), version: "0.1.0".into(), login: proto::msg::LoginBy::Email, restricted: true, programs: 5, own_build: false };
        let (l, _) = lines(&Facts { relay_info: Some(info), email: None, ..good() });
        assert!(l.contains(&"OK relay: http://192.168.15.14:8787 (handoff-relay 0.1.0, código por e-mail, só e-mails liberados)".to_string()), "{l:?}");
        assert!(l.iter().any(|x| x.starts_with("PESSOA conta:") && x.ends_with("o código chega no seu e-mail")), "{l:?}");
    }
}
