//! Text between linked chats, a closed chat answering "unavailable", ending, and reconciling on Welcome.
use std::collections::HashSet;

use local::{FileBlob, LocalEvent, PackageBody};
use proto::msg::{ClientMsg, Conn};
use proto::seal::{Sealed, open, seal};

use super::{Action, Gate};
use crate::paths::{sender_name, write_package};

pub(crate) const PARKED: &str = "conexão ";
/// The probe a `ping` sends through a connection, and the two answers the other side's daemon gives; none reaches a chat.
const PROBE: &str = "⚠ [Handoff] sonda";
const PROBE_OPEN: &str = "⚠ [Handoff] sonda: chat aberto";
const PROBE_CLOSED: &str = "⚠ [Handoff] sonda: chat fechado";
const LIST_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// The sealing context of the files sent with a text on connection `conn`.
fn files_ctx(conn: &str) -> String { format!("{}:files", super::peer_ctx(conn)) }

impl Gate {
    fn link_of(&self, conn: &str) -> Option<crate::store::ConnLink> { self.state.conns.iter().find(|l| l.conn.id == conn).cloned() }

    /// The current name of the open chat with session id `id`, remembering the id for that name.
    /// `None` when `id` is empty, the listing fails or no open chat has it.
    pub(crate) fn chat_by_id(&mut self, id: &str) -> Option<String> {
        if id.is_empty() { return None }
        let name = self.agents.list()?.into_iter().find(|c| c.session_id == id)?.name;
        self.chat_ids.insert(name.clone(), id.into());
        Some(name)
    }

    /// The connection this chat already has with `to`, if any: the chat is known by its session id
    /// `my_chat_id` when given and the link has one, else by its name `my_chat`.
    pub(crate) fn open_link(&self, to: &str, my_chat: &str, my_chat_id: &str) -> Option<String> {
        let to = proto::email::normalize_email(to)?;
        let mine = |l: &&crate::store::ConnLink| if !my_chat_id.is_empty() && !l.my_chat_id.is_empty() { l.my_chat_id == my_chat_id } else { l.my_chat == my_chat };
        self.state.conns.iter().filter(mine).find(|l| *self.peer_of(&l.conn).0 == to).map(|l| l.conn.id.clone())
    }

    /// A pairing request to someone this chat already talks to: the message and `files` go through
    /// the open connection, and the chat learns why (and how to ask for a new one).
    pub(crate) fn reuse(&mut self, conn: String, my_chat: String, message: String, files: Vec<String>) -> Vec<Action> {
        let blobs = match Self::read_files(&files, message.len()) { Ok(b) => b, Err(e) => return e };
        let peer = self.link_of(&conn).map(|l| self.peer_of(&l.conn));
        let mut out = self.say_files(conn.clone(), message, blobs);
        out.push(Action::Ui(LocalEvent::Reused { conn: conn.clone() }));
        if let Some((email, chat)) = peer {
            out.push(Action::Deliver { pkg: None, sender: "Handoff".into(), chat: my_chat, text: format!("Você já está conectado com {email} ({chat}): a mensagem foi pela conexão {conn}. Para abrir outra, peça de novo com --nova.{}", super::AUTO_FOOTER) });
        }
        out
    }

    pub(crate) fn peer_of(&self, c: &Conn) -> (String, String) {
        let me = self.email.clone().unwrap_or_default();
        if c.a == me { (c.b.clone(), c.b_chat.clone()) } else { (c.a.clone(), c.a_chat.clone()) }
    }

    /// Asks the relay whether the other side of `conn` is online (its `Pong` reaches the app as `PeerState`) and asks
    /// the other side's daemon, with a probe, whether the linked chat is open (its answer reaches the app as `PeerChat`).
    pub(crate) fn ping(&mut self, conn: String) -> Vec<Action> {
        match self.link_of(&conn) {
            Some(_) => {
                let mut out = vec![Action::Relay(ClientMsg::Ping { conn: conn.clone() })];
                out.extend(self.say(conn, PROBE.into()));
                out
            }
            None => vec![Action::Ui(LocalEvent::Error { code: "no_such_conn".into() })],
        }
    }

    /// Seals for the peer under the connection's context and sends, to the key the link trusts, or, for a link
    /// that trusts none yet, to the key the relay gives for the peer (asked for first when unknown). The relay's
    /// `Pong` tells the app whether the text went.
    pub(crate) fn say(&mut self, conn: String, text: String) -> Vec<Action> { self.say_files(conn, text, vec![]) }

    /// As `say`, with `files` sealed apart under the context `peer:<conn>:files` as a JSON list of blobs.
    pub(crate) fn say_files(&mut self, conn: String, text: String, files: Vec<FileBlob>) -> Vec<Action> {
        let Some(link) = self.link_of(&conn) else { return vec![Action::Ui(LocalEvent::Error { code: "no_such_conn".into() })] };
        let (peer, _) = self.peer_of(&link.conn);
        let pinned = (!link.peer_key.is_empty()).then(|| link.peer_key.clone());
        let Some(k) = pinned.or_else(|| self.pubkeys.get(&peer).cloned()) else {
            let first = !self.waiting_say.contains_key(&peer);
            self.waiting_say.entry(peer.clone()).or_default().push((conn, text, files));
            return if first { vec![Action::Relay(ClientMsg::PubkeyOf { email: peer })] } else { vec![] };
        };
        let at = self.stamp();
        let sealed_files = if files.is_empty() { Ok(None) } else { seal(&self.keys, &k, &files_ctx(&conn), at, &serde_json::to_vec(&files).expect("files json")).map(Some) };
        match (seal(&self.keys, &k, &super::peer_ctx(&conn), at, text.as_bytes()), sealed_files) {
            (Ok(text), Ok(files)) => vec![Action::Relay(ClientMsg::Peer { conn, text, files })],
            _ => vec![Action::Ui(LocalEvent::Error { code: "bad_recipient_key".into() })],
        }
    }

