//! Text between linked chats, a closed chat answering "unavailable", ending, and reconciling on Welcome.
use std::collections::HashSet;

use local::{LocalEvent, PackageBody};
use proto::msg::{ClientMsg, Conn};
use proto::seal::{Sealed, open, seal};

use super::{Action, Gate};
use crate::paths::sender_name;

pub(crate) const PARKED: &str = "conexão ";
const LIST_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

impl Gate {
    fn link_of(&self, conn: &str) -> Option<crate::store::ConnLink> { self.state.conns.iter().find(|l| l.conn.id == conn).cloned() }

    /// The connection `my_chat` already has with `to`, if any.
    pub(crate) fn open_link(&self, to: &str, my_chat: &str) -> Option<String> {
        let to = proto::email::normalize_email(to)?;
        self.state.conns.iter().find(|l| l.my_chat == my_chat && *self.peer_of(&l.conn).0 == to).map(|l| l.conn.id.clone())
    }

    /// A pairing request to someone this chat already talks to: the message goes through the open
    /// connection, and the chat learns why (and how to ask for a new one).
    pub(crate) fn reuse(&mut self, conn: String, my_chat: String, message: String) -> Vec<Action> {
        let peer = self.link_of(&conn).map(|l| self.peer_of(&l.conn));
        let mut out = self.say(conn.clone(), message);
        out.push(Action::Ui(LocalEvent::Reused { conn: conn.clone() }));
        if let Some((email, chat)) = peer {
            out.push(Action::Deliver { pkg: None, sender: "Handoff".into(), chat: my_chat, text: format!("Você já está conectado com {email} ({chat}): a mensagem foi pela conexão {conn}. Para abrir outra, peça de novo com --nova.{}", super::AUTO_FOOTER) });
        }
        out
    }

    fn peer_of(&self, c: &Conn) -> (String, String) {
        let me = self.email.clone().unwrap_or_default();
        if c.a == me { (c.b.clone(), c.b_chat.clone()) } else { (c.a.clone(), c.a_chat.clone()) }
    }

    /// Asks the relay whether the other side of `conn` is online; its `Pong` reaches the app as `PeerState`.
    pub(crate) fn ping(&self, conn: String) -> Vec<Action> {
        match self.link_of(&conn) {
            Some(_) => vec![Action::Relay(ClientMsg::Ping { conn })],
            None => vec![Action::Ui(LocalEvent::Error { code: "no_such_conn".into() })],
        }
    }

    /// Seals for the peer and sends; asks for the peer's key first when we don't have it. The relay's `Pong`
    /// tells the app whether the text went.
    pub(crate) fn say(&mut self, conn: String, text: String) -> Vec<Action> {
        let Some(link) = self.link_of(&conn) else { return vec![Action::Ui(LocalEvent::Error { code: "no_such_conn".into() })] };
        let (peer, _) = self.peer_of(&link.conn);
        let Some(k) = self.pubkeys.get(&peer).cloned() else {
            let first = !self.waiting_say.contains_key(&peer);
            self.waiting_say.entry(peer.clone()).or_default().push((conn, text));
            return if first { vec![Action::Relay(ClientMsg::PubkeyOf { email: peer })] } else { vec![] };
        };
        match seal(&k, text.as_bytes()) {
            Ok(text) => vec![Action::Relay(ClientMsg::Peer { conn, text })],
            Err(_) => vec![Action::Ui(LocalEvent::Error { code: "bad_recipient_key".into() })],
        }
    }

    /// Asks the relay to file `text` from `conn` in this account's own mailbox: a loose package with
    /// no files, summary `conexão <conn>: ` plus the first 80 characters of `text`, summary and body sealed
    /// with this account's own key. Returns no action when sealing fails.
    fn park(&self, conn: String, text: &str) -> Vec<Action> {
        let mine = self.keys.public_b64();
        let summary = format!("{PARKED}{conn}: {}", text.chars().take(80).collect::<String>());
        let body = serde_json::to_vec(&PackageBody { message: text.into(), files: vec![] }).unwrap_or_default();
        match (seal(&mine, summary.as_bytes()), seal(&mine, &body)) {
            (Ok(summary), Ok(body)) => vec![Action::Relay(ClientMsg::Park { conn, pkg: uuid::Uuid::new_v4().to_string(), summary, body })],
            _ => vec![],
        }
    }

