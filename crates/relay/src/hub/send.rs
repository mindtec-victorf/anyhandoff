//! Key lookup, loose sends and the mailbox.
use proto::msg::{Kind, MailItem, ServerMsg, Status};
use proto::seal::Sealed;
use proto::timing::MAX_SEALED_BYTES;

use super::{Hub, Out, SessionId, err};

/// A mailbox holds at most this many items and this many sealed bytes.
pub(crate) const MAX_MAILBOX_ITEMS: usize = 50;
pub(crate) const MAX_MAILBOX_BYTES: usize = 2 * MAX_SEALED_BYTES;

/// A `Send` as the hub sees it, after the session told us who sent it.
pub(crate) struct Package { pub pkg: String, pub from: String, pub to: String, pub kind: Kind, pub from_chat: String, pub summary: Sealed, pub body: Sealed }

impl Package {
    pub fn incoming(&self, from_mailbox: bool) -> ServerMsg {
        ServerMsg::Incoming { pkg: self.pkg.clone(), from: self.from.clone(), from_chat: self.from_chat.clone(), kind: self.kind, summary: self.summary.clone(), body: self.body.clone(), from_mailbox }
    }
    pub fn mail(&self, now: u64) -> MailItem {
        MailItem { pkg: self.pkg.clone(), from: self.from.clone(), from_chat: self.from_chat.clone(), kind: self.kind, summary: self.summary.clone(), body: self.body.clone(), at_ms: now }
    }
}

impl Hub {
    pub(crate) fn pubkey_of(&self, sid: SessionId, email: &str) -> Vec<Out> {
        vec![Out::To(sid, ServerMsg::Pubkey { email: email.into(), pubkey: self.store.pubkey(email) })]
    }

    /// Checks shared by every send; then loose sends deliver or go to the mailbox, pairing goes to the judge.
    pub(crate) fn send(&mut self, now: u64, sid: SessionId, p: Package) -> Vec<Out> {
        if p.summary.0.len() + p.body.0.len() > MAX_SEALED_BYTES { return vec![err(sid, "too_large")]; }
        if self.store.pubkey(&p.to).is_none() { return vec![err(sid, "unknown_recipient")]; }
        // ids are chosen by clients; a live one must never be overwritten by someone else's send
        if self.pending.contains_key(&p.pkg) || self.failed.contains_key(&p.pkg) || self.opened.contains_key(&p.pkg) {
            return vec![err(sid, "dup_pkg")];
        }
        match p.kind {
            Kind::Pairing => self.start_pairing(now, sid, p),
            Kind::Loose => {
                let bytes = p.summary.0.len() + p.body.0.len();
                let (from, to) = (p.from.clone(), p.to.clone());
                let out = match self.live_target(now, &p.to) {
                    Some(to_sid) => vec![Out::To(to_sid, p.incoming(false)), Out::To(sid, ServerMsg::Sent { pkg: p.pkg, to_mailbox: false })],
                    None if !self.mailbox_has_room(&p) => return vec![err(sid, "mailbox_full")],
                    None => { self.store.push_mail(&p.to, p.mail(now)); vec![Out::To(sid, ServerMsg::Sent { pkg: p.pkg, to_mailbox: true })] }
                };
                self.emit("pacote", &from, Some(&to), bytes);
                out
            }
        }
    }

    /// The recipient's session when it is online and not in do-not-disturb.
    pub(crate) fn live_target(&self, now: u64, email: &str) -> Option<SessionId> {
        if !self.is_online(email, now) || self.status_of(email) == Some(Status::Dnd) { return None; }
        self.session_of(email)
    }

    /// Headers only: bodies stay on the relay until `OpenMail`, so a long mailbox stays a small message.
    pub(crate) fn fetch_mailbox(&self, sid: SessionId, email: &str) -> Vec<Out> {
        let items = self.store.mailbox(email).into_iter().map(|m| MailItem { body: Sealed(String::new()), ..m }).collect();
        vec![Out::To(sid, ServerMsg::Mailbox { items })]
    }

    pub(crate) fn mailbox_has_room(&self, p: &Package) -> bool {
        let items = self.store.mailbox(&p.to);
        let bytes: usize = items.iter().map(|m| m.summary.0.len() + m.body.0.len()).sum();
        items.len() < MAX_MAILBOX_ITEMS && bytes + p.summary.0.len() + p.body.0.len() <= MAX_MAILBOX_BYTES
    }

