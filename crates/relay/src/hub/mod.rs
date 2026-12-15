//! The relay's core: a pure state machine. Every call gets `now` in ms and returns what to send.
use std::collections::HashMap;
use std::sync::Arc;

use proto::msg::{ClientMsg, ServerMsg, Status};
use proto::timing::Timings;

use crate::store::Store;

mod presence;
mod conns;
mod pairing;
mod send;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SessionId(pub u64);

#[derive(Debug, PartialEq)]
pub enum Out { To(SessionId, ServerMsg), Close(SessionId) }

pub(crate) struct Sess { pub email: String, pub hello: bool, pub last_seen: u64, pub ip: Option<String>, pub busy_until: u64 }

impl Sess {
    /// Whether the session still counts as alive at `now`, given the relay's `offline_ms`.
    pub(crate) fn alive(&self, now: u64, offline_ms: u64) -> bool { now.saturating_sub(self.last_seen) <= offline_ms || now <= self.busy_until }
}

pub struct Hub {
    pub(crate) t: Timings,
    pub(crate) store: Arc<dyn Store>,
    pub(crate) sessions: HashMap<SessionId, Sess>,
    pub(crate) by_email: HashMap<String, SessionId>,
    pub(crate) status: HashMap<String, Status>,
    /// Who chose not to show up in their colleagues' directory (until they leave).
    pub(crate) hidden: std::collections::HashSet<String>,
    /// Pairing requests opened from the mailbox: pkg → (from, from_chat, to). Accepting them has no deadline.
    pub(crate) opened: HashMap<String, (String, String, String)>,
    pub(crate) pending: HashMap<String, pairing::Pending>,
    /// Pairings that failed in the last minute, kept so the sender can still leave them in the mailbox.
    pub(crate) failed: HashMap<String, (send::Package, u64)>,
    pub(crate) clock: u64,
    pub(crate) events: std::collections::VecDeque<crate::events::Event>,
}

pub(crate) fn err(sid: SessionId, code: &str) -> Out { Out::To(sid, ServerMsg::Error { code: code.into() }) }

impl Hub {
    pub fn new(t: Timings, store: Arc<dyn Store>) -> Hub {
        Hub { t, store, sessions: HashMap::new(), by_email: HashMap::new(), status: HashMap::new(), hidden: Default::default(), opened: HashMap::new(), pending: HashMap::new(), failed: HashMap::new(), clock: 0, events: Default::default() }
    }

    pub fn handle(&mut self, now: u64, sid: SessionId, msg: ClientMsg) -> Vec<Out> {
        self.clock = now;
        let Some(sess) = self.sessions.get_mut(&sid) else { return vec![] };
        sess.last_seen = now;
        sess.busy_until = match msg {
            ClientMsg::Expect { bytes } if sess.hello => now.saturating_add(bytes.min(2 * proto::timing::MAX_SEALED_BYTES as u64) * 1000 / proto::timing::MIN_UPLOAD_BYTES_PER_S),
            _ => 0,
        };
        if !sess.hello && !matches!(msg, ClientMsg::Hello { .. }) { return vec![err(sid, "hello_first")]; }
        let email = sess.email.clone();
        match msg {
            ClientMsg::Hello { pubkey, status } => self.hello(sid, &email, &pubkey, status),
            ClientMsg::Heartbeat | ClientMsg::Expect { .. } => vec![],
            ClientMsg::SetStatus { status } => { self.status.insert(email, status); vec![] }
            ClientMsg::SetVisible { visible } => { if visible { self.hidden.remove(&email); } else { self.hidden.insert(email); } vec![] }
            ClientMsg::Directory => vec![Out::To(sid, ServerMsg::Directory { people: self.directory(now, &email) })],
            ClientMsg::PubkeyOf { email: who } => self.pubkey_of(sid, &who),
            ClientMsg::Send { pkg, to, kind, from_chat, summary, body } =>
                self.send(now, sid, send::Package { pkg, from: email, to, kind, from_chat, summary, body }),
            ClientMsg::FetchMailbox => self.fetch_mailbox(sid, &email),
            ClientMsg::OpenMail { pkg } => self.open_mail(sid, &email, &pkg),
            ClientMsg::DiscardMail { pkg } => self.discard_mail(sid, &email, &pkg),
            ClientMsg::Recall { pkg, to } => self.recall(sid, &email, &pkg, &to),
            ClientMsg::Receipt { pkg, stage } => self.receipt(now, &email, &pkg, stage),
            ClientMsg::Busy { pkg } => self.busy(now, &email, &pkg),
            ClientMsg::Accept { pkg, chat } => self.accept(now, sid, &email, &pkg, chat),
            ClientMsg::ToMailbox { pkg } => self.to_mailbox(now, sid, &email, &pkg),
            ClientMsg::Peer { conn, text, files } => self.peer(sid, &email, &conn, text, files),
            ClientMsg::Park { conn, pkg, summary, body } => self.park(now, sid, &email, &conn, pkg, summary, body),
            ClientMsg::End { conn } => self.end(sid, &email, &conn),
            ClientMsg::Ping { conn } => self.ping(sid, &email, &conn),
        }
    }

    /// Queues one event for the Cloud, stamped with the time of the call being handled. When the queue already holds
    /// `events::MAX_WAITING` events, the oldest one is dropped.
    pub(crate) fn emit(&mut self, tipo: &'static str, email: &str, par: Option<&str>, bytes: usize) {
        if self.events.len() >= crate::events::MAX_WAITING { self.events.pop_front(); }
        self.events.push_back(crate::events::event(tipo, email, par, bytes, self.clock));
    }

    /// Takes every queued event, oldest first, leaving the queue empty.
    pub fn drain_events(&mut self) -> Vec<crate::events::Event> { self.events.drain(..).collect() }

    /// Puts back a batch the Cloud did not take, ahead of the events queued since, keeping at most
    /// `events::MAX_WAITING` by dropping the oldest.
    pub fn requeue_events(&mut self, batch: Vec<crate::events::Event>) {
        for e in batch.into_iter().rev() { self.events.push_front(e); }
        while self.events.len() > crate::events::MAX_WAITING { self.events.pop_front(); }
    }

    /// The live session of an email that said Hello, if any.
    pub(crate) fn session_of(&self, email: &str) -> Option<SessionId> {
        self.by_email.get(email).copied().filter(|sid| self.sessions.get(sid).is_some_and(|s| s.hello))
    }
}


#[cfg(test)]
pub(crate) mod testkit {
    use std::sync::Arc;

    use proto::msg::{ClientMsg, Status};
    use proto::seal::KeyPair;
    use proto::timing::Timings;

    use super::{Hub, Out, SessionId};
    use crate::store::MemStore;

    pub fn hub() -> Hub { Hub::new(Timings::default(), Arc::new(MemStore::default())) }

    /// connect + Hello with a fresh key; returns everything both calls produced.
    pub fn join(h: &mut Hub, sid: u64, email: &str, now: u64) -> Vec<Out> {
        let mut out = h.connect(now, SessionId(sid), email);
        out.extend(h.handle(now, SessionId(sid), ClientMsg::Hello { pubkey: KeyPair::generate().public_b64(), status: Status::Available }));
        out
    }

    /// Messages sent to one session.
    pub fn to_session(out: &[Out], sid: u64) -> Vec<&proto::msg::ServerMsg> {
        out.iter().filter_map(|o| match o { Out::To(s, m) if *s == SessionId(sid) => Some(m), _ => None }).collect()
    }
}
