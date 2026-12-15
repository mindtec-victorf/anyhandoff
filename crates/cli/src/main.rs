//! `handoff`: the terminal face of handoffd until the tray app exists.
//!   handoff login <email>     sign in (asks for the emailed code)
//!   handoff watch             show what arrives and accept it into a chat
//!   handoff status            who is signed in, connections, mailbox
//!   handoff dnd on|off        do not disturb
//! What a chat runs from its terminal (the delivered messages say so; no MCP needed):
//!   handoff say <conn> <texto>                                     talk on a connection
//!   handoff pair <email> <resumo> <mensagem> --chat <meu chat> [--file <caminho>]... [--nova]
//!   handoff take [--from <email>]                                  "pega o pacote"
//!   handoff end <conn>                                             end a connection
//!   handoff ping <conn>                                            is the other side online, and its chat open?
//!   handoff mailbox [open <pkg> --chat <chat> | discard <pkg>]     list, deliver or drop mailbox items
//!   handoff rechat <conn> --chat <chat>                            move this side of a connection to another chat
//!   handoff prompt                                                 instructions to paste in any AI
mod doctor;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use local::{LocalChat, LocalEvent, LocalReq, answers};
use proto::msg::{FailReason, Kind, PairState};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// "2" → the second chat; anything else (empty, 0, out of range, text) declines.
pub fn pick(input: &str, chats: &[LocalChat]) -> Option<String> {
    let n: usize = input.trim().parse().ok()?;
    chats.get(n.checked_sub(1)?).map(|c| c.name.clone())
}

pub fn pairing_line(s: &PairState) -> String {
    match s {
        PairState::Calling => "chamando…".into(),
        PairState::Delivered => "entregue, esperando aparecer na tela".into(),
        PairState::OnScreen { remaining_ms } => format!("está vendo: {} s para aceitar", remaining_ms / 1000),
        PairState::Paired { conn } => format!("pareado ({} ↔ {}), conexão {}", conn.a_chat, conn.b_chat, conn.id),
        PairState::Failed { reason, in_mailbox } => {
            let r = match reason {
                FailReason::Offline => "está offline", FailReason::Busy => "está ocupado", FailReason::Dnd => "está em não perturbe",
                FailReason::NotShown => "o pedido não chegou à tela", FailReason::NoAnswer => "não respondeu", FailReason::Limit => "limite de 5 conexões",
                FailReason::Cancelled => "o admin cancelou o pedido",
            };
            if *in_mailbox { format!("{r} (ficou na caixa postal)") } else { r.into() }
        }
    }
}

const USAGE: &str = "uso: handoff login <email> | watch | status | prompt | doctor | update | dnd on|off | pause on|off\n      handoff say <conn> <texto>\n      handoff pair <email> <resumo> <mensagem> --chat <meu chat> [--file <caminho>]... [--nova]\n      handoff take [--from <email>]\n      handoff end <conn>\n      handoff ping <conn>";

