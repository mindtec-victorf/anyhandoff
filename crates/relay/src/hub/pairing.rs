//! The pairing judge: 10 s to reach the screen, then 2 min (+2 s grace) to accept. The relay's clock decides.
//! A request that does not pair (except over the connection limit) waits in the target's mailbox.
use proto::msg::{Conn, FailReason, PairState, ServerMsg, Stage, Status};
use proto::timing::MAX_CONNS;

use super::send::Package;
use super::{Hub, Out, SessionId, err};

const FAILED_KEEP_MS: u64 = 60_000;

pub(crate) struct Pending { pub p: Package, pub sent_at: u64, pub on_screen_at: Option<u64> }

fn pairing(pkg: &str, state: PairState) -> ServerMsg { ServerMsg::Pairing { pkg: pkg.into(), state } }

impl Hub {
    /// One message to every live session among `emails`.
    fn to_all(&self, emails: &[&str], msg: ServerMsg) -> Vec<Out> {
        emails.iter().filter_map(|e| self.session_of(e)).map(|sid| Out::To(sid, msg.clone())).collect()
    }

    fn fail(&mut self, now: u64, p: Package, reason: FailReason, tell_target: bool) -> Vec<Out> {
        self.emit("encerrada", &p.from, Some(&p.to), 0);
        let in_mailbox = reason != FailReason::Limit && self.mailbox_has_room(&p);
        let msg = pairing(&p.pkg, PairState::Failed { reason, in_mailbox });
        let out = if tell_target { self.to_all(&[&p.from, &p.to], msg) } else { self.to_all(&[&p.from], msg) };
        // the mailbox keeps it (the sender can still recall it); otherwise the sender may choose later
        if in_mailbox { self.store.push_mail(&p.to, p.mail(now)) } else { self.failed.insert(p.pkg.clone(), (p, now)); }
        out
    }

    pub(crate) fn start_pairing(&mut self, now: u64, sid: SessionId, p: Package) -> Vec<Out> {
        self.emit("pedido", &p.from, Some(&p.to), 0);
        let linked = self.store.conns_of(&p.from).iter().any(|c| (c.a == p.from && c.a_chat == p.from_chat && c.b == p.to) || (c.b == p.from && c.b_chat == p.from_chat && c.a == p.to));
        if !linked && self.store.conns_of(&p.from).len() >= MAX_CONNS { return self.fail(now, p, FailReason::Limit, false); }
        if !self.is_online(&p.to, now) { return self.fail(now, p, FailReason::Offline, false); }
        if self.status_of(&p.to) == Some(Status::Dnd) {
            if !self.mailbox_has_room(&p) { return vec![err(sid, "mailbox_full")]; }
            self.store.push_mail(&p.to, p.mail(now));
            self.emit("encerrada", &p.from, Some(&p.to), 0);
            return vec![Out::To(sid, pairing(&p.pkg, PairState::Failed { reason: FailReason::Dnd, in_mailbox: true }))];
        }
        let Some(to_sid) = self.session_of(&p.to) else { return self.fail(now, p, FailReason::Offline, false) };
        let out = vec![Out::To(to_sid, p.incoming(false)), Out::To(sid, pairing(&p.pkg, PairState::Calling))];
        self.pending.insert(p.pkg.clone(), Pending { p, sent_at: now, on_screen_at: None });
        out
    }

    pub(crate) fn receipt(&mut self, now: u64, email: &str, pkg: &str, stage: Stage) -> Vec<Out> {
        let Some(pd) = self.pending.get_mut(pkg).filter(|pd| pd.p.to == email) else { return vec![] };
        match stage {
            Stage::Delivered => { let from = pd.p.from.clone(); self.to_all(&[&from], pairing(pkg, PairState::Delivered)) }
            Stage::OnScreen => {
                pd.on_screen_at.get_or_insert(now);
                let (from, to) = (pd.p.from.clone(), pd.p.to.clone());
                self.to_all(&[&from, &to], pairing(pkg, PairState::OnScreen { remaining_ms: self.t.decide_ms }))
            }
        }
    }

    pub(crate) fn busy(&mut self, now: u64, email: &str, pkg: &str) -> Vec<Out> {
        if !self.pending.get(pkg).is_some_and(|pd| pd.p.to == email) { return vec![]; }
        let pd = self.pending.remove(pkg).unwrap();
        self.fail(now, pd.p, FailReason::Busy, false)
    }