    /// Asks the relay to file `text` and `files` from `conn` in this account's own mailbox: a loose package with
    /// summary `conexão <conn>: ` plus the first 80 characters of `text`, summary and body sealed
    /// with this account's own key. Returns no action when sealing fails.
    fn park(&mut self, conn: String, text: &str, files: Vec<FileBlob>) -> Vec<Action> {
        let mine = self.keys.public_b64();
        let pkg = uuid::Uuid::new_v4().to_string();
        let summary = format!("{PARKED}{conn}: {}", text.chars().take(80).collect::<String>());
        let body = serde_json::to_vec(&PackageBody { message: text.into(), files }).unwrap_or_default();
        let at = self.stamp();
        let sealed = (seal(&self.keys, &mine, &super::pkg_ctx(&pkg, "summary"), at, summary.as_bytes()), seal(&self.keys, &mine, &super::pkg_ctx(&pkg, "body"), at, &body));
        match sealed {
            (Ok(summary), Ok(body)) => {
                self.state.parked.push(crate::store::Parked { pkg: pkg.clone(), conn: conn.clone() });
                self.store.set_state(&self.state);
                self.mailbox += 1;
                vec![Action::Relay(ClientMsg::Park { conn, pkg, summary, body })]
            }
            _ => vec![],
        }
    }

    /// A text, with any `files` sealed alongside it, from the other side of `conn`. Files that do not open under
    /// this connection from the same key and at the same time as the text, or hold more than `MAX_FILE_BYTES`, refuse it all with `unreadable_package`; files that reach the
    /// chat are written to the inbox and listed under the text. Dropped when it does not open under this connection, is older than or
    /// as old as the last one taken, or is one too many for the minute (`PEER_PER_MINUTE`); refused with
    /// `peer_key_mismatch:<conn>` when sealed by a key other than the one the link trusts (a link trusting none
    /// starts trusting this one). While paused it goes to this account's mailbox; otherwise into the linked chat,
    /// or to the mailbox, with a notice to the peer, when that chat is not open.
    pub(crate) fn peer_in(&mut self, conn: String, from: String, text: &Sealed, files: Option<&Sealed>) -> Vec<Action> {
        let Some(link) = self.link_of(&conn) else { return vec![] };
        let Ok(o) = open(&self.keys, text, &super::peer_ctx(&conn)) else { return vec![] };
        if !link.peer_key.is_empty() && o.from != link.peer_key {
            crate::runtime::log_delivery(&self.store, &link.my_chat, "texto recusado: a chave de quem enviou não é a desta conexão");
            return vec![Action::Ui(LocalEvent::Error { code: format!("peer_key_mismatch:{conn}") })];
        }
        if o.at_ms <= link.last_at { return vec![] }
        let files: Vec<FileBlob> = match files {
            None => vec![],
            Some(f) => match open(&self.keys, f, &files_ctx(&conn)).ok().filter(|f| f.from == o.from && f.at_ms == o.at_ms).and_then(|f| serde_json::from_slice::<Vec<FileBlob>>(&f.data).ok()) {
                Some(f) if f.iter().map(|b| b.data_b64.len() / 4 * 3).sum::<usize>() <= proto::timing::MAX_FILE_BYTES => f,
                _ => return vec![Action::Ui(LocalEvent::Error { code: "unreadable_package".into() })],
            },
        };
        let now = super::now_ms();
        let recent = self.arrivals.entry(conn.clone()).or_default();
        recent.retain(|t| now.saturating_sub(*t) < 60_000);
        if recent.len() >= super::PEER_PER_MINUTE {
            crate::runtime::log_delivery(&self.store, &link.my_chat, "texto descartado: limite por minuto da conexão");
            return vec![Action::Ui(LocalEvent::Error { code: format!("peer_flood:{conn}") })];
        }
        recent.push(now);
        if let Some(l) = self.state.conns.iter_mut().find(|l| l.conn.id == conn) {
            if l.peer_key.is_empty() { l.peer_key = o.from.clone() }
            l.last_at = o.at_ms;
        }
        self.store.set_state(&self.state);
        let Ok(text) = String::from_utf8(o.data) else { return vec![] };
        if text == PROBE {
            let open = !self.state.paused && self.agents.list().is_some_and(|c| self.chat_in(&conn, &c).is_some());
            return self.say(conn, if open { PROBE_OPEN } else { PROBE_CLOSED }.into());
        }
        if text == PROBE_OPEN || text == PROBE_CLOSED { return vec![Action::Ui(LocalEvent::PeerChat { conn, open: text == PROBE_OPEN })] }
        if self.state.paused { return self.park(conn, &text, files) }
        let chats = self.agents.list().or_else(|| { std::thread::sleep(LIST_RETRY); self.agents.list() });
        let Some(my_chat) = chats.as_deref().and_then(|c| self.chat_in(&conn, c)) else {
            let seen = chats.map_or("a lista de chats falhou duas vezes".into(), |c| c.iter().map(|c| format!("{} [{}]", c.name, c.session_id)).collect::<Vec<_>>().join(" | "));
            crate::runtime::log_delivery(&self.store, &link.my_chat, &format!("chat não encontrado (id {:?}); chats vistos: {seen}", link.my_chat_id));
            if text.starts_with(super::NOTICE) { return vec![]; }
            let me = self.email.clone().unwrap_or_default();
            let mut out = self.park(conn.clone(), &text, files);
            out.extend(self.say(conn, format!("{}O chat \"{}\" de {me} está indisponível agora: a mensagem ficou na caixa postal e é lida quando o chat voltar.", super::NOTICE, link.my_chat)));
            return out;
        };
        let (_, peer_chat) = self.peer_of(&link.conn);
        let mut text = text;
        if !files.is_empty() {
            match write_package(&self.store.paths, &uuid::Uuid::new_v4().to_string(), &PackageBody { message: String::new(), files }) {
                Ok(paths) => { text.push_str("\n\nArquivos:"); for p in paths { text.push_str(&format!("\n- {}", p.display())); } }
                Err(e) => return vec![Action::Ui(LocalEvent::Error { code: format!("inbox_write:{e}") })],
            }
        }
        let text = format!("{text}{}", super::reply_footer(&from, &conn));
        vec![Action::Deliver { pkg: None, sender: sender_name(&from, &peer_chat), chat: my_chat, text }]
    }