/// The chat-side commands, as the daemon request they become.
pub fn request(a: &[&str]) -> Result<LocalReq, String> {
    let flag = |name: &str| a.iter().position(|x| *x == name).and_then(|i| a.get(i + 1)).map(|v| v.to_string());
    match a {
        ["say", conn, text @ ..] if !text.is_empty() => Ok(LocalReq::Say { conn: conn.to_string(), text: text.join(" ") }),
        // exactly three texts, then only `--chat X` / `--file Y` pairs: anything else is a misquoted command
        ["pair", rest @ ..] => {
            let n = rest.iter().take_while(|x| !x.starts_with("--")).count();
            let [to, summary, message] = rest[..n] else { return Err(format!("o pair leva 3 textos entre aspas (e-mail, resumo, mensagem)\n{USAGE}")) };
            let (mut my_chat, mut files, mut new) = (None, vec![], false);
            let mut flags = rest[n..].iter();
            while let Some(f) = flags.next() {
                match *f {
                    "--chat" => my_chat = Some(flags.next().ok_or(format!("--chat sem valor\n{USAGE}"))?.to_string()),
                    "--file" => files.push(flags.next().ok_or(format!("--file sem caminho\n{USAGE}"))?.to_string()),
                    // a new connection even when this chat already talks to that person
                    "--nova" => new = true,
                    other => return Err(format!("argumento inesperado: {other}\n{USAGE}")),
                }
            }
            Ok(LocalReq::Pair { to: to.into(), summary: summary.into(), message: message.into(), my_chat: my_chat.ok_or("falta --chat '<nome deste chat>'")?, files, new, my_chat_id: String::new() })
        }
        ["take", ..] => Ok(LocalReq::Take { from: flag("--from"), my_chat: String::new() }),
        ["end", conn] => Ok(LocalReq::End { conn: conn.to_string() }),
        ["ping", conn] => Ok(LocalReq::Ping { conn: conn.to_string() }),
        ["mailbox"] => Ok(LocalReq::FetchMailbox),
        ["mailbox", "open", pkg, "--chat", chat] => Ok(LocalReq::MailTo { pkg: pkg.to_string(), chat: chat.to_string() }),
        ["mailbox", "discard", pkg] => Ok(LocalReq::DiscardMail { pkg: pkg.to_string() }),
        ["rechat", conn, "--chat", chat] => Ok(LocalReq::Rechat { conn: conn.to_string(), chat: chat.to_string() }),
        _ => Err(USAGE.into()),
    }
}


/// What a `say` or `ping` tells the chat, from the relay's `PeerState` or a daemon error: `Ok` with the text to print,
/// `Err` when the text did not go, the other side is offline or the relay cannot be reached (`offline`).
pub fn outcome(req: &LocalReq, ev: &LocalEvent) -> Result<String, String> {
    let ping = matches!(req, LocalReq::Ping { .. });
    match ev {
        LocalEvent::PeerState { conn, online: true } if ping => Ok(format!("A outra ponta da conexão {conn} está no ar.")),
        LocalEvent::PeerState { conn, online: false } if ping => Err(format!("A outra ponta da conexão {conn} está fora do ar (PC desligado ou sem rede).")),
        LocalEvent::PeerState { online: true, .. } => Ok("Enviado.".into()),
        LocalEvent::PeerState { conn, online: false } => Err(format!("A outra ponta da conexão {conn} está fora do ar: a mensagem não foi entregue. Tente de novo mais tarde; handoff ping {conn} diz quando ela voltar.")),
        LocalEvent::Error { code } if code == "offline" => Err("O relay está fora do ar ou este PC está sem rede: nada foi enviado.".into()),
        LocalEvent::Error { code } => Err(format!("erro: {code}")),
        other => Err(format!("resposta inesperada: {other:?}")),
    }
}

/// The next event that answers `req`, within `secs` seconds.
async fn answer(ws: &mut Ws, req: &LocalReq, secs: u64) -> anyhow::Result<LocalEvent> {
    tokio::time::timeout(Duration::from_secs(secs), async {
        loop {
            let e = next(ws).await?;
            if answers(req, &e) { return anyhow::Ok(e) }
        }
    }).await.map_err(|_| anyhow::anyhow!("o handoffd não respondeu em {secs} s"))?
}

/// What a ping prints once the other side is online: whether its chat answered the probe as open, closed, or not at all.
pub fn chat_line(conn: &str, ev: Option<&LocalEvent>) -> Result<String, String> {
    match ev {
        Some(LocalEvent::PeerChat { open: true, .. }) => Ok(format!("A outra ponta da conexão {conn} está no ar e o chat dela está aberto: as mensagens chegam.")),
        Some(LocalEvent::PeerChat { open: false, .. }) => Err(format!("A outra ponta da conexão {conn} está no ar, mas o chat dela está fechado ou pausado: as mensagens vão para a caixa postal dela e são entregues quando o chat voltar.")),
        _ => Err(format!("A outra ponta da conexão {conn} está no ar, mas não confirmou o chat em 15 s (Handoff antigo do outro lado ou entrega lenta).")),
    }
}

