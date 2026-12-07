//! The daemon's core: a pure state machine. Local requests and relay messages in, actions out.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use local::{ConnView, LocalEvent, LocalReq, PackageBody};
use proto::msg::{ClientMsg, Kind, ServerMsg, Stage};
use proto::seal::KeyPair;

use crate::ports::Agents;
use crate::store::{DaemonState, DaemonStore};

/// Prefix of Handoff's own notices between daemons; a notice is never answered with another notice.
pub const NOTICE: &str = "⚠ [Handoff] ";

/// The `handoff` CLI installed next to this daemon, so any chat can answer from its terminal
/// without an MCP or a skill. Plain "handoff" when it is not there (tests, PATH installs).
pub(crate) fn cli() -> &'static str {
    static CLI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CLI.get_or_init(|| {
        let p = std::env::current_exe().ok().map(|e| e.with_file_name(format!("handoff{}", std::env::consts::EXE_SUFFIX)));
        // forward slashes: a Windows path then survives both Bash and PowerShell unquoted
        match p.filter(|p| p.is_file()).map(|p| p.display().to_string().replace('\\', "/")) {
            Some(p) if p.contains(' ') => format!("\"{p}\""),
            Some(p) => p,
            None => "handoff".into(),
        }
    })
}

/// A value goes into a footer command only when it cannot break out of a shell argument
/// (no quotes, `$`, backticks, `;`, `|`, `&`, `\\`…); otherwise the chat sees `placeholder`.
fn shell_arg<'a>(v: &'a str, spaces: bool, placeholder: &'a str) -> &'a str {
    let ok = !v.is_empty() && v.chars().all(|c| c.is_alphanumeric() || "-_.:@+()[],".contains(c) || (spaces && c == ' '));
    if ok { v } else { placeholder }
}
pub(crate) fn conn_arg(conn: &str) -> &str { shell_arg(conn, false, "<conexão>") }

/// Every delivery comes from a short-lived `claude -p`: the chat must learn how to answer, or it will
/// SendMessage back to a sender that no longer exists.
pub(crate) fn reply_footer(peer: &str, conn: &str) -> String {
    format!("\n\n— Mensagem de {peer} pelo Handoff. Para responder, rode no terminal: {} say {} 'sua resposta'. Não use SendMessage: este remetente é temporário e não recebe respostas.", cli(), conn_arg(conn))
}
pub(crate) fn loose_footer(from: &str, my_chat: &str) -> String {
    format!("\n\n— Pacote de {from} pelo Handoff. Para responder, rode no terminal: {} pair {} 'resumo curto' 'sua mensagem' --chat '{}' (abre uma conversa). Não use SendMessage: este remetente é temporário.", cli(), shell_arg(from, false, "<e-mail>"), shell_arg(my_chat, true, "<nome deste chat>"))
}
/// The context a package part (`summary` or `body`) is sealed under, so a part cannot pass for another package's.
pub(crate) fn pkg_ctx(pkg: &str, part: &str) -> String { format!("pkg:{pkg}:{part}") }
/// The context a text between linked chats is sealed under, so it cannot pass for another connection's.
pub(crate) fn peer_ctx(conn: &str) -> String { format!("peer:{conn}") }
/// Milliseconds since the Unix epoch; 0 when the clock is before it.
pub(crate) fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }
pub(crate) const PEER_PER_MINUTE: usize = 30;
pub(crate) const AUTO_FOOTER: &str = "\n\n— Aviso automático do Handoff: não responda a este remetente.";

mod receive;
mod send;
mod talk;

#[derive(Debug, PartialEq)]
pub enum Action {
    Relay(ClientMsg),
    Ui(LocalEvent),
    /// Post `text` into the local chat `chat`, signed as `sender`. `pkg` is set when it delivers a package.
    Deliver { pkg: Option<String>, sender: String, chat: String, text: String },
}

/// A package being sent while we wait for the recipient's public key.
pub(crate) struct Outgoing { pub pkg: String, pub to: String, pub kind: Kind, pub from_chat: String, pub summary: String, pub body: PackageBody }