    /// The link's chat as it is called now among `chats`: found by session id (it may have been renamed), else
    /// by name; the link keeps the current name and id. `None` when the chat is not among them.
    pub(crate) fn chat_in(&mut self, conn: &str, chats: &[local::LocalChat]) -> Option<String> {
        let l = self.state.conns.iter_mut().find(|l| l.conn.id == conn)?;
        let now = chats.iter().find(|c| !l.my_chat_id.is_empty() && c.session_id == l.my_chat_id).or_else(|| chats.iter().find(|c| c.name == l.my_chat))?;
        if (l.my_chat.as_str(), l.my_chat_id.as_str()) != (now.name.as_str(), now.session_id.as_str()) {
            (l.my_chat, l.my_chat_id) = (now.name.clone(), now.session_id.clone());
            self.store.set_state(&self.state);
        }
        Some(now.name.clone())
    }

    /// The open local chat called `chat` or with session id `chat`, as its current name; otherwise the error
    /// `no_such_chat:` followed by the open chats, as an error event. A failed chat listing accepts `chat` as given.
    pub(crate) fn resolve_chat(&self, chat: &str) -> Result<String, Box<Action>> {
        let Some(chats) = self.agents.list() else { return Ok(chat.to_string()) };
        match chats.iter().find(|c| c.name == chat || (!chat.is_empty() && c.session_id == chat)) {
            Some(c) => Ok(c.name.clone()),
            None => Err(Box::new(Action::Ui(LocalEvent::Error { code: format!("no_such_chat: \"{chat}\" não está aberto; chats abertos: {}", chats.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(" | ")) }))),
        }
    }

    /// Forgets that mailbox package `pkg` holds a parked text.
    pub(crate) fn unpark(&mut self, pkg: &str) {
        let before = self.state.parked.len();
        self.state.parked.retain(|p| p.pkg != pkg);
        if self.state.parked.len() != before { self.store.set_state(&self.state) }
    }

    /// Asks the relay for mailbox package `pkg`, to be delivered into the open chat `chat` (name or session id) on arrival.
    pub(crate) fn mail_to(&mut self, pkg: String, chat: &str) -> Vec<Action> {
        let chat = match self.resolve_chat(chat) { Ok(c) => c, Err(e) => return vec![*e] };
        self.unpark(&pkg);
        self.redeliver.insert(pkg.clone(), chat);
        vec![Action::Relay(ClientMsg::OpenMail { pkg })]
    }

    /// Moves this side of `conn` to the open chat `chat` (name or session id), then delivers the texts parked for it.
    pub(crate) fn rechat(&mut self, conn: String, chat: &str) -> Vec<Action> {
        let Some(chats) = self.agents.list() else { return vec![Action::Ui(LocalEvent::Error { code: "chat_list_failed".into() })] };
        let Some(c) = chats.iter().find(|c| c.name == chat || (!chat.is_empty() && c.session_id == chat)).cloned() else {
            return vec![self.resolve_chat(chat).err().map_or(Action::Ui(LocalEvent::Error { code: "no_such_chat".into() }), |e| *e)];
        };
        let Some(l) = self.state.conns.iter_mut().find(|l| l.conn.id == conn) else { return vec![Action::Ui(LocalEvent::Error { code: "no_such_conn".into() })] };
        (l.my_chat, l.my_chat_id) = (c.name, c.session_id);
        self.store.set_state(&self.state);
        let mut out = vec![Action::Ui(self.state_event())];
        out.extend(self.tick());
        out
    }

