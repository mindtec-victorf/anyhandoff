//! Sessions, Hello, heartbeats, status and the one-device rule.
use proto::msg::{ServerMsg, Status};

use super::{Hub, Out, Sess, SessionId};

impl Hub {
    /// A new socket for `email`. An older session of the same email is kicked: one device per email.
    pub fn connect(&mut self, now: u64, sid: SessionId, email: &str) -> Vec<Out> {
        self.clock = now;
        let mut out = vec![];
        if let Some(old) = self.by_email.get(email).copied() {
            out.push(Out::To(old, ServerMsg::Kicked));
            out.push(Out::Close(old));
            out.extend(self.drop_session(now, old));
        }
        self.sessions.insert(sid, Sess { email: email.into(), hello: false, last_seen: now, ip: None, busy_until: 0 });
        self.by_email.insert(email.into(), sid);
        out
    }

    /// Records the address `sid` connected from, for the `entrada` event its Hello leaves; the session forgets it then.
    pub fn set_ip(&mut self, sid: SessionId, ip: String) { if let Some(s) = self.sessions.get_mut(&sid) { s.ip = Some(ip) } }

    /// Ends the live session of `email`, if any, as when another device takes its place: `Kicked`, then closed.
    pub fn kick(&mut self, now: u64, email: &str) -> Vec<Out> {
        self.clock = now;
        let Some(sid) = self.by_email.get(email).copied() else { return vec![] };
        let mut out = vec![Out::To(sid, ServerMsg::Kicked), Out::Close(sid)];
        out.extend(self.drop_session(now, sid));
        out
    }

    /// Every email with a session now, said Hello or not.
    pub fn online(&self) -> Vec<String> { self.by_email.keys().cloned().collect() }

    pub fn disconnect(&mut self, now: u64, sid: SessionId) -> Vec<Out> { self.clock = now; self.drop_session(now, sid) }

    /// Sessions silent for longer than `offline_ms`, with no announced upload under way, are dropped.
    pub fn tick(&mut self, now: u64) -> Vec<Out> {
        self.clock = now;
        // deadlines first: a pairing that ran out of time says so before its sessions go stale
        let mut out = self.pairing_tick(now);
        let stale: Vec<SessionId> = self.sessions.iter()
            .filter(|(_, s)| !s.alive(now, self.t.offline_ms)).map(|(sid, _)| *sid).collect();
        for sid in stale { out.push(Out::Close(sid)); out.extend(self.drop_session(now, sid)); }
        out
    }

    pub fn is_online(&self, email: &str, now: u64) -> bool {
        self.session_of(email).and_then(|sid| self.sessions.get(&sid))
            .is_some_and(|s| s.alive(now, self.t.offline_ms))
    }

    pub fn status_of(&self, email: &str) -> Option<Status> {
        self.session_of(email).map(|_| self.status.get(email).copied().unwrap_or(Status::Available))
    }

    pub(crate) fn hello(&mut self, sid: SessionId, email: &str, pubkey: &str, status: Status) -> Vec<Out> {
        self.store.put_pubkey(email, pubkey);
        self.status.insert(email.into(), status);
        let ip = self.sessions.get_mut(&sid).and_then(|s| { s.hello = true; s.ip.take() });
        self.emit("entrada", email, None, 0);
        if let Some(e) = self.events.back_mut() { e.ip = ip }
        vec![Out::To(sid, ServerMsg::Welcome { email: email.into(), conns: self.store.conns_of(email) })]
    }

    /// Colleagues of `email` online now: same corporate domain, not hidden, not `email`, by
    /// address, at most 20. A public-provider address has no colleagues.
    pub(crate) fn directory(&self, now: u64, email: &str) -> Vec<proto::msg::Person> {
        let Some(mine) = proto::email::corporate_domain(email) else { return vec![] };
        let mut people: Vec<proto::msg::Person> = self.by_email.keys()
            .filter(|e| e.as_str() != email && !self.hidden.contains(e.as_str()) && self.is_online(e, now))
            .filter(|e| proto::email::corporate_domain(e).is_some_and(|d| d.eq_ignore_ascii_case(mine)))
            .map(|e| proto::msg::Person { email: e.clone(), status: self.status_of(e).unwrap_or(Status::Available) })
            .collect();
        people.sort_by(|a, b| a.email.cmp(&b.email));
        people.truncate(20);
        people
    }

    pub(crate) fn drop_session(&mut self, now: u64, sid: SessionId) -> Vec<Out> {
        let Some(s) = self.sessions.remove(&sid) else { return vec![] };
        if self.by_email.get(&s.email) == Some(&sid) {
            self.by_email.remove(&s.email);
            self.status.remove(&s.email);
            self.hidden.remove(&s.email);
            if s.hello { self.emit("saida", &s.email, None, 0); }
        }
        self.fail_pendings_of(now, &s.email)
    }
}