    pub(crate) fn open_mail(&mut self, sid: SessionId, email: &str, pkg: &str) -> Vec<Out> {
        let Some(m) = self.store.take_mail(email, pkg) else { return vec![err(sid, "no_such_mail")] };
        if m.kind == Kind::Pairing { self.opened.insert(m.pkg.clone(), (m.from.clone(), m.from_chat.clone(), email.to_string())); }
        vec![Out::To(sid, ServerMsg::Incoming { pkg: m.pkg, from: m.from, from_chat: m.from_chat, kind: m.kind, summary: m.summary, body: m.body, from_mailbox: true })]
    }

    pub(crate) fn discard_mail(&mut self, sid: SessionId, email: &str, pkg: &str) -> Vec<Out> {
        match self.store.take_mail(email, pkg) { Some(_) => vec![], None => vec![err(sid, "no_such_mail")] }
    }

    /// The sender takes a package back from `to`'s mailbox, only if it is still there and theirs.
    pub(crate) fn recall(&mut self, sid: SessionId, email: &str, pkg: &str, to: &str) -> Vec<Out> {
        let theirs = self.store.mailbox(to).iter().any(|m| m.pkg == pkg && m.from == email);
        let ok = theirs && self.store.take_mail(to, pkg).is_some();
        vec![Out::To(sid, ServerMsg::Recalled { pkg: pkg.into(), ok })]
    }
}

#[cfg(test)]
mod tests {
    use proto::msg::{ClientMsg, Kind, ServerMsg, Status};
    use proto::seal::Sealed;
    use proto::timing::MAX_SEALED_BYTES;

    use crate::hub::testkit::{hub, join};
    use crate::hub::{Hub, Out, SessionId};
    use super::MAX_MAILBOX_ITEMS;

    fn loose(h: &mut Hub, sid: u64, to: &str, pkg: &str, now: u64) -> Vec<Out> {
        h.handle(now, SessionId(sid), ClientMsg::Send { pkg: pkg.into(), to: to.into(), kind: Kind::Loose, from_chat: "Docs FA".into(), summary: Sealed("s".into()), body: Sealed("b".into()) })
    }
    fn to_session(out: &[Out], sid: u64) -> Vec<&ServerMsg> {
        out.iter().filter_map(|o| match o { Out::To(s, m) if *s == SessionId(sid) => Some(m), _ => None }).collect()
    }