pub struct Gate {
    pub(crate) store: DaemonStore,
    pub(crate) keys: KeyPair,
    pub(crate) agents: Arc<dyn Agents>,
    pub(crate) email: Option<String>,
    pub(crate) dnd: bool,
    pub(crate) mailbox: usize,
    pub(crate) state: DaemonState,
    pub(crate) pubkeys: HashMap<String, String>,
    pub(crate) waiting_key: HashMap<String, Vec<Outgoing>>,
    /// pkg → (my chat that asked, peer email): where a pairing outcome goes.
    pub(crate) origin: HashMap<String, (String, String)>,
    pub(crate) received: HashMap<String, receive::Received>,
    /// Arrival order, newest last, for "take the package".
    pub(crate) order: Vec<String>,
    /// pkg → local chat chosen when accepting a pairing.
    pub(crate) accepted: HashMap<String, String>,
    /// Texts for a peer whose public key we are still waiting for: email → (conn, text).
    pub(crate) waiting_say: HashMap<String, Vec<(String, String)>>,
    pub(crate) last_sent: u64,
    pub(crate) arrivals: HashMap<String, Vec<u64>>,
    /// Mailbox package → local chat it goes into as soon as the relay hands it over.
    pub(crate) redeliver: HashMap<String, String>,
    pub(crate) reading: HashSet<String>,
}

impl Gate {
    pub fn new(store: DaemonStore, agents: Arc<dyn Agents>) -> Gate {
        let keys = store.keys();
        let state = store.state();
        let email = store.config().email;
        Gate { store, keys, agents, email, dnd: false, mailbox: 0, state, pubkeys: HashMap::new(), waiting_key: HashMap::new(), origin: HashMap::new(), received: HashMap::new(), order: vec![], accepted: HashMap::new(), waiting_say: HashMap::new(), last_sent: 0, arrivals: HashMap::new(), redeliver: HashMap::new(), reading: HashSet::new() }
    }

    pub fn on_local(&mut self, req: LocalReq) -> Vec<Action> {
        match req {
            LocalReq::SetDnd { on } => self.set_dnd(on),
            LocalReq::Directory => vec![Action::Relay(ClientMsg::Directory)],
            LocalReq::SetVisible { visible } => {
                self.state.hidden = !visible;
                self.store.set_state(&self.state);
                vec![Action::Relay(ClientMsg::SetVisible { visible }), Action::Ui(self.state_event())]
            }
            LocalReq::Pair { to, summary, message, files, my_chat, new } => {
                let my_chat = match self.resolve_chat(&my_chat) { Ok(c) => c, Err(e) => return vec![*e] };
                // a chat already talking to that person keeps using the connection (files need a pairing)
                match self.open_link(&to, &my_chat).filter(|_| !new && files.is_empty()) {
                    Some(conn) => self.reuse(conn, my_chat, message),
                    None => self.request(to, Kind::Pairing, my_chat, summary, message, files),
                }
            }
            LocalReq::SendLoose { to, message, files } => {
                let summary = if message.is_empty() { format!("{} arquivos", files.len()) } else { message.chars().take(80).collect() };
                self.request(to, Kind::Loose, "Handoff".into(), summary, message, files)
            }
            LocalReq::Conns => vec![Action::Ui(self.state_event())],
            LocalReq::OnScreen { pkg } => vec![Action::Relay(ClientMsg::Receipt { pkg, stage: Stage::OnScreen })],
            LocalReq::Busy { pkg } => vec![Action::Relay(ClientMsg::Busy { pkg })],
            LocalReq::ListChats => vec![Action::Ui(LocalEvent::Chats { chats: self.agents.list().unwrap_or_default() })],
            LocalReq::Accept { pkg, chat } => self.accept(pkg, chat),
            LocalReq::FetchMailbox => vec![Action::Relay(ClientMsg::FetchMailbox)],
            LocalReq::OpenMail { pkg } => vec![Action::Relay(ClientMsg::OpenMail { pkg })],
            LocalReq::DiscardMail { pkg } => {
                self.mailbox = self.mailbox.saturating_sub(1);
                self.unpark(&pkg);
                vec![Action::Relay(ClientMsg::DiscardMail { pkg }), Action::Ui(LocalEvent::Ok)]
            }
            LocalReq::MailTo { pkg, chat } => self.mail_to(pkg, &chat),
            LocalReq::ReadMail { pkg } => { self.unpark(&pkg); self.reading.insert(pkg.clone()); vec![Action::Relay(ClientMsg::OpenMail { pkg })] }
            LocalReq::Rechat { conn, chat } => self.rechat(conn, &chat),
            LocalReq::Recall { pkg, to } => vec![Action::Relay(ClientMsg::Recall { pkg, to })],
            LocalReq::ToMailbox { pkg } => vec![Action::Relay(ClientMsg::ToMailbox { pkg })],
            LocalReq::Discard { .. } => vec![Action::Ui(LocalEvent::Ok)],
            LocalReq::Take { from, .. } => self.take(from),
            LocalReq::Say { conn, text } => self.say(conn, text),
            LocalReq::Ping { conn } => self.ping(conn),
            LocalReq::End { conn } => vec![Action::Relay(ClientMsg::End { conn })],
            LocalReq::SetPaused { on } => {
                self.state.paused = on;
                self.store.set_state(&self.state);
                vec![Action::Ui(self.state_event())]
            }
            _ => vec![Action::Ui(LocalEvent::Error { code: "unsupported".into() })],
        }
    }