#[cfg(test)]
mod tests {
    use proto::msg::{ClientMsg, ServerMsg, Status};

    use crate::hub::testkit::{hub, join};
    use crate::hub::{Out, SessionId};

    #[test]
    fn hello_is_answered_with_welcome() {
        let mut h = hub();
        let out = join(&mut h, 1, "alice@m.com", 0);
        assert!(out.contains(&Out::To(SessionId(1), ServerMsg::Welcome { email: "alice@m.com".into(), conns: vec![] })));
    }

    #[test]
    fn anything_before_hello_is_refused() {
        let mut h = hub();
        h.connect(0, SessionId(1), "v@m.com");
        assert_eq!(h.handle(0, SessionId(1), ClientMsg::Heartbeat), vec![Out::To(SessionId(1), ServerMsg::Error { code: "hello_first".into() })]);
    }

    #[test]
    fn second_device_kicks_the_first() {
        let mut h = hub();
        join(&mut h, 1, "v@m.com", 0);
        let out = h.connect(10, SessionId(2), "v@m.com");
        assert_eq!(out, vec![Out::To(SessionId(1), ServerMsg::Kicked), Out::Close(SessionId(1))]);
    }

    #[test]
    fn silent_for_6s_means_offline() {
        let mut h = hub();
        join(&mut h, 1, "v@m.com", 0);
        h.handle(3_000, SessionId(1), ClientMsg::Heartbeat);
        h.tick(8_999);
        assert!(h.is_online("v@m.com", 8_999));
        h.tick(9_001);
        assert!(!h.is_online("v@m.com", 9_001));
    }

    #[test]
    fn dnd_status_is_remembered() {
        let mut h = hub();
        join(&mut h, 1, "c@m.com", 0);
        h.handle(1, SessionId(1), ClientMsg::SetStatus { status: Status::Dnd });
        assert_eq!(h.status_of("c@m.com"), Some(Status::Dnd));
    }

    fn dir(h: &mut crate::hub::Hub, sid: u64) -> Vec<String> {
        let out = h.handle(10, SessionId(sid), ClientMsg::Directory);
        match &out[..] { [Out::To(_, ServerMsg::Directory { people })] => people.iter().map(|p| p.email.clone()).collect(), o => panic!("{o:?}") }
    }

    #[test]
    fn the_directory_lists_colleagues_online() {
        let mut h = hub();
        for (i, e) in ["v@a.com", "c@a.com", "x@b.com", "g@gmail.com"].iter().enumerate() { join(&mut h, i as u64 + 1, e, 0); }
        h.handle(1, SessionId(2), ClientMsg::SetStatus { status: Status::Dnd });
        let out = h.handle(10, SessionId(1), ClientMsg::Directory);
        assert_eq!(out, vec![Out::To(SessionId(1), ServerMsg::Directory { people: vec![proto::msg::Person { email: "c@a.com".into(), status: Status::Dnd }] })]);
    }

    #[test]
    fn a_hidden_colleague_is_not_listed() {
        let mut h = hub();
        join(&mut h, 1, "v@a.com", 0); join(&mut h, 2, "c@a.com", 0);
        h.handle(1, SessionId(2), ClientMsg::SetVisible { visible: false });
        assert!(dir(&mut h, 1).is_empty());
        h.handle(2, SessionId(2), ClientMsg::SetVisible { visible: true });
        assert_eq!(dir(&mut h, 1), ["c@a.com"]);
    }

    #[test]
    fn a_public_email_sees_nobody() {
        let mut h = hub();
        join(&mut h, 1, "g@gmail.com", 0); join(&mut h, 2, "h@gmail.com", 0);
        assert!(dir(&mut h, 1).is_empty());
    }

    #[test]
    fn at_most_twenty() {
        let mut h = hub();
        join(&mut h, 1, "v@a.com", 0);
        for i in 0..25 { join(&mut h, 100 + i, &format!("p{i:02}@a.com"), 0); }
        assert_eq!(dir(&mut h, 1).len(), 20);
    }

    #[test]
    fn an_announced_upload_keeps_the_session_alive_without_heartbeats() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0);
        h.handle(0, SessionId(1), ClientMsg::Expect { bytes: 10 * proto::timing::MIN_UPLOAD_BYTES_PER_S });
        assert!(h.tick(9_000).is_empty(), "10 s of upload announced");
        assert!(h.tick(10_001).contains(&Out::Close(SessionId(1))));
    }

    #[test]
    fn an_expect_beyond_the_largest_message_is_capped() {
        let mut h = hub(); join(&mut h, 1, "v@m.com", 0);
        h.handle(0, SessionId(1), ClientMsg::Expect { bytes: u64::MAX });
        let cap = 2 * proto::timing::MAX_SEALED_BYTES as u64 * 1000 / proto::timing::MIN_UPLOAD_BYTES_PER_S;
        assert!(h.tick(cap + 1).contains(&Out::Close(SessionId(1))));
    }
}
