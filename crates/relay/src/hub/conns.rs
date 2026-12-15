use proto::msg::{Conn, Kind, ServerMsg};
use proto::seal::Sealed;
use proto::timing::MAX_SEALED_BYTES;

use super::send::Package;
use super::{Hub, Out, SessionId, err};

impl Hub {
    fn conn_of_member(&self, email: &str, id: &str) -> Option<Conn> {
        self.store.conns_of(email).into_iter().find(|c| c.id == id)
    }

    /// The live session of the member of `conn` other than `email`: `Err(not_member)` when `email` is not in `conn`,
    /// `Ok(None)` when the other member is offline.
    fn other_session(&self, sid: SessionId, email: &str, conn: &str) -> Result<Option<SessionId>, Out> {
        let c = self.conn_of_member(email, conn).ok_or_else(|| err(sid, "not_member"))?;
        Ok(self.session_of(if c.a == email { &c.b } else { &c.a }))
    }

    /// Passes `text` and `files` to the other member of `conn` when online (refused with `too_large` when together
    /// they pass `MAX_SEALED_BYTES`) and always answers the sender with
    /// `Pong { online }`, so it knows whether the text went. Errors: `not_member`.
    pub(crate) fn peer(&mut self, sid: SessionId, email: &str, conn: &str, text: Sealed, files: Option<Sealed>) -> Vec<Out> {
        let Some(c) = self.conn_of_member(email, conn) else { return vec![err(sid, "not_member")] };
        if text.0.len() + files.as_ref().map_or(0, |f| f.0.len()) > MAX_SEALED_BYTES { return vec![err(sid, "too_large")]; }
        let other = if c.a == email { c.b } else { c.a };
        let to = self.session_of(&other);
        if to.is_some() { self.emit("mensagem", email, Some(&other), text.0.len() + files.as_ref().map_or(0, |f| f.0.len())); }
        let mut out: Vec<Out> = to.map(|to| Out::To(to, ServerMsg::Peer { conn: conn.into(), from: email.into(), text, files })).into_iter().collect();
        out.push(Out::To(sid, ServerMsg::Pong { conn: conn.into(), online: to.is_some() }));
        out
    }

    /// Answers `Pong { online }`: whether the other member of `conn` has a live session. Errors: `not_member`.
    pub(crate) fn ping(&self, sid: SessionId, email: &str, conn: &str) -> Vec<Out> {
        match self.other_session(sid, email, conn) {
            Ok(to) => vec![Out::To(sid, ServerMsg::Pong { conn: conn.into(), online: to.is_some() })],
            Err(e) => vec![e],
        }
    }

    /// Files a message that reached a closed chat of `email` in `email`'s own mailbox, as a loose
    /// package from the other member of `conn`, and answers with the updated mailbox headers.
    /// Errors: `not_member`, `too_large`, `mailbox_full`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn park(&self, now: u64, sid: SessionId, email: &str, conn: &str, pkg: String, summary: Sealed, body: Sealed) -> Vec<Out> {
        let Some(c) = self.conn_of_member(email, conn) else { return vec![err(sid, "not_member")] };
        if summary.0.len() + body.0.len() > MAX_SEALED_BYTES { return vec![err(sid, "too_large")]; }
        let (from, from_chat) = if c.a == email { (c.b, c.b_chat) } else { (c.a, c.a_chat) };
        let p = Package { pkg, from, to: email.into(), kind: Kind::Loose, from_chat, summary, body };
        if !self.mailbox_has_room(&p) { return vec![err(sid, "mailbox_full")]; }
        self.store.push_mail(email, p.mail(now));
        self.fetch_mailbox(sid, email)
    }

    pub(crate) fn end(&mut self, sid: SessionId, email: &str, conn: &str) -> Vec<Out> {
        let Some(c) = self.conn_of_member(email, conn) else { return vec![err(sid, "not_member")] };
        self.store.drop_conn(&c.id);
        self.emit("encerrada", email, Some(if c.a == email { &c.b } else { &c.a }), 0);
        [&c.a, &c.b].into_iter().filter_map(|e| self.session_of(e)).map(|to| Out::To(to, ServerMsg::Ended { conn: c.id.clone() })).collect()
    }
}

#[cfg(test)]
mod tests {
    use proto::msg::{ClientMsg, Conn, Kind, ServerMsg};
    use proto::seal::Sealed;

    use crate::hub::testkit::{hub, join, to_session};
    use crate::hub::{Hub, Out, SessionId, err};
    use proto::timing::MAX_SEALED_BYTES;