    pub(crate) fn accept(&mut self, now: u64, sid: SessionId, email: &str, pkg: &str, chat: String) -> Vec<Out> {
        if let Some(pd) = self.pending.get(pkg).filter(|pd| pd.p.to == email) {
            let deadline = pd.on_screen_at.unwrap_or(now) + self.t.decide_ms + self.t.grace_ms;
            let pd = self.pending.remove(pkg).unwrap();
            if now > deadline { return self.fail(now, pd.p, FailReason::NoAnswer, true); }
            if self.over_limit(&pd.p.from, &pd.p.from_chat, email, &chat) { return self.fail(now, pd.p, FailReason::Limit, true); }
            return self.link(pkg, &pd.p.from, &pd.p.from_chat, email, chat);
        }
        if let Some((from, from_chat, to)) = self.opened.get(pkg).cloned().filter(|(_, _, to)| to == email) {
            if self.over_limit(&from, &from_chat, &to, &chat) {
                return vec![Out::To(sid, pairing(pkg, PairState::Failed { reason: FailReason::Limit, in_mailbox: false }))];
            }
            self.opened.remove(pkg);
            return self.link(pkg, &from, &from_chat, &to, chat);
        }
        vec![err(sid, "no_such_pairing")]
    }

    /// The connection already linking chat `a_chat` of `a` with chat `b_chat` of `b`, in either direction.
    fn same_pair(&self, a: &str, a_chat: &str, b: &str, b_chat: &str) -> Option<Conn> {
        self.store.conns_of(a).into_iter().find(|c| (c.a == a && c.a_chat == a_chat && c.b == b && c.b_chat == b_chat) || (c.a == b && c.a_chat == b_chat && c.b == a && c.b_chat == a_chat))
    }

    /// Whether linking these two chats needs a new connection that either side has no room for.
    fn over_limit(&self, a: &str, a_chat: &str, b: &str, b_chat: &str) -> bool {
        self.same_pair(a, a_chat, b, b_chat).is_none() && (self.store.conns_of(a).len() >= MAX_CONNS || self.store.conns_of(b).len() >= MAX_CONNS)
    }

    /// Pairs both sides on the connection that already links these two chats, or on a new one.
    fn link(&mut self, pkg: &str, a: &str, a_chat: &str, b: &str, b_chat: String) -> Vec<Out> {
        let conn = self.same_pair(a, a_chat, b, &b_chat).unwrap_or_else(|| {
            let c = Conn { id: uuid::Uuid::new_v4().to_string(), a: a.into(), a_chat: a_chat.into(), b: b.into(), b_chat };
            self.store.put_conn(&c);
            c
        });
        self.emit("aceite", b, Some(a), 0);
        self.to_all(&[a, b], pairing(pkg, PairState::Paired { conn }))
    }

    pub(crate) fn to_mailbox(&mut self, now: u64, sid: SessionId, email: &str, pkg: &str) -> Vec<Out> {
        if !self.failed.get(pkg).is_some_and(|(p, _)| p.from == email) { return vec![err(sid, "no_such_pairing")]; }
        if !self.failed.get(pkg).is_some_and(|(p, _)| self.mailbox_has_room(p)) { return vec![err(sid, "mailbox_full")]; }
        let (p, _) = self.failed.remove(pkg).unwrap();
        self.store.push_mail(&p.to, p.mail(now));
        vec![Out::To(sid, ServerMsg::Sent { pkg: p.pkg, to_mailbox: true })]
    }

    pub(crate) fn pairing_tick(&mut self, now: u64) -> Vec<Out> {
        self.failed.retain(|_, (_, at)| now.saturating_sub(*at) <= FAILED_KEEP_MS);
        let (ceil, limit) = (self.t.ceil_ms, self.t.decide_ms + self.t.grace_ms);
        let due: Vec<(String, FailReason)> = self.pending.iter().filter_map(|(pkg, pd)| match pd.on_screen_at {
            None if now.saturating_sub(pd.sent_at) > ceil => Some((pkg.clone(), FailReason::NotShown)),
            Some(at) if now > at + limit => Some((pkg.clone(), FailReason::NoAnswer)),
            _ => None,
        }).collect();
        let mut out = vec![];
        for (pkg, reason) in due { let pd = self.pending.remove(&pkg).unwrap(); out.extend(self.fail(now, pd.p, reason, true)); }
        out
    }