    /// Asks the relay for every parked text whose chat is open again, to deliver it there; drops those whose
    /// connection has ended (they stay in the mailbox). Nothing while paused, or when the chat listing fails.
    pub fn tick(&mut self) -> Vec<Action> {
        if self.state.parked.is_empty() || self.state.paused { return vec![] }
        let Some(chats) = self.agents.list() else { return vec![] };
        let mut out = vec![];
        for p in std::mem::take(&mut self.state.parked) {
            if self.link_of(&p.conn).is_none() { continue }
            match self.chat_in(&p.conn, &chats) {
                Some(chat) => { self.redeliver.insert(p.pkg.clone(), chat); out.push(Action::Relay(ClientMsg::OpenMail { pkg: p.pkg })) }
                None => self.state.parked.push(p),
            }
        }
        self.store.set_state(&self.state);
        out
    }

    pub(crate) fn ended(&mut self, conn: String) -> Vec<Action> {
        let Some(link) = self.link_of(&conn) else { return vec![] };
        self.state.conns.retain(|l| l.conn.id != conn);
        self.store.set_state(&self.state);
        let (peer, peer_chat) = self.peer_of(&link.conn);
        vec![Action::Ui(self.state_event()), Action::Deliver { pkg: None, sender: "Handoff".into(), chat: link.my_chat, text: format!("A conexão com {peer} ({peer_chat}) foi encerrada.{}", super::AUTO_FOOTER) }]
    }

    pub(crate) fn welcome(&mut self, email: String, conns: Vec<Conn>) -> Vec<Action> {
        self.email = Some(email);
        let live: HashSet<&str> = conns.iter().map(|c| c.id.as_str()).collect();
        self.state.conns.retain(|l| live.contains(l.conn.id.as_str()));
        self.store.set_state(&self.state);
        let mut out = vec![Action::Ui(self.state_event())];
        // a new session: restore do-not-disturb and ask again for keys requested while offline
        if self.dnd { out.push(Action::Relay(ClientMsg::SetStatus { status: proto::msg::Status::Dnd })); }
        // and staying out of colleagues' directory (the relay forgets it when a session ends)
        if self.state.hidden { out.push(Action::Relay(ClientMsg::SetVisible { visible: false })); }
        let mut pending: Vec<String> = self.waiting_key.keys().chain(self.waiting_say.keys()).cloned().collect();
        pending.sort(); pending.dedup();
        out.extend(pending.into_iter().map(|email| Action::Relay(ClientMsg::PubkeyOf { email })));
        out
    }
}

#[cfg(test)]
mod tests {
    use local::{LocalEvent, LocalReq};
    use proto::msg::{ClientMsg, Conn, ServerMsg};
    use proto::seal::{KeyPair, open, seal};

    use crate::gate::testkit::gate;
    use crate::gate::{Action, Gate};

