//! Packages that arrive: open, save, acknowledge; accept into a chat; the mailbox; "take the package".
use std::path::PathBuf;

use local::{LocalEvent, MailView, PackageBody};
use proto::msg::{ClientMsg, Conn, Kind, MailItem, Stage};
use proto::seal::{Sealed, open};

use super::{Action, Gate};
use crate::paths::{sender_name, write_package};
use crate::store::ConnLink;

pub(crate) struct Received { pub from: String, pub from_chat: String, pub kind: Kind, pub summary: String, pub message: String, pub paths: Vec<PathBuf>, pub key: String }

impl Gate {
    /// The summary of package `pkg` and the key that sealed it; `None` when it does not open as that package's summary.
    fn open_summary(&self, pkg: &str, s: &Sealed) -> Option<(String, String)> {
        let o = open(&self.keys, s, &super::pkg_ctx(pkg, "summary")).ok()?;
        Some((String::from_utf8(o.data).ok()?, o.from))
    }

    /// A package from the relay: opened, saved under the inbox and listed for the app. A package already delivered
    /// is ignored; one whose summary and body do not open as this package's, or were sealed by different keys, is
    /// refused with `unreadable_package`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn incoming(&mut self, pkg: String, from: String, from_chat: String, kind: Kind, summary: &Sealed, body: &Sealed, from_mailbox: bool) -> Vec<Action> {
        if self.state.delivered.contains(&pkg) { return vec![] }
        let body = open(&self.keys, body, &super::pkg_ctx(&pkg, "body")).ok();
        let opened = self.open_summary(&pkg, summary).zip(body)
            .filter(|((_, k), b)| *k == b.from)
            .and_then(|((s, k), b)| Some((s, k, serde_json::from_slice::<PackageBody>(&b.data).ok()?)));
        let Some((summary, key, body)) = opened else { return vec![Action::Ui(LocalEvent::Error { code: "unreadable_package".into() })] };
        let paths = match write_package(&self.store.paths, &pkg, &body) {
            Ok(p) => p,
            Err(e) => return vec![Action::Ui(LocalEvent::Error { code: format!("inbox_write:{e}") })],
        };
        let mut out = vec![];
        if kind == Kind::Pairing && !from_mailbox { out.push(Action::Relay(ClientMsg::Receipt { pkg: pkg.clone(), stage: Stage::Delivered })); }
        out.push(Action::Ui(LocalEvent::Incoming { pkg: pkg.clone(), from: from.clone(), from_chat: from_chat.clone(), kind, summary: summary.clone(), files: paths.len(), from_mailbox }));
        self.order.retain(|p| p != &pkg);
        self.order.push(pkg.clone());
        self.received.insert(pkg, Received { from, from_chat, kind, summary, message: body.message, paths, key });
        out
    }

    pub(crate) fn accept(&mut self, pkg: String, chat: String) -> Vec<Action> {
        let Some(r) = self.received.get(&pkg) else { return vec![Action::Ui(LocalEvent::Error { code: "no_such_package".into() })] };
        match r.kind {
            Kind::Pairing => { self.accepted.insert(pkg.clone(), chat.clone()); vec![Action::Relay(ClientMsg::Accept { pkg, chat })] }
            Kind::Loose => self.deliver_received(&pkg, &chat, None),
        }
    }

    /// Keeps `conn` under `my_chat`, trusting only `peer_key` for the other side's texts.
    pub(crate) fn link(&mut self, conn: Conn, my_chat: String, peer_key: String) {
        self.state.conns.retain(|l| l.conn.id != conn.id);
        let my_chat_id = self.agents.list().unwrap_or_default().into_iter().find(|c| c.name == my_chat).map(|c| c.session_id).unwrap_or_default();
        self.state.conns.push(ConnLink { conn, my_chat, my_chat_id, peer_key, last_at: 0 });
        self.store.set_state(&self.state);
    }

    /// The open connection a package parked from a closed chat belongs to, read from its `summary`
    /// (`conexão <id>: …`); `None` for any other summary or once that connection has ended.
    fn parked_conn(&self, summary: &str) -> Option<String> {
        let id = summary.strip_prefix(super::talk::PARKED)?.split_once(": ")?.0;
        self.state.conns.iter().any(|l| l.conn.id == id).then(|| id.to_string())
    }

    /// The first message a chat gets for a package: what it is, the files, and how to answer: through `conn`,
    /// or the connection a parked message came from while it is open, else by asking for a new one.
    pub(crate) fn deliver_received(&mut self, pkg: &str, chat: &str, conn: Option<&Conn>) -> Vec<Action> {
        let Some(r) = self.received.get(pkg) else { return vec![] };
        let mut text = format!("Pacote de {} ({}): {}", r.from, r.from_chat, r.summary);
        if !r.message.is_empty() { text.push_str(&format!("\n\n{}", r.message)); }
        if !r.paths.is_empty() {
            text.push_str("\n\nArquivos:");
            for p in &r.paths { text.push_str(&format!("\n- {}", p.display())); }
        }
        match conn.map(|c| c.id.clone()).or_else(|| self.parked_conn(&r.summary)) {
            Some(id) => text.push_str(&super::reply_footer(&r.from, &id)),
            None => text.push_str(&super::loose_footer(&r.from, chat)),
        }
        vec![Action::Deliver { pkg: Some(pkg.into()), sender: sender_name(&r.from, &r.from_chat), chat: chat.into(), text }]
    }

    pub(crate) fn mailbox_list(&mut self, items: Vec<MailItem>) -> Vec<Action> {
        self.mailbox = items.len();
        let items = items.into_iter().map(|m| MailView {
            summary: self.open_summary(&m.pkg, &m.summary).map(|(s, _)| s).unwrap_or_default(), pkg: m.pkg, from: m.from, from_chat: m.from_chat, kind: m.kind, at_ms: m.at_ms,
        }).collect();
        vec![Action::Ui(LocalEvent::Mailbox { items })]
    }

    pub(crate) fn take(&mut self, from: Option<String>) -> Vec<Action> {
        let pick = self.order.iter().rev()
            .find(|p| !self.state.delivered.contains(p) && from.as_ref().is_none_or(|f| self.received.get(*p).is_some_and(|r| &r.from == f)))
            .cloned();
        let Some(pkg) = pick else { return vec![Action::Ui(LocalEvent::Error { code: "nothing_to_take".into() })] };
        self.taken(pkg)
    }

    /// Hands received package `pkg` to the asking terminal (sender, summary, message, saved files) and marks it
    /// delivered, so no chat gets it afterwards.
    pub(crate) fn taken(&mut self, pkg: String) -> Vec<Action> {
        let r = &self.received[&pkg];
        let ev = LocalEvent::Taken { pkg: pkg.clone(), from: r.from.clone(), summary: r.summary.clone(), message: r.message.clone(), paths: r.paths.iter().map(|p| p.display().to_string()).collect() };
        self.state.delivered.push(pkg);
        self.store.set_state(&self.state);
        vec![Action::Ui(ev)]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    use local::{FileBlob, LocalEvent, LocalReq, PackageBody};
    use proto::msg::{ClientMsg, Conn, Kind, PairState, ServerMsg, Stage};
    use proto::seal::{Sealed, seal};

    use crate::gate::testkit::gate;
    use crate::gate::{Action, Gate};

    fn incoming(g: &Gate, pkg: &str, kind: Kind) -> ServerMsg {
        let (k, from) = (g.keys.public_b64(), proto::seal::KeyPair::generate());
        let body = PackageBody { message: "oi".into(), files: vec![FileBlob { name: "tela.png".into(), data_b64: B64.encode([1u8, 2, 3]) }] };
        ServerMsg::Incoming { pkg: pkg.into(), from: "c@m.com".into(), from_chat: "Telas do FA".into(), kind,
            summary: seal(&from, &k, &format!("pkg:{pkg}:summary"), 1, b"Vamos colaborar").unwrap(),
            body: seal(&from, &k, &format!("pkg:{pkg}:body"), 1, &serde_json::to_vec(&body).unwrap()).unwrap(), from_mailbox: false }
    }
    fn conn() -> Conn { Conn { id: "k1".into(), a: "c@m.com".into(), a_chat: "Telas do FA".into(), b: "v@m.com".into(), b_chat: "Docs FA".into() } }

    #[test]
    fn incoming_pairing_is_opened_saved_and_acknowledged() {
        let (_d, mut g) = gate();
        let out = g.on_relay(incoming(&g, "p1", Kind::Pairing));
        assert!(out.contains(&Action::Relay(ClientMsg::Receipt { pkg: "p1".into(), stage: Stage::Delivered })));
        assert!(out.iter().any(|a| matches!(a, Action::Ui(LocalEvent::Incoming { files: 1, summary, .. }) if summary == "Vamos colaborar")));
        assert_eq!(std::fs::read(g.store.paths.inbox("p1").join("tela.png")).unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn unreadable_package_is_reported_and_dropped() {
        let (_d, mut g) = gate();
        let out = g.on_relay(ServerMsg::Incoming { pkg: "p1".into(), from: "c@m.com".into(), from_chat: "x".into(), kind: Kind::Loose,
            summary: Sealed("bad".into()), body: Sealed("bad".into()), from_mailbox: false });
        assert_eq!(out, vec![Action::Ui(LocalEvent::Error { code: "unreadable_package".into() })]);
    }

    #[test]
    fn accepting_a_pairing_delivers_after_paired() {
        let (_d, mut g) = gate();
        g.on_relay(incoming(&g, "p1", Kind::Pairing));
        assert_eq!(g.on_local(LocalReq::Accept { pkg: "p1".into(), chat: "Docs FA".into() }), vec![Action::Relay(ClientMsg::Accept { pkg: "p1".into(), chat: "Docs FA".into() })]);
        let out = g.on_relay(ServerMsg::Pairing { pkg: "p1".into(), state: PairState::Paired { conn: conn() } });
        let ok = out.iter().any(|a| matches!(a, Action::Deliver { sender, chat, text, .. } if sender == "c: Telas do FA" && chat == "Docs FA" && text.contains("say k1 ") && text.contains("tela.png")));
        assert!(ok, "{out:?}");
        assert_eq!(g.store.state().conns[0].my_chat, "Docs FA");
    }

    #[test]
    fn asking_side_records_the_link_when_paired() {
        let (_d, mut g) = gate();
        g.origin.insert("p9".into(), ("Docs FA".into(), "c@m.com".into()));
        let mine = Conn { id: "k9".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas do FA".into() };
        g.on_relay(ServerMsg::Pairing { pkg: "p9".into(), state: PairState::Paired { conn: mine } });
        assert_eq!(g.store.state().conns[0].conn.id, "k9");
    }

    #[test]
    fn accepting_a_loose_package_delivers_now() {
        let (_d, mut g) = gate();
        g.on_relay(incoming(&g, "p1", Kind::Loose));
        let out = g.on_local(LocalReq::Accept { pkg: "p1".into(), chat: "Docs FA".into() });
        assert!(matches!(&out[..], [Action::Deliver { pkg: Some(p), chat, .. }] if p == "p1" && chat == "Docs FA"));
    }

    #[test]
    fn failed_delivery_keeps_the_files_and_tells_the_ui() {
        let (_d, mut g) = gate();
        g.on_relay(incoming(&g, "p1", Kind::Loose));
        let out = g.on_delivery(Some("p1".into()), "Docs FA".into(), Err("timeout".into()));
        assert_eq!(out, vec![Action::Ui(LocalEvent::DeliveryFailed { pkg: "p1".into(), reason: "timeout".into() })]);
        assert!(g.store.paths.inbox("p1").join("tela.png").exists());
        let _ = Ordering::Relaxed;
    }

    #[test]
    fn take_returns_the_latest_undelivered_package() {
        let (_d, mut g) = gate();
        g.on_relay(incoming(&g, "p1", Kind::Loose));
        g.on_relay(incoming(&g, "p2", Kind::Loose));
        let out = g.on_local(LocalReq::Take { from: None, my_chat: "Docs FA".into() });
        assert!(matches!(&out[..], [Action::Ui(LocalEvent::Taken { pkg, paths, .. })] if pkg == "p2" && paths.len() == 1));
        let out = g.on_local(LocalReq::Take { from: Some("c@m.com".into()), my_chat: "Docs FA".into() });
        assert!(matches!(&out[..], [Action::Ui(LocalEvent::Taken { pkg, .. })] if pkg == "p1"));
        assert_eq!(g.on_local(LocalReq::Take { from: None, my_chat: "x".into() }), vec![Action::Ui(LocalEvent::Error { code: "nothing_to_take".into() })]);
    }

    #[test]
    fn failed_peer_delivery_is_reported_too() {
        let (_d, mut g) = gate();
        let out = g.on_delivery(None, "Docs FA".into(), Err("boom".into()));
        assert_eq!(out, vec![Action::Ui(LocalEvent::DeliveryFailed { pkg: String::new(), reason: "Docs FA: boom".into() })]);
    }

    #[test]
    fn a_loose_package_says_how_to_answer() {
        let (_d, mut g) = gate();
        g.on_relay(incoming(&g, "p1", Kind::Loose));
        let out = g.on_local(LocalReq::Accept { pkg: "p1".into(), chat: "Docs FA".into() });
        let [Action::Deliver { text, .. }] = &out[..] else { panic!("{out:?}") };
        assert!(text.contains("handoff pair c@m.com '") && text.contains("--chat 'Docs FA'"), "{text}");
    }
}