    pub(crate) fn peer_in(&mut self, conn: String, from: String, text: &Sealed) -> Vec<Action> {
        let Some(link) = self.link_of(&conn) else { return vec![] };
        let Some(text) = open(&self.keys, text).ok().and_then(|b| String::from_utf8(b).ok()) else { return vec![] };
        let chats = self.agents.list().or_else(|| { std::thread::sleep(LIST_RETRY); self.agents.list() });
        let Some(my_chat) = chats.as_deref().and_then(|c| self.chat_in(&conn, c)) else {
            let seen = chats.map_or("a lista de chats falhou duas vezes".into(), |c| c.iter().map(|c| format!("{} [{}]", c.name, c.session_id)).collect::<Vec<_>>().join(" | "));
            crate::runtime::log_delivery(&self.store, &link.my_chat, &format!("chat não encontrado (id {:?}); chats vistos: {seen}", link.my_chat_id));
            if text.starts_with(super::NOTICE) { return vec![]; }
            let me = self.email.clone().unwrap_or_default();
            let mut out = self.park(conn.clone(), &text);
            out.extend(self.say(conn, format!("{}O chat \"{}\" de {me} está indisponível agora: a mensagem ficou na caixa postal e é lida quando o chat voltar.", super::NOTICE, link.my_chat)));
            return out;
        };
        let (_, peer_chat) = self.peer_of(&link.conn);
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
        g.link(Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas do FA".into() }, "Docs FA".into());
        (d, g, peer)
    }
    fn peer_text(out: &[Action], k: &KeyPair) -> String {
        out.iter().find_map(|a| match a { Action::Relay(ClientMsg::Peer { text, .. }) => Some(String::from_utf8(open(k, text).unwrap()).unwrap()), _ => None }).expect("no Peer")
    }

    fn pair_again(new: bool, files: Vec<String>) -> LocalReq {
        LocalReq::Pair { to: "c@m.com".into(), summary: "de novo".into(), message: "Botão fixo?".into(), files, my_chat: "Docs FA".into(), new }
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
    fn a_new_connection_only_when_asked_or_with_files() {
        let (_d, mut g, _peer) = linked();
        assert!(!g.on_local(pair_again(true, vec![])).iter().any(|a| matches!(a, Action::Ui(LocalEvent::Reused { .. }))));
        assert!(!g.on_local(pair_again(false, vec!["/x/a.png".into()])).iter().any(|a| matches!(a, Action::Ui(LocalEvent::Reused { .. }))));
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
        assert_eq!(g.on_local(LocalReq::Ping { conn: "k1".into() }), vec![Action::Relay(ClientMsg::Ping { conn: "k1".into() })]);
        assert_eq!(g.on_local(LocalReq::Ping { conn: "zz".into() }), vec![Action::Ui(LocalEvent::Error { code: "no_such_conn".into() })]);
        assert_eq!(g.on_relay(ServerMsg::Pong { conn: "k1".into(), online: false }), vec![Action::Ui(LocalEvent::PeerState { conn: "k1".into(), online: false })]);
    }

    #[test]
    fn peer_text_is_delivered_under_the_peer_name() {
        let (_d, mut g, _peer) = linked();
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), text: seal(&g.keys.public_b64(), b"Sim, fixo").unwrap() });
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
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), text: seal(&g.keys.public_b64(), b"oi").unwrap() });
        assert!(!out.iter().any(|a| matches!(a, Action::Deliver { .. })));
        let parked = out.iter().find_map(|a| match a { Action::Relay(ClientMsg::Park { conn, summary, body, .. }) => Some((conn.clone(), summary.clone(), body.clone())), _ => None }).expect("no Park");
        assert_eq!(parked.0, "k1");
        assert_eq!(open(&g.keys, &parked.1).unwrap(), "conexão k1: oi".as_bytes());
        let body: local::PackageBody = serde_json::from_slice(&open(&g.keys, &parked.2).unwrap()).unwrap();
        assert_eq!((body.message.as_str(), body.files.len()), ("oi", 0));
        let notice = peer_text(&out, &peer);
        assert!(notice.contains("indisponível") && notice.contains("caixa postal"), "{notice}");
        let log = std::fs::read_to_string(g.store.paths.file("deliveries.log")).unwrap_or_default();
        assert!(log.contains("chat não encontrado") && log.contains("Docs FA [id-Docs FA]"), "{log}");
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
        let (_d, mut g, _peer) = linked();
        (g.state.conns[0].my_chat, g.state.conns[0].my_chat_id) = ("Chat fechado".into(), "id-fechado".into());
        let notice = format!("{}O chat de c@m.com está indisponível agora.", crate::gate::NOTICE);
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), text: seal(&g.keys.public_b64(), notice.as_bytes()).unwrap() });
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
        g.link(Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas".into() }, "Docs FA".into());
        agents.0.lock().unwrap()[0].name = "Docs FA (revisão)".into();
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), text: seal(&g.keys.public_b64(), b"oi").unwrap() });
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { chat, .. } if chat == "Docs FA (revisão)")), "{out:?}");
        // the link follows the new name, on screen and on disk
        assert_eq!(g.store.state().conns[0].my_chat, "Docs FA (revisão)");
    }

    #[test]
    fn a_failed_listing_is_retried_before_parking() {
        let agents = std::sync::Arc::new(crate::ports::fakes::FakeAgents::with(&["Docs FA"]));
        let (_d, mut g) = crate::gate::testkit::gate_with(agents.clone());
        g.link(Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas".into() }, "Docs FA".into());
        agents.1.store(1, std::sync::atomic::Ordering::Relaxed);
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), text: seal(&g.keys.public_b64(), b"oi").unwrap() });
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { chat, .. } if chat == "Docs FA")), "{out:?}");
        assert!(!out.iter().any(|a| matches!(a, Action::Relay(ClientMsg::Park { .. }))), "{out:?}");
    }

    #[test]
    fn parked_reply_comes_back_with_the_say_footer() {
        let (_d, mut g, _peer) = linked();
        (g.state.conns[0].my_chat, g.state.conns[0].my_chat_id) = ("Chat fechado".into(), "id-fechado".into());
        let out = g.on_relay(ServerMsg::Peer { conn: "k1".into(), from: "c@m.com".into(), text: seal(&g.keys.public_b64(), b"oi").unwrap() });
        let (pkg, summary, body) = out.iter().find_map(|a| match a { Action::Relay(ClientMsg::Park { pkg, summary, body, .. }) => Some((pkg.clone(), summary.clone(), body.clone())), _ => None }).expect("no Park");
        g.on_relay(ServerMsg::Incoming { pkg: pkg.clone(), from: "c@m.com".into(), from_chat: "Telas do FA".into(), kind: proto::msg::Kind::Loose, summary, body, from_mailbox: true });
        let out = g.on_local(LocalReq::Accept { pkg, chat: "Docs FA".into() });
        let [Action::Deliver { text, .. }] = &out[..] else { panic!("{out:?}") };
        assert!(text.contains("handoff say k1") && !text.contains(" pair "), "{text}");
    }
}