    #[test]
    fn loose_send_to_online_contact_is_delivered() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        let out = loose(&mut h, 1, "c@m.com", "p1", 10);
        assert!(matches!(to_session(&out, 2)[..], [ServerMsg::Incoming { from_mailbox: false, .. }]));
        assert_eq!(to_session(&out, 1), vec![&ServerMsg::Sent { pkg: "p1".into(), to_mailbox: false }]);
    }

    #[test]
    fn loose_send_to_offline_contact_goes_to_mailbox() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        h.disconnect(5, SessionId(2));
        let out = loose(&mut h, 1, "c@m.com", "p1", 10);
        assert_eq!(to_session(&out, 1), vec![&ServerMsg::Sent { pkg: "p1".into(), to_mailbox: true }]);
        join(&mut h, 3, "c@m.com", 20);
        let out = h.handle(21, SessionId(3), ClientMsg::FetchMailbox);
        let [ServerMsg::Mailbox { items }] = &to_session(&out, 3)[..] else { panic!("{out:?}") };
        assert_eq!((items.len(), items[0].from.as_str()), (1, "v@m.com"));
    }

    #[test]
    fn loose_send_to_dnd_contact_goes_to_mailbox_silently() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        h.handle(1, SessionId(2), ClientMsg::SetStatus { status: Status::Dnd });
        let out = loose(&mut h, 1, "c@m.com", "p1", 10);
        assert!(to_session(&out, 2).is_empty());
        assert_eq!(to_session(&out, 1), vec![&ServerMsg::Sent { pkg: "p1".into(), to_mailbox: true }]);
    }

    #[test]
    fn unknown_recipient_is_an_error_not_mail() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0);
        let out = loose(&mut h, 1, "ninguem@x.com", "p1", 10);
        assert_eq!(out, vec![Out::To(SessionId(1), ServerMsg::Error { code: "unknown_recipient".into() })]);
        assert!(h.store.mailbox("ninguem@x.com").is_empty());
    }

    #[test]
    fn oversized_package_is_refused() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        let out = h.handle(10, SessionId(1), ClientMsg::Send { pkg: "p1".into(), to: "c@m.com".into(), kind: Kind::Loose, from_chat: "x".into(), summary: Sealed("s".into()), body: Sealed("b".repeat(MAX_SEALED_BYTES)) });
        assert_eq!(out, vec![Out::To(SessionId(1), ServerMsg::Error { code: "too_large".into() })]);
    }

    #[test]
    fn opening_mail_returns_it_once() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        h.handle(1, SessionId(2), ClientMsg::SetStatus { status: Status::Dnd });
        loose(&mut h, 1, "c@m.com", "p1", 10);
        let out = h.handle(11, SessionId(2), ClientMsg::OpenMail { pkg: "p1".into() });
        assert!(matches!(to_session(&out, 2)[..], [ServerMsg::Incoming { from_mailbox: true, .. }]));
        let out = h.handle(12, SessionId(2), ClientMsg::OpenMail { pkg: "p1".into() });
        assert_eq!(out, vec![Out::To(SessionId(2), ServerMsg::Error { code: "no_such_mail".into() })]);
    }

    #[test]
    fn discarded_mail_is_gone() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        h.handle(1, SessionId(2), ClientMsg::SetStatus { status: Status::Dnd });
        loose(&mut h, 1, "c@m.com", "p1", 10);
        assert!(h.handle(11, SessionId(2), ClientMsg::DiscardMail { pkg: "p1".into() }).is_empty());
        assert!(h.store.mailbox("c@m.com").is_empty());
    }

    #[test]
    fn the_sender_can_recall_from_the_mailbox() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        h.handle(1, SessionId(2), ClientMsg::SetStatus { status: Status::Dnd });
        loose(&mut h, 1, "c@m.com", "p1", 10);
        let out = h.handle(11, SessionId(1), ClientMsg::Recall { pkg: "p1".into(), to: "c@m.com".into() });
        assert!(out.contains(&Out::To(SessionId(1), ServerMsg::Recalled { pkg: "p1".into(), ok: true })), "{out:?}");
        assert!(h.store.mailbox("c@m.com").is_empty());
    }

    #[test]
    fn nobody_else_can_recall() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0); join(&mut h, 3, "x@m.com", 0);
        h.handle(1, SessionId(2), ClientMsg::SetStatus { status: Status::Dnd });
        loose(&mut h, 1, "c@m.com", "p1", 10);
        let out = h.handle(11, SessionId(3), ClientMsg::Recall { pkg: "p1".into(), to: "c@m.com".into() });
        assert_eq!(out, vec![Out::To(SessionId(3), ServerMsg::Recalled { pkg: "p1".into(), ok: false })]);
        assert_eq!(h.store.mailbox("c@m.com").len(), 1);
    }

    #[test]
    fn a_delivered_package_cannot_be_recalled() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        h.handle(1, SessionId(2), ClientMsg::SetStatus { status: Status::Dnd });
        loose(&mut h, 1, "c@m.com", "p1", 10);
        h.handle(11, SessionId(2), ClientMsg::OpenMail { pkg: "p1".into() });
        let out = h.handle(12, SessionId(1), ClientMsg::Recall { pkg: "p1".into(), to: "c@m.com".into() });
        assert_eq!(out, vec![Out::To(SessionId(1), ServerMsg::Recalled { pkg: "p1".into(), ok: false })]);
    }

    #[test]
    fn mailbox_listing_carries_no_bodies() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        h.handle(1, SessionId(2), ClientMsg::SetStatus { status: Status::Dnd });
        loose(&mut h, 1, "c@m.com", "p1", 10);
        let out = h.handle(11, SessionId(2), ClientMsg::FetchMailbox);
        let [ServerMsg::Mailbox { items }] = &to_session(&out, 2)[..] else { panic!("{out:?}") };
        assert_eq!((items[0].summary.0.as_str(), items[0].body.0.as_str()), ("s", ""));
        let out = h.handle(12, SessionId(2), ClientMsg::OpenMail { pkg: "p1".into() });
        assert!(matches!(&to_session(&out, 2)[..], [ServerMsg::Incoming { body, .. }] if body.0 == "b"));
    }

    #[test]
    fn a_full_mailbox_refuses_more() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0);
        h.disconnect(1, SessionId(2));
        for i in 0..MAX_MAILBOX_ITEMS { loose(&mut h, 1, "c@m.com", &format!("p{i}"), 10); }
        let out = loose(&mut h, 1, "c@m.com", "one-more", 20);
        assert_eq!(out, vec![Out::To(SessionId(1), ServerMsg::Error { code: "mailbox_full".into() })]);
    }
}