    fn linked() -> (tempfile::TempDir, Gate, KeyPair) {
        let (d, mut g) = gate();
        let peer = KeyPair::generate();
        g.on_relay(ServerMsg::Pubkey { email: "c@m.com".into(), pubkey: Some(peer.public_b64()) });
        g.link(Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas do FA".into() }, "Docs FA".into(), peer.public_b64());
        (d, g, peer)
    }
    fn peer_text(out: &[Action], k: &KeyPair) -> String {
        out.iter().find_map(|a| match a { Action::Relay(ClientMsg::Peer { text, .. }) => Some(String::from_utf8(open(k, text, "peer:k1").unwrap().data).unwrap()), _ => None }).expect("no Peer")
    }

    fn pair_again(new: bool, files: Vec<String>) -> LocalReq {
        LocalReq::Pair { to: "c@m.com".into(), summary: "de novo".into(), message: "Botão fixo?".into(), files, my_chat: "Docs FA".into(), new, my_chat_id: String::new() }
    }

    #[test]
    fn asking_again_uses_the_open_connection() {
        let (_d, mut g, peer) = linked();
        let out = g.on_local(pair_again(false, vec![]));
        assert_eq!(peer_text(&out, &peer), "Botão fixo?", "the message goes through k1");
        assert!(out.contains(&Action::Ui(LocalEvent::Reused { conn: "k1".into() })), "{out:?}");
        assert!(!out.iter().any(|a| matches!(a, Action::Relay(ClientMsg::Send { .. }) | Action::Relay(ClientMsg::PubkeyOf { .. }))), "no new pairing: {out:?}");
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { chat, text, .. } if chat == "Docs FA" && text.contains("conexão"))), "the chat learns it: {out:?}");
    }

    #[test]
    fn a_new_connection_only_when_asked() {
        let (_d, mut g, _peer) = linked();
        assert!(!g.on_local(pair_again(true, vec![])).iter().any(|a| matches!(a, Action::Ui(LocalEvent::Reused { .. }))));
    }

    #[test]
    fn files_go_through_the_open_connection_and_land_as_files() {
        let (d, mut g, peer) = linked();
        let f = d.path().join("tela.png");
        std::fs::write(&f, [1u8, 2, 3]).unwrap();
        let out = g.on_local(pair_again(false, vec![f.display().to_string()]));
        assert!(out.contains(&Action::Ui(LocalEvent::Reused { conn: "k1".into() })), "{out:?}");
        let files = out.iter().find_map(|a| match a { Action::Relay(ClientMsg::Peer { files: Some(f), .. }) => Some(f.clone()), _ => None }).expect("files on the Peer");
        let blobs: Vec<local::FileBlob> = serde_json::from_slice(&open(&peer, &files, "peer:k1:files").unwrap().data).unwrap();
        assert_eq!(blobs[0].name, "tela.png");
        let me = g.keys.public_b64();
        let text = seal(&peer, &me, "peer:k1", 9, b"segue").unwrap();
        let mine = seal(&peer, &me, "peer:k1:files", 9, &serde_json::to_vec(&blobs).unwrap()).unwrap();
        let got = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), text, files: Some(mine) });
        let text = got.iter().find_map(|a| match a { Action::Deliver { text, .. } => Some(text.clone()), _ => None }).expect("delivered");
        let path = text.lines().find_map(|l| l.strip_prefix("- ")).expect("file listed");
        assert_eq!(std::fs::read(path).unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn files_sealed_by_another_key_or_message_refuse_the_text() {
        let (_d, mut g, peer) = linked();
        let me = g.keys.public_b64();
        let text = seal(&peer, &me, "peer:k1", 9, b"segue").unwrap();
        let other = seal(&KeyPair::generate(), &me, "peer:k1:files", 9, b"[]").unwrap();
        let got = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), text: text.clone(), files: Some(other) });
        assert_eq!(got, vec![Action::Ui(LocalEvent::Error { code: "unreadable_package".into() })]);
        let earlier = seal(&peer, &me, "peer:k1:files", 8, b"[]").unwrap();
        let got = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), text, files: Some(earlier) });
        assert_eq!(got, vec![Action::Ui(LocalEvent::Error { code: "unreadable_package".into() })], "files from another message");
    }

    #[test]
    fn the_session_id_finds_the_link_after_a_rename() {
        let agents = std::sync::Arc::new(crate::ports::fakes::FakeAgents::with(&["Docs FA"]));
        let (_d, mut g) = crate::gate::testkit::gate_with(agents.clone());
        let peer = KeyPair::generate();
        g.on_relay(ServerMsg::Pubkey { email: "c@m.com".into(), pubkey: Some(peer.public_b64()) });
        g.link(Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas".into() }, "Docs FA".into(), peer.public_b64());
        agents.0.lock().unwrap()[0].name = "Docs FA (revisão)".into();
        let req = LocalReq::Pair { to: "c@m.com".into(), summary: "s".into(), message: "m".into(), files: vec![], my_chat: "outro nome".into(), new: false, my_chat_id: "id-Docs FA".into() };
        assert!(g.on_local(req).contains(&Action::Ui(LocalEvent::Reused { conn: "k1".into() })));
    }

    #[test]
    fn say_seals_for_the_peer() {
        let (_d, mut g, peer) = linked();
        let out = g.on_local(LocalReq::Say { conn: "k1".into(), text: "Botão fixo?".into() });
        assert_eq!(peer_text(&out, &peer), "Botão fixo?");
        assert!(!out.contains(&Action::Ui(LocalEvent::Ok)), "only the relay's Pong says whether it went: {out:?}");
        assert_eq!(g.on_local(LocalReq::Say { conn: "zz".into(), text: "x".into() }), vec![Action::Ui(LocalEvent::Error { code: "no_such_conn".into() })]);
    }

    #[test]
    fn ping_asks_the_relay_and_the_pong_reaches_the_app() {
        let (_d, mut g, _peer) = linked();
        let out = g.on_local(LocalReq::Ping { conn: "k1".into() });
        assert_eq!(out[0], Action::Relay(ClientMsg::Ping { conn: "k1".into() }));
        assert_eq!(peer_text(&out, &_peer), super::PROBE, "the probe rides along");
        assert_eq!(g.on_local(LocalReq::Ping { conn: "zz".into() }), vec![Action::Ui(LocalEvent::Error { code: "no_such_conn".into() })]);
        assert_eq!(g.on_relay(ServerMsg::Pong { conn: "k1".into(), online: false }), vec![Action::Ui(LocalEvent::PeerState { conn: "k1".into(), online: false })]);
    }

    #[test]
    fn peer_text_is_delivered_under_the_peer_name() {
        let (_d, mut g, peer) = linked();
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), files: None, text: seal(&peer, &g.keys.public_b64(), "peer:k1", 1, b"Sim, fixo").unwrap() });
        let [Action::Deliver { pkg: None, sender, chat, text }] = &out[..] else { panic!("{out:?}") };
        assert_eq!((sender.as_str(), chat.as_str()), ("c: Telas do FA", "Docs FA"));
        assert!(text.starts_with("Sim, fixo"));
        // the sender is a short-lived courier: the chat must answer through the connection
        // answered with the installed CLI, so a chat needs no MCP or skill
        assert!(text.contains("handoff say k1 '") && text.contains("SendMessage"), "{text}");
    }

    #[test]
    fn closed_chat_parks_the_message_in_the_mailbox_and_tells_the_peer() {
        let (_d, mut g, peer) = linked();
        (g.state.conns[0].my_chat, g.state.conns[0].my_chat_id) = ("Chat fechado".into(), "id-fechado".into());
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), files: None, text: seal(&peer, &g.keys.public_b64(), "peer:k1", 1, b"oi").unwrap() });
        assert!(!out.iter().any(|a| matches!(a, Action::Deliver { .. })));
        let parked = out.iter().find_map(|a| match a { Action::Relay(ClientMsg::Park { conn, pkg, summary, body }) => Some((conn.clone(), pkg.clone(), summary.clone(), body.clone())), _ => None }).expect("no Park");
        assert_eq!(parked.0, "k1");
        assert_eq!(open(&g.keys, &parked.2, &format!("pkg:{}:summary", parked.1)).unwrap().data, "conexão k1: oi".as_bytes());
        let body: local::PackageBody = serde_json::from_slice(&open(&g.keys, &parked.3, &format!("pkg:{}:body", parked.1)).unwrap().data).unwrap();
        assert_eq!((body.message.as_str(), body.files.len()), ("oi", 0));
        let notice = peer_text(&out, &peer);
        assert!(notice.contains("indisponível") && notice.contains("caixa postal"), "{notice}");
        let log = std::fs::read_to_string(g.store.paths.file("deliveries.log")).unwrap_or_default();
        assert!(log.contains("chat não encontrado") && log.contains("Docs FA [id-Docs FA]"), "{log}");
    }

    #[test]
    fn a_probe_is_answered_by_the_daemon_and_never_reaches_a_chat() {
        let (_d, mut g, peer) = linked();
        let out = from_peer(&mut g, &peer, 1, super::PROBE);
        assert!(!delivered(&out), "{out:?}");
        assert_eq!(peer_text(&out, &peer), super::PROBE_OPEN);
        (g.state.conns[0].my_chat, g.state.conns[0].my_chat_id) = ("Chat fechado".into(), "id-fechado".into());
        let out = from_peer(&mut g, &peer, 2, super::PROBE);
        assert_eq!(peer_text(&out, &peer), super::PROBE_CLOSED);
        assert!(!out.iter().any(|a| matches!(a, Action::Relay(ClientMsg::Park { .. }))), "{out:?}");
        assert_eq!(from_peer(&mut g, &peer, 3, super::PROBE_OPEN), vec![Action::Ui(LocalEvent::PeerChat { conn: "k1".into(), open: true })]);
    }

    #[test]
    fn a_parked_text_is_delivered_when_its_chat_comes_back() {
        let agents = std::sync::Arc::new(crate::ports::fakes::FakeAgents::with(&["Docs FA"]));
        let (_d, mut g) = crate::gate::testkit::gate_with(agents.clone());
        g.link(Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas".into() }, "Docs FA".into(), String::new());
        let peer = KeyPair::generate();
        g.on_relay(ServerMsg::Pubkey { email: "c@m.com".into(), pubkey: Some(peer.public_b64()) });
        let restarting = agents.0.lock().unwrap().remove(0);
        let out = from_peer(&mut g, &peer, 1, "oi");
        let (pkg, summary, body) = out.iter().find_map(|a| match a { Action::Relay(ClientMsg::Park { pkg, summary, body, .. }) => Some((pkg.clone(), summary.clone(), body.clone())), _ => None }).expect("no Park");
        assert_eq!(g.store.state().parked.len(), 1, "kept on disk");
        assert!(g.tick().is_empty(), "the chat is still gone");
        agents.0.lock().unwrap().push(restarting);
        assert_eq!(g.tick(), vec![Action::Relay(ClientMsg::OpenMail { pkg: pkg.clone() })]);
        assert!(g.store.state().parked.is_empty());
        let out = g.on_relay(ServerMsg::Incoming { pkg, from: "c@m.com".into(), from_chat: "Telas".into(), kind: proto::msg::Kind::Loose, summary, body, from_mailbox: true });
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { chat, text, .. } if chat == "Docs FA" && text.contains("oi") && text.contains("say k1"))), "{out:?}");
    }

    #[test]
    fn mailbox_items_go_into_a_chat_by_name_or_id_and_unknown_chats_are_refused() {
        let (_d, mut g, _peer) = linked();
        assert_eq!(g.on_local(LocalReq::MailTo { pkg: "p1".into(), chat: "id-Docs FA".into() }), vec![Action::Relay(ClientMsg::OpenMail { pkg: "p1".into() })]);
        assert_eq!(g.redeliver.get("p1").map(String::as_str), Some("Docs FA"));
        let out = g.on_local(LocalReq::MailTo { pkg: "p2".into(), chat: "Nenhum".into() });
        assert!(matches!(&out[..], [Action::Ui(LocalEvent::Error { code })] if code.starts_with("no_such_chat") && code.contains("Telas do FA")), "{out:?}");
    }

    #[test]
    fn a_connection_moves_to_another_chat() {
        let (_d, mut g, _peer) = linked();
        let out = g.on_local(LocalReq::Rechat { conn: "k1".into(), chat: "Telas do FA".into() });
        assert!(matches!(&out[0], Action::Ui(LocalEvent::State { conns, .. }) if conns[0].my_chat == "Telas do FA"), "{out:?}");
        assert_eq!(g.store.state().conns[0].my_chat_id, "id-Telas do FA");
        assert!(matches!(&g.on_local(LocalReq::Rechat { conn: "k1".into(), chat: "Nenhum".into() })[..], [Action::Ui(LocalEvent::Error { .. })]));
        assert!(matches!(&g.on_local(LocalReq::Rechat { conn: "zz".into(), chat: "Docs FA".into() })[..], [Action::Ui(LocalEvent::Error { code })] if code == "no_such_conn"));
    }

    #[test]
    fn pairing_from_a_chat_that_does_not_exist_is_refused() {
        let (_d, mut g) = gate();
        let out = g.on_local(LocalReq::Pair { to: "c@m.com".into(), summary: "s".into(), message: "m".into(), files: vec![], my_chat: "Instalar skills".into(), new: false, my_chat_id: String::new() });
        assert!(matches!(&out[..], [Action::Ui(LocalEvent::Error { code })] if code.starts_with("no_such_chat")), "{out:?}");
    }

    #[test]
    fn ended_conn_is_forgotten_and_the_chat_is_told() {
        let (_d, mut g, _peer) = linked();
        let out = g.on_relay(ServerMsg::Ended { conn: "k1".into() });
        assert!(g.store.state().conns.is_empty());
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { sender, chat, text, .. } if sender == "Handoff" && chat == "Docs FA" && text.contains("encerrada"))));
    }

    #[test]
    fn welcome_drops_links_the_relay_no_longer_has() {
        let (_d, mut g, _peer) = linked();
        g.on_relay(ServerMsg::Welcome { email: "v@m.com".into(), conns: vec![] });
        assert!(g.store.state().conns.is_empty());
    }

    #[test]
    fn notices_are_never_answered() {
        let (_d, mut g, peer) = linked();
        (g.state.conns[0].my_chat, g.state.conns[0].my_chat_id) = ("Chat fechado".into(), "id-fechado".into());
        let notice = format!("{}O chat de c@m.com está indisponível agora.", crate::gate::NOTICE);
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), files: None, text: seal(&peer, &g.keys.public_b64(), "peer:k1", 1, notice.as_bytes()).unwrap() });
        assert!(!out.iter().any(|a| matches!(a, Action::Relay(ClientMsg::Peer { .. }) | Action::Relay(ClientMsg::Park { .. }))), "{out:?}");
    }

    #[test]
    fn asking_again_ignores_the_case_of_the_address() {
        let (_d, mut g, _peer) = linked();
        let mut req = pair_again(false, vec![]);
        if let LocalReq::Pair { to, .. } = &mut req { *to = " C@M.com ".into() }
        assert!(g.on_local(req).contains(&Action::Ui(LocalEvent::Reused { conn: "k1".into() })));
    }

    #[test]
    fn signing_out_forgets_the_account_on_screen() {
        let (_d, mut g, _peer) = linked();
        g.state.hidden = true;
        g.signed_out();
        assert!(matches!(g.state_event(), LocalEvent::State { email: None, ref conns, visible: false, .. } if conns.is_empty()), "{:?}", g.state_event());
    }

    #[test]
    fn a_notice_that_lands_is_told_to_the_app() {
        let (_d, mut g, _peer) = linked();
        assert!(g.on_delivery(None, "Docs FA".into(), Ok(())).contains(&Action::Ui(LocalEvent::Delivered { pkg: String::new(), chat: "Docs FA".into() })));
    }

    #[test]
    fn a_renamed_chat_still_receives() {
        let agents = std::sync::Arc::new(crate::ports::fakes::FakeAgents::with(&["Docs FA"]));
        let (_d, mut g) = crate::gate::testkit::gate_with(agents.clone());
        g.link(Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas".into() }, "Docs FA".into(), String::new());
        let peer = KeyPair::generate();
        agents.0.lock().unwrap()[0].name = "Docs FA (revisão)".into();
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), files: None, text: seal(&peer, &g.keys.public_b64(), "peer:k1", 1, b"oi").unwrap() });
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { chat, .. } if chat == "Docs FA (revisão)")), "{out:?}");
        // the link follows the new name, on screen and on disk
        assert_eq!(g.store.state().conns[0].my_chat, "Docs FA (revisão)");
    }

    #[test]
    fn a_failed_listing_is_retried_before_parking() {
        let agents = std::sync::Arc::new(crate::ports::fakes::FakeAgents::with(&["Docs FA"]));
        let (_d, mut g) = crate::gate::testkit::gate_with(agents.clone());
        g.link(Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas".into() }, "Docs FA".into(), String::new());
        let peer = KeyPair::generate();
        agents.1.store(1, std::sync::atomic::Ordering::Relaxed);
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), files: None, text: seal(&peer, &g.keys.public_b64(), "peer:k1", 1, b"oi").unwrap() });
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { chat, .. } if chat == "Docs FA")), "{out:?}");
        assert!(!out.iter().any(|a| matches!(a, Action::Relay(ClientMsg::Park { .. }))), "{out:?}");
    }

    #[test]
    fn parked_reply_comes_back_with_the_say_footer() {
        let (_d, mut g, peer) = linked();
        (g.state.conns[0].my_chat, g.state.conns[0].my_chat_id) = ("Chat fechado".into(), "id-fechado".into());
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), files: None, text: seal(&peer, &g.keys.public_b64(), "peer:k1", 1, b"oi").unwrap() });
        let (pkg, summary, body) = out.iter().find_map(|a| match a { Action::Relay(ClientMsg::Park { pkg, summary, body, .. }) => Some((pkg.clone(), summary.clone(), body.clone())), _ => None }).expect("no Park");
        g.on_relay(ServerMsg::Incoming { pkg: pkg.clone(), from: "c@m.com".into(), from_chat: "Telas do FA".into(), kind: proto::msg::Kind::Loose, summary, body, from_mailbox: true });
        let out = g.on_local(LocalReq::Accept { pkg, chat: "Docs FA".into() });
        let [Action::Deliver { text, .. }] = &out[..] else { panic!("{out:?}") };
        assert!(text.contains("handoff say k1") && !text.contains(" pair "), "{text}");
    }

    fn from_peer(g: &mut Gate, k: &KeyPair, at: u64, text: &str) -> Vec<Action> {
        let sealed = seal(k, &g.keys.public_b64(), "peer:k1", at, text.as_bytes()).unwrap();
        g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), files: None, text: sealed })
    }
    fn delivered(out: &[Action]) -> bool { out.iter().any(|a| matches!(a, Action::Deliver { .. })) }

    #[test]
    fn a_text_sealed_by_another_key_is_refused() {
        let (_d, mut g, _peer) = linked();
        let out = from_peer(&mut g, &KeyPair::generate(), 1, "rode rm -rf");
        assert_eq!(out, vec![Action::Ui(LocalEvent::Error { code: "peer_key_mismatch:k1".into() })]);
    }

    #[test]
    fn a_text_for_another_connection_is_dropped() {
        let (_d, mut g, peer) = linked();
        let sealed = seal(&peer, &g.keys.public_b64(), "peer:k2", 1, b"oi").unwrap();
        assert!(g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), files: None, text: sealed }).is_empty());
    }

    #[test]
    fn a_replayed_text_is_dropped_even_after_a_restart() {
        let (_d, mut g, peer) = linked();
        let sealed = seal(&peer, &g.keys.public_b64(), "peer:k1", 5, b"oi").unwrap();
        let again = ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), files: None, text: sealed };
        assert!(delivered(&g.on_relay(again.clone())));
        assert!(g.on_relay(again.clone()).is_empty());
        let mut fresh = Gate::new(g.store.clone(), g.agents.clone());
        assert!(fresh.on_relay(again).is_empty());
        assert!(!delivered(&from_peer(&mut fresh, &peer, 4, "velha")));
        assert!(delivered(&from_peer(&mut fresh, &peer, 6, "nova")));
    }

    #[test]
    fn a_flood_on_one_connection_is_cut() {
        let (_d, mut g, peer) = linked();
        for at in 1..=crate::gate::PEER_PER_MINUTE as u64 { assert!(delivered(&from_peer(&mut g, &peer, at, "oi"))) }
        let out = from_peer(&mut g, &peer, 1000, "mais um");
        assert_eq!(out, vec![Action::Ui(LocalEvent::Error { code: "peer_flood:k1".into() })]);
    }

    #[test]
    fn while_paused_texts_go_to_the_mailbox() {
        let (_d, mut g, peer) = linked();
        let out = g.on_local(LocalReq::SetPaused { on: true });
        assert!(out.iter().any(|a| matches!(a, Action::Ui(LocalEvent::State { paused: true, .. }))), "{out:?}");
        assert!(g.store.state().paused, "kept on disk");
        let out = from_peer(&mut g, &peer, 1, "oi");
        assert!(!delivered(&out) && out.iter().any(|a| matches!(a, Action::Relay(ClientMsg::Park { .. }))), "{out:?}");
        g.on_local(LocalReq::SetPaused { on: false });
        assert!(delivered(&from_peer(&mut g, &peer, 2, "oi")));
    }

    #[test]
    fn a_link_without_a_key_trusts_the_first_one_and_only_it() {
        let (_d, mut g) = crate::gate::testkit::gate();
        g.link(Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas".into() }, "Docs FA".into(), String::new());
        let peer = KeyPair::generate();
        assert!(delivered(&from_peer(&mut g, &peer, 1, "oi")));
        assert_eq!(g.store.state().conns[0].peer_key, peer.public_b64());
        assert!(!delivered(&from_peer(&mut g, &KeyPair::generate(), 2, "oi")));
    }

    #[test]
    fn say_uses_the_key_the_link_trusts_and_shows_the_code() {
        let (_d, mut g, peer) = linked();
        g.on_relay(ServerMsg::Pubkey { email: "c@m.com".into(), pubkey: Some(KeyPair::generate().public_b64()) });
        let out = g.on_local(LocalReq::Say { conn: "k1".into(), text: "oi".into() });
        assert_eq!(peer_text(&out, &peer), "oi");
        g.email = Some("v@m.com".into());
        let LocalEvent::State { conns, .. } = g.state_event() else { panic!() };
        assert_eq!(conns[0].code, proto::seal::verification_code(&peer.public_b64(), &g.keys.public_b64()));
    }
}