/// Sends a chat-side request and prints the daemon's answer.
async fn run(mut req: LocalReq) -> anyhow::Result<()> {
    if let LocalReq::Pair { my_chat_id, .. } = &mut req { *my_chat_id = std::env::var("CLAUDE_CODE_SESSION_ID").unwrap_or_default(); }
    let pair = matches!(req, LocalReq::Pair { .. });
    let mut ws = open().await?;
    send(&mut ws, &req).await?;
    let ev = answer(&mut ws, &req, if matches!(req, LocalReq::MailTo { .. }) { 90 } else { 10 }).await?;
    if let (LocalReq::Ping { conn }, LocalEvent::PeerState { online: true, .. }) = (&req, &ev) {
        let chat = loop {
            match answer(&mut ws, &req, 15).await { Ok(e @ LocalEvent::PeerChat { .. }) => break Some(e), Ok(_) => continue, Err(_) => break None }
        };
        return match chat_line(conn, chat.as_ref()) { Ok(t) => { println!("{t}"); Ok(()) } Err(t) => anyhow::bail!(t) };
    }
    match ev {
        LocalEvent::Mailbox { items } if items.is_empty() => println!("A caixa postal está vazia."),
        LocalEvent::Mailbox { items } => for m in items { println!("{} · de {} ({}) · {}", m.pkg, m.from, m.from_chat, m.summary) },
        LocalEvent::Delivered { chat, .. } => println!("Entregue em {chat}."),
        LocalEvent::DeliveryFailed { reason, .. } => anyhow::bail!("a entrega falhou: {reason}"),
        e @ LocalEvent::State { .. } if matches!(req, LocalReq::Rechat { .. }) => { println!("Conexão movida."); print_state(&e) }
        LocalEvent::Ok if pair => println!("Pedido enviado. O resultado chega neste chat como mensagem do Handoff."),
        LocalEvent::Reused { conn } => println!("Você já está conectado com essa pessoa: a mensagem foi pela conexão {conn}. Para abrir outra, acrescente --nova."),
        LocalEvent::Ok if matches!(req, LocalReq::DiscardMail { .. }) => println!("Descartado."),
        LocalEvent::Ok => println!("Enviado."),
        e @ LocalEvent::State { .. } => { println!("Encerrada."); print_state(&e) }
        e @ (LocalEvent::PeerState { .. } | LocalEvent::Error { .. }) => match outcome(&req, &e) { Ok(t) => println!("{t}"), Err(t) => anyhow::bail!(t) },
        LocalEvent::Taken { from, summary, message, paths, .. } => {
            println!("Pacote de {from}: {summary}\n\n{message}");
            if !paths.is_empty() { println!("\nArquivos:"); for p in paths { println!("- {p}"); } }
        }
        _ => {}
    }
    Ok(())
}

/// The user's home: `HOME`, else `USERPROFILE`, else empty.
fn home() -> std::path::PathBuf { std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(std::path::PathBuf::from).unwrap_or_default() }

/// The Handoff folder: `HANDOFF_DIR`, else `<home>/.handoff`.
fn handoff_dir() -> std::path::PathBuf { std::env::var_os("HANDOFF_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| home().join(".handoff")) }

/// Starts the update in its own PowerShell window and returns, since the installer replaces this program too.
/// Fails off Windows, or when this PC's relay is unknown or not a plain address.
fn update() -> anyhow::Result<()> {
    if !cfg!(windows) { anyhow::bail!("no WSL/Linux, atualize com scripts/install-wsl.sh a partir do repositório.") }
    let relay = local::update::relay_url().ok_or_else(|| anyhow::anyhow!("não sei qual é o relay deste PC (falta HANDOFF_RELAY)."))?;
    let cmd = local::update::update_command(&relay).ok_or_else(|| anyhow::anyhow!("endereço do relay inválido: {relay}"))?;
    std::process::Command::new("powershell").args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &cmd]).spawn()?;
    println!("Atualização iniciada: o Handoff fecha, baixa a versão oficial mais nova e abre de novo.");
    Ok(())
}