    pub fn on_relay(&mut self, msg: ServerMsg) -> Vec<Action> {
        match msg {
            ServerMsg::Pubkey { email, pubkey } => self.got_pubkey(email, pubkey),
            ServerMsg::Pairing { pkg, state } => self.pairing_update(pkg, state),
            ServerMsg::Sent { pkg, to_mailbox } => vec![Action::Ui(LocalEvent::Sent { pkg, to_mailbox })],
            ServerMsg::Error { code } => vec![Action::Ui(LocalEvent::Error { code })],
            ServerMsg::Incoming { pkg, from, from_chat, kind, summary, body, from_mailbox } => {
                let mut out = self.incoming(pkg.clone(), from, from_chat, kind, &summary, &body, from_mailbox);
                if from_mailbox { self.mailbox = self.mailbox.saturating_sub(1) }
                if self.reading.remove(&pkg) && self.received.contains_key(&pkg) { out.extend(self.taken(pkg)) }
                else if let Some(chat) = self.redeliver.remove(&pkg) && self.received.contains_key(&pkg) { out.extend(self.accept(pkg, chat)) }
                out
            }
            ServerMsg::Mailbox { items } => self.mailbox_list(items),
            ServerMsg::Peer { conn, from, text } => self.peer_in(conn, from, &text),
            ServerMsg::Ended { conn } => self.ended(conn),
            ServerMsg::Recalled { pkg, ok } => vec![Action::Ui(LocalEvent::Recalled { pkg, ok })],
            ServerMsg::Welcome { email, conns } => self.welcome(email, conns),
            ServerMsg::Directory { people } => vec![Action::Ui(LocalEvent::Directory { people })],
            ServerMsg::Pong { conn, online } => vec![Action::Ui(LocalEvent::PeerState { conn, online })],
            _ => vec![],
        }
    }

    pub fn on_delivery(&mut self, pkg: Option<String>, chat: String, result: Result<(), String>) -> Vec<Action> {
        let Some(pkg) = pkg else {
            // a notice into the asking chat (paired, reused): the app stops saying it is working
            return match result { Ok(()) => vec![Action::Ui(LocalEvent::Delivered { pkg: String::new(), chat })], Err(reason) => vec![Action::Ui(LocalEvent::DeliveryFailed { pkg: String::new(), reason: format!("{chat}: {reason}") })] };
        };
        match result {
            Ok(()) => { self.state.delivered.push(pkg.clone()); self.store.set_state(&self.state); vec![Action::Ui(LocalEvent::Delivered { pkg, chat })] }
            Err(reason) => vec![Action::Ui(LocalEvent::DeliveryFailed { pkg, reason })],
        }
    }