    /// Ends what links `a` and `b`, as the relay's admin does: each connection between them ends for both (`Ended`),
    /// and each pairing request between them, waiting on screen or opened from the mailbox, is cancelled for both
    /// (`Failed { reason: Cancelled }`) and kept out of the mailbox. Each one leaves an `encerrada` event. `None` when
    /// nothing links them.
    pub fn end_pair(&mut self, now: u64, a: &str, b: &str) -> Option<Vec<Out>> {
        self.clock = now;
        let between = |x: &str, y: &str| (x == a && y == b) || (x == b && y == a);
        let mut out = vec![];
        let mut found = false;
        for c in self.store.conns_of(a).into_iter().filter(|c| between(&c.a, &c.b)) {
            found = true;
            self.store.drop_conn(&c.id);
            self.emit("encerrada", &c.a, Some(&c.b), 0);
            out.extend(self.to_all(&[&c.a, &c.b], ServerMsg::Ended { conn: c.id.clone() }));
        }
        let waiting: Vec<String> = self.pending.iter().filter(|(_, pd)| between(&pd.p.from, &pd.p.to)).map(|(k, _)| k.clone()).collect();
        let opened: Vec<String> = self.opened.iter().filter(|(_, (f, _, t))| between(f, t)).map(|(k, _)| k.clone()).collect();
        for pkg in waiting.iter().chain(&opened) {
            found = true;
            let (from, to) = match self.pending.remove(pkg) {
                Some(pd) => (pd.p.from, pd.p.to),
                None => { let (f, _, t) = self.opened.remove(pkg).unwrap(); (f, t) }
            };
            self.emit("encerrada", &from, Some(&to), 0);
            out.extend(self.to_all(&[&from, &to], pairing(pkg, PairState::Failed { reason: FailReason::Cancelled, in_mailbox: false })));
        }
        found.then_some(out)
    }