async fn open() -> anyhow::Result<Ws> {
    let secret = std::fs::read_to_string(handoff_dir().join("local.secret"))
        .map_err(|_| anyhow::anyhow!("handoffd ainda não rodou neste PC (falta ~/.handoff/local.secret). Inicie o handoffd primeiro."))?;
    let url = std::env::var("HANDOFF_LOCAL").unwrap_or_else(|_| "ws://127.0.0.1:8788/local".into());
    let mut req = url.into_client_request()?;
    req.headers_mut().insert("authorization", format!("Bearer {}", secret.trim()).parse()?);
    let (ws, _) = tokio_tungstenite::connect_async(req).await.map_err(|e| anyhow::anyhow!("não achei o handoffd ({e}). Ele está rodando?"))?;
    Ok(ws)
}

async fn send(ws: &mut Ws, r: &LocalReq) -> anyhow::Result<()> { ws.send(Message::Text(serde_json::to_string(r)?.into())).await?; Ok(()) }

async fn next(ws: &mut Ws) -> anyhow::Result<LocalEvent> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) => if let Ok(e) = serde_json::from_str(&t) { return Ok(e) },
            Some(Ok(_)) => continue,
            _ => anyhow::bail!("o handoffd fechou a conexão"),
        }
    }
}

fn print_state(e: &LocalEvent) {
    if let LocalEvent::State { email, dnd, conns, mailbox, paused, .. } = e {
        println!("Conta: {}{}{}", email.as_deref().unwrap_or("(não entrou)"), if *dnd { " · não perturbe" } else { "" }, if *paused { " · mensagens pausadas" } else { "" });
        println!("Conexões: {} de 3 · caixa postal: {mailbox}", conns.len());
        for c in conns {
            let code = if c.code.is_empty() { String::new() } else { format!(" · código {}", c.code) };
            println!("  {} · {} ({}) ↔ {}{code}", c.id, c.peer, c.peer_chat, c.my_chat);
        }
    }
}

async fn login(email: &str) -> anyhow::Result<()> {
    let mut ws = open().await?;
    send(&mut ws, &LocalReq::Login { email: email.into() }).await?;
    loop {
        match next(&mut ws).await? {
            LocalEvent::CodeSent => break,
            LocalEvent::LoginError { code } => anyhow::bail!("não deu para mandar o código: {code}"),
            _ => {}
        }
    }
    println!("Mandamos um código para {email}. Digite o código:");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    send(&mut ws, &LocalReq::Code { email: email.into(), code: line.trim().into() }).await?;
    let done = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            match next(&mut ws).await? {
                e @ LocalEvent::State { email: Some(_), .. } => { print_state(&e); return Ok(()) }
                LocalEvent::LoginError { code } => anyhow::bail!("código não aceito: {code}"),
                _ => {}
            }
        }
    }).await;
    match done { Ok(r) => r, Err(_) => anyhow::bail!("o relay não respondeu em 15 s. Confira o endereço do relay.") }
}

/// Prints the instructions any AI with a terminal needs, for this account and this `handoff`.
async fn prompt() -> anyhow::Result<()> {
    let mut ws = open().await?;
    send(&mut ws, &LocalReq::Conns).await?;
    let email = loop { if let LocalEvent::State { email, .. } = next(&mut ws).await? { break email } };
    let Some(email) = email else { anyhow::bail!("entre primeiro: handoff login seu@email") };
    let cli = std::env::current_exe()?.display().to_string().replace('\\', "/");
    print!("{}", local::prompt::ai_prompt(&email, &cli));
    Ok(())
}

