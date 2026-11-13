//! Text between linked chats, and ending a connection. Live only: nothing here goes to the mailbox.
use proto::msg::{Conn, ServerMsg};
use proto::seal::Sealed;

use super::{Hub, Out, SessionId, err};

impl Hub {
    fn conn_of_member(&self, email: &str, id: &str) -> Option<Conn> {
        self.store.conns_of(email).into_iter().find(|c| c.id == id)
    }

    pub(crate) fn peer(&self, sid: SessionId, email: &str, conn: &str, text: Sealed) -> Vec<Out> {
        let Some(c) = self.conn_of_member(email, conn) else { return vec![err(sid, "not_member")] };
        let other = if c.a == email { &c.b } else { &c.a };
        match self.session_of(other) {
            Some(to) => vec![Out::To(to, ServerMsg::Peer { conn: c.id, from: email.into(), text })],
            None => vec![err(sid, "peer_offline")],
        }
    }

    pub(crate) fn end(&self, sid: SessionId, email: &str, conn: &str) -> Vec<Out> {
        let Some(c) = self.conn_of_member(email, conn) else { return vec![err(sid, "not_member")] };
        self.store.drop_conn(&c.id);
        [&c.a, &c.b].into_iter().filter_map(|e| self.session_of(e)).map(|to| Out::To(to, ServerMsg::Ended { conn: c.id.clone() })).collect()
    }
}

#[cfg(test)]
mod tests {
    use proto::msg::{ClientMsg, Conn, ServerMsg};
    use proto::seal::Sealed;

    use crate::hub::testkit::{hub, join, to_session};
    use crate::hub::{Hub, Out, SessionId};

    fn linked() -> Hub {
        let mut h = hub();
        h.store.put_conn(&Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas do FA".into() });
        join(&mut h, 1, "v@m.com", 0); join(&mut h, 2, "c@m.com", 0); join(&mut h, 3, "x@m.com", 0);
        h
    }
    fn peer(h: &mut Hub, sid: u64, text: &str) -> Vec<Out> { h.handle(10, SessionId(sid), ClientMsg::Peer { conn: "k1".into(), text: Sealed(text.into()) }) }

    #[test]
    fn peer_text_reaches_the_other_member() {
        let mut h = linked();
        assert_eq!(peer(&mut h, 1, "q"), vec![Out::To(SessionId(2), ServerMsg::Peer { conn: "k1".into(), from: "v@m.com".into(), text: Sealed("q".into()) })]);
    }

    #[test]
    fn peer_to_offline_member_is_an_error() {
        let mut h = linked(); h.disconnect(5, SessionId(2));
        assert_eq!(peer(&mut h, 1, "q"), vec![Out::To(SessionId(1), ServerMsg::Error { code: "peer_offline".into() })]);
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
}