    /// The account left (sign-out, another relay): the app must not keep showing it.
    /// Links stay on disk: signing in again to the same relay finds them live (`welcome`).
    pub(crate) fn signed_out(&mut self) {
        self.email = None;
        self.pubkeys.clear(); self.waiting_key.clear(); self.waiting_say.clear(); self.origin.clear();
    }

    /// A send time for a sealed box: now, or one millisecond after the previous send when the clock has not moved
    /// past it, so the times one daemon stamps always grow.
    pub(crate) fn stamp(&mut self) -> u64 {
        self.last_sent = now_ms().max(self.last_sent + 1);
        self.last_sent
    }

    pub(crate) fn state_event(&self) -> LocalEvent {
        let me = self.email.clone().unwrap_or_default();
        // signed out: the links wait on disk, but nobody is using them
        let conns = self.state.conns.iter().filter(|_| self.email.is_some()).map(|l| {
            let (peer, peer_chat) = if l.conn.a == me { (&l.conn.b, &l.conn.b_chat) } else { (&l.conn.a, &l.conn.a_chat) };
            let code = if l.peer_key.is_empty() { String::new() } else { proto::seal::verification_code(&self.keys.public_b64(), &l.peer_key) };
            ConnView { id: l.conn.id.clone(), peer: peer.clone(), peer_chat: peer_chat.clone(), my_chat: l.my_chat.clone(), code }
        }).collect();
        LocalEvent::State { email: self.email.clone(), dnd: self.dnd, conns, mailbox: self.mailbox, visible: !self.state.hidden, paused: self.state.paused }
    }
}

#[cfg(test)]
pub(crate) mod testkit {
    use std::sync::Arc;

    use crate::paths::Paths;
    use crate::ports::fakes::FakeAgents;
    use crate::store::{Config, DaemonStore};

    use super::Gate;

    /// A gate for v@m.com over a temp folder, with local chats "Docs FA" and "Telas do FA".
    pub fn gate() -> (tempfile::TempDir, Gate) { gate_with(Arc::new(FakeAgents::with(&["Docs FA", "Telas do FA"]))) }

    /// The same gate over `agents`, which the test keeps to rename or close chats.
    pub fn gate_with(agents: Arc<FakeAgents>) -> (tempfile::TempDir, Gate) {
        let dir = tempfile::tempdir().unwrap();
        let store = DaemonStore::new(Paths::new(dir.path().join("h"))).unwrap();
        store.set_config(&Config { email: Some("v@m.com".into()), ..Config::default() });
        let g = Gate::new(store, agents);
        (dir, g)
    }

    #[test]
    fn hostile_values_never_reach_the_footer_command() {
        let evil = "x$(rm -rf ~)@m.com";
        // the sender's name in the prose is plain text, like the message itself; only the command must be clean
        let cmd = |t: &str| t.split("rode no terminal:").nth(1).unwrap_or_default().to_string();
        let t = cmd(&super::loose_footer(evil, "Docs `id`"));
        assert!(!t.contains("$(") && !t.contains('`'), "{t}");
        assert!(t.contains("pair <e-mail> ") && t.contains("--chat '<nome deste chat>'"), "{t}");
        let t = cmd(&super::reply_footer("c@m.com", "k1; rm -rf ~"));
        assert!(!t.contains("rm -rf") && t.contains("say <conexão> "), "{t}");
        // ordinary values pass through untouched, accents and brackets included
        assert!(super::loose_footer("c@m.com", "[LOG] Ação 2").contains("pair c@m.com 'resumo curto' 'sua mensagem' --chat '[LOG] Ação 2'"));
        // single quotes: the reply Claude writes there is never expanded by the shell
        assert!(super::reply_footer("c@m.com", "k1").contains("say k1 'sua resposta'"));
    }
}