    /// `email` went away: every pairing it was part of fails as Offline for the other side.
    pub(crate) fn fail_pendings_of(&mut self, now: u64, email: &str) -> Vec<Out> {
        let gone: Vec<String> = self.pending.iter().filter(|(_, pd)| pd.p.from == email || pd.p.to == email).map(|(k, _)| k.clone()).collect();
        let mut out = vec![];
        for pkg in gone {
            let pd = self.pending.remove(&pkg).unwrap();
            let other = if pd.p.from == email { pd.p.to.clone() } else { pd.p.from.clone() };
            self.emit("encerrada", &pd.p.from, Some(&pd.p.to), 0);
            out.extend(self.to_all(&[&other], pairing(&pkg, PairState::Failed { reason: FailReason::Offline, in_mailbox: false })));
            self.failed.insert(pkg, (pd.p, now));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use proto::msg::{ClientMsg, Conn, FailReason, Kind, PairState, ServerMsg, Stage, Status};
    use proto::seal::Sealed;

    use crate::hub::testkit::{hub, join, to_session};
    use crate::hub::{Hub, Out, SessionId};

    const V: u64 = 1;
    const C: u64 = 2;

    fn two() -> Hub { let mut h = hub(); join(&mut h, V, "v@m.com", 0); join(&mut h, C, "c@m.com", 0); h }
    fn beat(h: &mut Hub, now: u64) { for s in [V, C] { h.handle(now, SessionId(s), ClientMsg::Heartbeat); } }
    fn ask(h: &mut Hub, pkg: &str, now: u64) -> Vec<Out> {
        h.handle(now, SessionId(V), ClientMsg::Send { pkg: pkg.into(), to: "c@m.com".into(), kind: Kind::Pairing, from_chat: "Docs FA".into(), summary: Sealed("s".into()), body: Sealed("b".into()) })
    }
    fn on_screen(h: &mut Hub, now: u64) -> Vec<Out> { h.handle(now, SessionId(C), ClientMsg::Receipt { pkg: "p1".into(), stage: Stage::OnScreen }) }
    fn accept(h: &mut Hub, now: u64) -> Vec<Out> { h.handle(now, SessionId(C), ClientMsg::Accept { pkg: "p1".into(), chat: "Telas do FA".into() }) }
    fn failed(reason: FailReason, in_mailbox: bool) -> ServerMsg { ServerMsg::Pairing { pkg: "p1".into(), state: PairState::Failed { reason, in_mailbox } } }
    fn both_got(out: &[Out], m: &ServerMsg) -> bool { to_session(out, V).contains(&m) && to_session(out, C).contains(&m) }
    fn fill_conns(h: &mut Hub, email: &str) {
        for i in 0..proto::timing::MAX_CONNS { h.store.put_conn(&Conn { id: format!("{email}{i}"), a: email.into(), a_chat: "x".into(), b: format!("z{i}@m.com"), b_chat: "y".into() }); }
    }

    #[test]
    fn pairing_happy_path_creates_one_conn_for_both() {
        let mut h = two();
        let out = ask(&mut h, "p1", 10);
        assert!(matches!(to_session(&out, C)[..], [ServerMsg::Incoming { kind: Kind::Pairing, .. }]));
        assert_eq!(to_session(&out, V), vec![&ServerMsg::Pairing { pkg: "p1".into(), state: PairState::Calling }]);
        let out = h.handle(20, SessionId(C), ClientMsg::Receipt { pkg: "p1".into(), stage: Stage::Delivered });
        assert_eq!(to_session(&out, V), vec![&ServerMsg::Pairing { pkg: "p1".into(), state: PairState::Delivered }]);
        let out = on_screen(&mut h, 30);
        assert!(both_got(&out, &ServerMsg::Pairing { pkg: "p1".into(), state: PairState::OnScreen { remaining_ms: 120_000 } }));
        let out = accept(&mut h, 29_030);
        let [ServerMsg::Pairing { state: PairState::Paired { conn }, .. }] = &to_session(&out, V)[..] else { panic!("{out:?}") };
        assert_eq!((conn.a.as_str(), conn.a_chat.as_str(), conn.b.as_str(), conn.b_chat.as_str()), ("v@m.com", "Docs FA", "c@m.com", "Telas do FA"));
        assert!(both_got(&out, &ServerMsg::Pairing { pkg: "p1".into(), state: PairState::Paired { conn: conn.clone() } }));
        assert_eq!(h.store.conns_of("v@m.com"), vec![conn.clone()]);
        assert_eq!(h.store.conns_of("c@m.com"), vec![conn.clone()]);
    }

    #[test]
    fn sender_at_three_conns_gets_limit() {
        let mut h = two(); fill_conns(&mut h, "v@m.com");
        let out = ask(&mut h, "p1", 10);
        assert_eq!(to_session(&out, V), vec![&failed(FailReason::Limit, false)]);
        assert!(to_session(&out, C).is_empty());
    }

    #[test]
    fn offline_target_fails_fast() {
        let mut h = two(); h.disconnect(5, SessionId(C));
        assert_eq!(to_session(&ask(&mut h, "p1", 10), V), vec![&failed(FailReason::Offline, true)]);
    }

    #[test]
    fn dnd_target_gets_it_in_mailbox() {
        let mut h = two(); h.handle(1, SessionId(C), ClientMsg::SetStatus { status: Status::Dnd });
        let out = ask(&mut h, "p1", 10);
        assert_eq!(to_session(&out, V), vec![&failed(FailReason::Dnd, true)]);
        assert!(to_session(&out, C).is_empty());
        assert_eq!(h.store.mailbox("c@m.com")[0].kind, Kind::Pairing);
    }

    #[test]
    fn busy_target_fails_busy() {
        let mut h = two(); ask(&mut h, "p1", 10);
        let out = h.handle(20, SessionId(C), ClientMsg::Busy { pkg: "p1".into() });
        assert_eq!(out, vec![Out::To(SessionId(V), failed(FailReason::Busy, true))]);
    }

    #[test]
    fn no_on_screen_within_10s_is_not_shown() {
        let mut h = two(); ask(&mut h, "p1", 0);
        beat(&mut h, 9_000);
        assert!(h.tick(10_000).is_empty());
        assert!(both_got(&h.tick(10_001), &failed(FailReason::NotShown, true)));
    }

    #[test]
    fn accept_inside_grace_still_pairs() {
        let mut h = two(); ask(&mut h, "p1", 0); on_screen(&mut h, 100);
        let out = accept(&mut h, 100 + 121_999);
        assert!(matches!(to_session(&out, C)[..], [ServerMsg::Pairing { state: PairState::Paired { .. }, .. }]));
    }

    #[test]
    fn accept_after_grace_is_no_answer_even_before_tick() {
        let mut h = two(); ask(&mut h, "p1", 0); on_screen(&mut h, 100);
        let out = accept(&mut h, 100 + 122_001);
        assert!(both_got(&out, &failed(FailReason::NoAnswer, true)));
        assert!(h.store.conns_of("c@m.com").is_empty());
    }

    #[test]
    fn deadline_passes_without_accept() {
        let mut h = two(); ask(&mut h, "p1", 0); on_screen(&mut h, 100);
        for t in (3_000..=123_000).step_by(3_000) { beat(&mut h, t); }
        assert!(both_got(&h.tick(100 + 122_001), &failed(FailReason::NoAnswer, true)));
        // nobody lost it: it waits in the mailbox (Alice, 18/11: "deixa na caixa postal")
        assert_eq!(h.store.mailbox("c@m.com")[0].kind, Kind::Pairing);
    }

    #[test]
    fn target_at_three_conns_cannot_accept() {
        let mut h = two(); fill_conns(&mut h, "c@m.com");
        ask(&mut h, "p1", 0); on_screen(&mut h, 100);
        assert!(both_got(&accept(&mut h, 200), &failed(FailReason::Limit, false)));
    }

    #[test]
    fn sender_kicked_during_pending_fails_offline_for_target() {
        let mut h = two(); ask(&mut h, "p1", 0);
        let out = h.connect(50, SessionId(9), "v@m.com");
        assert!(to_session(&out, C).contains(&&failed(FailReason::Offline, false)));
    }

    #[test]
    fn a_late_accept_finds_it_in_the_mailbox_once() {
        let mut h = two(); ask(&mut h, "p1", 0); on_screen(&mut h, 100);
        accept(&mut h, 100 + 122_001);
        assert_eq!(h.store.mailbox("c@m.com").len(), 1);
        // already there: asking again does not duplicate it
        let out = h.handle(130_000, SessionId(V), ClientMsg::ToMailbox { pkg: "p1".into() });
        assert!(!to_session(&out, V).contains(&&ServerMsg::Sent { pkg: "p1".into(), to_mailbox: true }));
        assert_eq!(h.store.mailbox("c@m.com").len(), 1);
    }

    #[test]
    fn accepting_from_mailbox_has_no_deadline() {
        let mut h = two(); h.handle(1, SessionId(C), ClientMsg::SetStatus { status: Status::Dnd });
        ask(&mut h, "p1", 10);
        h.handle(600_000, SessionId(C), ClientMsg::OpenMail { pkg: "p1".into() });
        let out = accept(&mut h, 600_010);
        assert!(matches!(to_session(&out, C)[..], [ServerMsg::Pairing { state: PairState::Paired { .. }, .. }]));
        assert_eq!(h.store.conns_of("v@m.com").len(), 1);
    }

    #[test]
    fn sender_limit_is_rechecked_at_accept() {
        let mut h = two();
        for i in 0..proto::timing::MAX_CONNS - 1 { h.store.put_conn(&Conn { id: format!("k{i}"), a: "v@m.com".into(), a_chat: "x".into(), b: format!("z{i}@m.com"), b_chat: "y".into() }); }
        join(&mut h, 3, "d@m.com", 0);
        ask(&mut h, "p1", 0);
        h.handle(0, SessionId(V), ClientMsg::Send { pkg: "p2".into(), to: "d@m.com".into(), kind: Kind::Pairing, from_chat: "x".into(), summary: Sealed("s".into()), body: Sealed("b".into()) });
        accept(&mut h, 10);
        let out = h.handle(20, SessionId(3), ClientMsg::Accept { pkg: "p2".into(), chat: "c".into() });
        assert!(to_session(&out, V).contains(&&ServerMsg::Pairing { pkg: "p2".into(), state: PairState::Failed { reason: FailReason::Limit, in_mailbox: false } }));
        assert_eq!(h.store.conns_of("v@m.com").len(), proto::timing::MAX_CONNS);
    }

    #[test]
    fn a_live_package_id_cannot_be_reused() {
        let mut h = two(); join(&mut h, 3, "d@m.com", 0);
        ask(&mut h, "p1", 0);
        let out = h.handle(5, SessionId(3), ClientMsg::Send { pkg: "p1".into(), to: "c@m.com".into(), kind: Kind::Pairing, from_chat: "x".into(), summary: Sealed("s".into()), body: Sealed("b".into()) });
        assert_eq!(out, vec![Out::To(SessionId(3), ServerMsg::Error { code: "dup_pkg".into() })]);
        on_screen(&mut h, 10);
        assert!(matches!(to_session(&accept(&mut h, 20), V)[..], [ServerMsg::Pairing { state: PairState::Paired { .. }, .. }]));
    }

    #[test]
    fn pairing_chats_already_linked_reuses_their_connection() {
        let mut h = two();
        h.store.put_conn(&Conn { id: "k0".into(), a: "c@m.com".into(), a_chat: "Telas do FA".into(), b: "v@m.com".into(), b_chat: "Docs FA".into() });
        fill_conns(&mut h, "v@m.com");
        ask(&mut h, "p1", 0); on_screen(&mut h, 100);
        let out = accept(&mut h, 200);
        let [ServerMsg::Pairing { state: PairState::Paired { conn }, .. }] = &to_session(&out, V)[..] else { panic!("{out:?}") };
        assert_eq!(conn.id, "k0", "the existing link, even at the limit");
        assert_eq!(h.store.conns_of("c@m.com").len(), 1);
    }
}