async fn status() -> anyhow::Result<()> {
    let mut ws = open().await?;
    send(&mut ws, &LocalReq::Conns).await?;
    loop { let e = next(&mut ws).await?; if matches!(e, LocalEvent::State { .. }) { print_state(&e); return Ok(()) } }
}

/// The incoming package waiting for a chat choice.
struct Waiting { pkg: String, chats: Vec<LocalChat> }

async fn watch() -> anyhow::Result<()> {
    let mut ws = open().await?;
    send(&mut ws, &LocalReq::Conns).await?;
    println!("Esperando pacotes e pedidos… (Ctrl+C para sair)");
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    let mut waiting: Option<Waiting> = None;
    let mut pending_pkg: Option<String> = None;
    loop {
        tokio::select! {
            ev = next(&mut ws) => match ev? {
                e @ LocalEvent::State { .. } => print_state(&e),
                LocalEvent::Incoming { pkg, from, from_chat, kind, summary, files, from_mailbox } => {
                    println!("\n━━ {} quer se conectar ━━", from.split('@').next().unwrap_or(&from));
                    println!("{summary}");
                    println!("de: {from} · chat: {from_chat} · {files} arquivo(s){}", if from_mailbox { " · da caixa postal" } else { "" });
                    if kind == Kind::Pairing && !from_mailbox { send(&mut ws, &LocalReq::OnScreen { pkg: pkg.clone() }).await?; }
                    pending_pkg = Some(pkg);
                    send(&mut ws, &LocalReq::ListChats).await?;
                }
                LocalEvent::Chats { chats } => if let Some(pkg) = pending_pkg.take() {
                    if chats.is_empty() { println!("Nenhum chat do Claude aberto neste PC. Abra um chat e peça para rodar `handoff take`."); continue }
                    println!("Entregar em qual chat? (número + Enter; só Enter ignora)");
                    for (i, c) in chats.iter().enumerate() { println!("  {}. {} · {}{}", i + 1, c.name, if c.app { "app" } else { "terminal" }, if c.busy { " (ocupado)" } else { "" }); }
                    waiting = Some(Waiting { pkg, chats });
                },
                LocalEvent::Pairing { state, .. } => println!("· pareamento: {}", pairing_line(&state)),
                LocalEvent::Delivered { chat, .. } => println!("✓ entregue em {chat}"),
                LocalEvent::DeliveryFailed { reason, .. } => println!("✗ a entrega falhou: {reason}"),
                LocalEvent::Sent { to_mailbox, .. } => println!("· enviado{}", if to_mailbox { " (caixa postal)" } else { "" }),
                LocalEvent::Error { code } => println!("! {code}"),
                _ => {}
            },
            line = stdin.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                if let Some(w) = waiting.take() {
                    match pick(&line, &w.chats) {
                        Some(chat) => { println!("Aceito → {chat}"); send(&mut ws, &LocalReq::Accept { pkg: w.pkg, chat }).await?; }
                        None => println!("Ignorado."),
                    }
                }
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["login", email] => login(email).await,
        ["watch"] => watch().await,
        ["status"] => status().await,
        ["prompt"] => prompt().await,
        ["update"] => update(),
        ["doctor"] => std::process::exit(if doctor::run().await { 0 } else { 1 }),
        ["dnd", on @ ("on" | "off")] => async {
            let mut ws = open().await?;
            send(&mut ws, &LocalReq::SetDnd { on: on == "on" }).await?;
            loop { let e = next(&mut ws).await?; if matches!(e, LocalEvent::State { .. }) { print_state(&e); return Ok(()) } }
        }.await,
        ["pause", on @ ("on" | "off")] => async {
            let mut ws = open().await?;
            send(&mut ws, &LocalReq::SetPaused { on: on == "on" }).await?;
            loop { let e = next(&mut ws).await?; if matches!(e, LocalEvent::State { .. }) { print_state(&e); return Ok(()) } }
        }.await,
        ref a => match request(a) { Ok(req) => run(req).await, Err(u) => { eprintln!("{u}"); std::process::exit(2) } },
    };
    if let Err(e) = r { eprintln!("{e}"); std::process::exit(1) }
}

#[cfg(test)]
mod tests {
    use local::LocalChat;
    use proto::msg::{FailReason, PairState};

    use super::*;

    fn chats() -> Vec<LocalChat> { ["Docs FA", "Telas do FA"].iter().map(|n| LocalChat { name: (*n).into(), session_id: (*n).into(), busy: false, app: false }).collect() }

    #[test]
    fn a_number_picks_a_chat_and_anything_else_declines() {
        assert_eq!(pick("2", &chats()), Some("Telas do FA".to_string()));
        assert_eq!(pick(" 1 ", &chats()), Some("Docs FA".to_string()));
        for no in ["", "0", "3", "x"] { assert_eq!(pick(no, &chats()), None, "{no}"); }
    }

    #[test]
    fn pairing_states_read_in_portuguese() {
        assert_eq!(pairing_line(&PairState::OnScreen { remaining_ms: 30_000 }), "está vendo: 30 s para aceitar");
        assert_eq!(pairing_line(&PairState::Failed { reason: FailReason::NoAnswer, in_mailbox: false }), "não respondeu");
    }

    fn req(a: &[&str]) -> Result<LocalReq, String> { request(a) }

    #[test]
    fn say_joins_the_words_after_the_conn() {
        assert_eq!(req(&["say", "k1", "Botão", "fixo?"]), Ok(LocalReq::Say { conn: "k1".into(), text: "Botão fixo?".into() }));
        assert!(req(&["say", "k1"]).is_err());
    }

    #[test]
    fn pair_needs_chat_and_takes_files() {
        assert_eq!(req(&["pair", "c@m.com", "Resumo", "Oi", "--chat", "Docs FA", "--file", "/a.png", "--file", "/b.pdf"]),
            Ok(LocalReq::Pair { to: "c@m.com".into(), summary: "Resumo".into(), message: "Oi".into(), my_chat: "Docs FA".into(), files: vec!["/a.png".into(), "/b.pdf".into()], new: false, my_chat_id: String::new() }));
        assert!(req(&["pair", "c@m.com", "Resumo", "Oi"]).unwrap_err().contains("--chat"));
    }

    #[test]
    fn take_and_end() {
        assert_eq!(req(&["take"]), Ok(LocalReq::Take { from: None, my_chat: String::new() }));
        assert_eq!(req(&["take", "--from", "c@m.com"]), Ok(LocalReq::Take { from: Some("c@m.com".into()), my_chat: String::new() }));
        assert_eq!(req(&["end", "k1"]), Ok(LocalReq::End { conn: "k1".into() }));
    }

    #[test]
    fn a_state_broadcast_answers_only_end() {
        let st = LocalEvent::State { email: None, dnd: false, conns: vec![], mailbox: 0, visible: true, paused: false };
        assert!(answers(&LocalReq::End { conn: "k1".into() }, &st));
        assert!(!answers(&LocalReq::Say { conn: "k1".into(), text: "oi".into() }, &st));
        assert!(answers(&LocalReq::Say { conn: "k1".into(), text: "oi".into() }, &LocalEvent::PeerState { conn: "k1".into(), online: true }));
    }

    #[test]
    fn mailbox_and_rechat_are_chat_commands() {
        assert_eq!(req(&["mailbox"]), Ok(LocalReq::FetchMailbox));
        assert_eq!(req(&["mailbox", "open", "p1", "--chat", "Docs FA"]), Ok(LocalReq::MailTo { pkg: "p1".into(), chat: "Docs FA".into() }));
        assert_eq!(req(&["mailbox", "discard", "p1"]), Ok(LocalReq::DiscardMail { pkg: "p1".into() }));
        assert_eq!(req(&["rechat", "k1", "--chat", "Docs FA"]), Ok(LocalReq::Rechat { conn: "k1".into(), chat: "Docs FA".into() }));
        assert!(req(&["mailbox", "open", "p1"]).is_err());
        let mail_to = req(&["mailbox", "open", "p1", "--chat", "X"]).unwrap();
        assert!(answers(&mail_to, &LocalEvent::Delivered { pkg: "p1".into(), chat: "X".into() }));
        assert!(!answers(&mail_to, &LocalEvent::Delivered { pkg: "p2".into(), chat: "X".into() }));
        assert!(!answers(&mail_to, &LocalEvent::Ok));
    }

    #[test]
    fn ping_tells_whether_the_peer_chat_is_open() {
        let open = LocalEvent::PeerChat { conn: "k1".into(), open: true };
        assert!(answers(&LocalReq::Ping { conn: "k1".into() }, &open));
        assert!(chat_line("k1", Some(&open)).unwrap().contains("aberto"));
        assert!(chat_line("k1", Some(&LocalEvent::PeerChat { conn: "k1".into(), open: false })).unwrap_err().contains("caixa postal"));
        assert!(chat_line("k1", None).is_err());
    }

    #[test]
    fn ping_is_a_chat_command() {
        assert_eq!(req(&["ping", "k1"]), Ok(LocalReq::Ping { conn: "k1".into() }));
        assert!(req(&["ping"]).is_err());
    }

    #[test]
    fn a_say_is_sent_only_when_the_relay_says_the_other_side_is_there() {
        let say = req(&["say", "k1", "oi"]).unwrap();
        let (up, down) = (LocalEvent::PeerState { conn: "k1".into(), online: true }, LocalEvent::PeerState { conn: "k1".into(), online: false });
        assert!(!answers(&say, &LocalEvent::Ok), "another request's Ok is not this say's answer");
        assert_eq!(outcome(&say, &up), Ok("Enviado.".into()));
        assert!(outcome(&say, &down).unwrap_err().contains("não foi entregue"));
        assert!(outcome(&say, &LocalEvent::Error { code: "offline".into() }).unwrap_err().contains("relay"));
        let ping = req(&["ping", "k1"]).unwrap();
        assert!(answers(&ping, &down));
        assert!(outcome(&ping, &up).unwrap().contains("no ar"));
        assert!(outcome(&ping, &down).unwrap_err().contains("fora do ar"));
    }

    #[test]
    fn pair_rejects_misplaced_or_extra_words() {
        // unquoted summary: would silently become summary "Teste", message "do"
        assert!(req(&["pair", "c@m.com", "Teste", "do", "Handoff", "--chat", "X"]).is_err());
        // flags before the texts
        assert!(req(&["pair", "c@m.com", "--chat", "Docs", "r", "m"]).is_err());
        // --file with no path
        assert!(req(&["pair", "c@m.com", "r", "m", "--chat", "X", "--file"]).is_err());
    }

    #[test]
    fn pair_can_ask_for_a_new_connection() {
        assert!(matches!(req(&["pair", "c@m.com", "r", "m", "--chat", "X", "--nova"]), Ok(LocalReq::Pair { new: true, .. })));
        assert!(matches!(req(&["pair", "c@m.com", "r", "m", "--nova", "--chat", "X"]), Ok(LocalReq::Pair { new: true, .. })));
        assert!(matches!(req(&["pair", "c@m.com", "r", "m", "--chat", "X"]), Ok(LocalReq::Pair { new: false, .. })));
        assert!(answers(&req(&["pair", "c@m.com", "r", "m", "--chat", "X"]).unwrap(), &LocalEvent::Reused { conn: "k1".into() }));
    }
}