    fn linked() -> Hub {
        let mut h = hub();
        h.store.put_conn(&Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas do FA".into() });
        join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0); join(&mut h, 3, "x@m.com", 0);
        h
    }
    fn peer(h: &mut Hub, sid: u64, text: &str) -> Vec<Out> { h.handle(10, SessionId(sid), ClientMsg::Peer { conn: "k1".into(), text: Sealed(text.into()), files: None }) }

    fn pong(sid: u64, online: bool) -> Out { Out::To(SessionId(sid), ServerMsg::Pong { conn: "k1".into(), online }) }

    #[test]
    fn peer_text_reaches_the_other_member_and_the_sender_learns_it() {
        let mut h = linked();
        assert_eq!(peer(&mut h, 1, "q"), vec![Out::To(SessionId(2), ServerMsg::Peer { conn: "k1".into(), from: "v@m.com".into(), text: Sealed("q".into()), files: None }), pong(1, true)]);
    }

    #[test]
    fn peer_to_offline_member_tells_the_sender_it_did_not_go() {
        let mut h = linked(); h.disconnect(5, SessionId(2));
        assert_eq!(peer(&mut h, 1, "q"), vec![pong(1, false)]);
    }

    #[test]
    fn ping_tells_whether_the_other_member_is_online() {
        let mut h = linked();
        let ping = |h: &mut Hub, sid: u64| h.handle(10, SessionId(sid), ClientMsg::Ping { conn: "k1".into() });
        assert_eq!(ping(&mut h, 1), vec![pong(1, true)]);
        h.disconnect(5, SessionId(2));
        assert_eq!(ping(&mut h, 1), vec![pong(1, false)]);
        assert_eq!(ping(&mut h, 3), vec![Out::To(SessionId(3), ServerMsg::Error { code: "not_member".into() })]);
    }

    #[test]
    fn parked_message_lands_in_my_own_mailbox_from_the_peer() {
        let mut h = linked();
        let park = |pkg: &str| ClientMsg::Park { conn: "k1".into(), pkg: pkg.into(), summary: Sealed("s".into()), body: Sealed("b".into()) };
        let out = h.handle(10, SessionId(2), park("m1"));
        let [ServerMsg::Mailbox { items }] = &to_session(&out, 2)[..] else { panic!("{out:?}") };
        assert_eq!((items[0].pkg.as_str(), items[0].from.as_str(), items[0].from_chat.as_str(), items[0].kind), ("m1", "v@m.com", "Docs FA", Kind::Loose));
        assert!(to_session(&out, 1).is_empty(), "the peer hears it from the daemon, not the relay");
        assert_eq!(h.store.mailbox("c@m.com")[0].body, Sealed("b".into()));
        assert_eq!(h.handle(10, SessionId(3), park("m2")), vec![Out::To(SessionId(3), ServerMsg::Error { code: "not_member".into() })]);
    }

    #[test]
    fn stranger_cannot_talk_on_a_conn() {
        let mut h = linked();
        assert_eq!(peer(&mut h, 3, "q"), vec![Out::To(SessionId(3), ServerMsg::Error { code: "not_member".into() })]);
        assert_eq!(h.handle(10, SessionId(3), ClientMsg::End { conn: "k1".into() }), vec![Out::To(SessionId(3), ServerMsg::Error { code: "not_member".into() })]);
    }

    #[test]
    fn ended_conn_rejects_further_peer() {
        let mut h = linked();
        let out = h.handle(10, SessionId(2), ClientMsg::End { conn: "k1".into() });
        assert!(to_session(&out, 1).contains(&&ServerMsg::Ended { conn: "k1".into() }));
        assert!(to_session(&out, 2).contains(&&ServerMsg::Ended { conn: "k1".into() }));
        assert_eq!(peer(&mut h, 1, "q"), vec![Out::To(SessionId(1), ServerMsg::Error { code: "not_member".into() })]);
    }

    #[test]
    fn welcome_lists_existing_conns() {
        let mut h = linked();
        let out = join(&mut h, 4, "c@m.com", 20);
        let [ServerMsg::Welcome { conns, .. }] = &to_session(&out, 4)[..] else { panic!("{out:?}") };
        assert_eq!(conns.len(), 1);
    }

    #[test]
    fn files_over_the_limit_are_refused() {
        let mut h = linked();
        let big = Some(Sealed("x".repeat(MAX_SEALED_BYTES)));
        assert_eq!(h.handle(10, SessionId(1), ClientMsg::Peer { conn: "k1".into(), text: Sealed("q".into()), files: big }), vec![err(SessionId(1), "too_large")]);
    }
}
