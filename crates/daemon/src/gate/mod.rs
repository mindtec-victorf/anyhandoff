//! The daemon's core: a pure state machine. Local requests and relay messages in, actions out.
use std::collections::HashMap;
use std::sync::Arc;

use local::{ConnView, LocalEvent, LocalReq, PackageBody};
use proto::msg::{ClientMsg, Kind, ServerMsg};
use proto::seal::KeyPair;

use crate::ports::Agents;
use crate::store::{DaemonState, DaemonStore};

mod send;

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
}

impl Gate {
    pub fn new(store: DaemonStore, agents: Arc<dyn Agents>) -> Gate {
        let keys = store.keys();
        let state = store.state();
        let email = store.config().email;
        Gate { store, keys, agents, email, dnd: false, mailbox: 0, state, pubkeys: HashMap::new(), waiting_key: HashMap::new(), origin: HashMap::new() }
    }

    pub fn on_local(&mut self, req: LocalReq) -> Vec<Action> {
        match req {
            LocalReq::SetDnd { on } => self.set_dnd(on),
            LocalReq::Pair { to, summary, message, files, my_chat } => self.request(to, Kind::Pairing, my_chat, summary, message, files),
            LocalReq::SendLoose { to, message, files } => {
                let summary = if message.is_empty() { format!("{} arquivos", files.len()) } else { message.chars().take(80).collect() };
                self.request(to, Kind::Loose, "Handoff".into(), summary, message, files)
            }
            LocalReq::Conns => vec![Action::Ui(self.state_event())],
            _ => vec![Action::Ui(LocalEvent::Error { code: "unsupported".into() })],
        }
    }

    pub fn on_relay(&mut self, msg: ServerMsg) -> Vec<Action> {
        match msg {
            ServerMsg::Pubkey { email, pubkey } => self.got_pubkey(email, pubkey),
            ServerMsg::Pairing { pkg, state } => self.pairing_update(pkg, state),
            ServerMsg::Sent { pkg, to_mailbox } => vec![Action::Ui(LocalEvent::Sent { pkg, to_mailbox })],
            ServerMsg::Error { code } => vec![Action::Ui(LocalEvent::Error { code })],
            _ => vec![],
        }
    }

    pub fn on_delivery(&mut self, _pkg: Option<String>, _chat: String, _result: Result<(), String>) -> Vec<Action> { vec![] }

    pub(crate) fn state_event(&self) -> LocalEvent {
        let me = self.email.clone().unwrap_or_default();
        let conns = self.state.conns.iter().map(|l| {
            let (peer, peer_chat) = if l.conn.a == me { (&l.conn.b, &l.conn.b_chat) } else { (&l.conn.a, &l.conn.a_chat) };
            ConnView { id: l.conn.id.clone(), peer: peer.clone(), peer_chat: peer_chat.clone(), my_chat: l.my_chat.clone() }
        }).collect();
        LocalEvent::State { email: self.email.clone(), dnd: self.dnd, conns, mailbox: self.mailbox }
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
    pub fn gate() -> (tempfile::TempDir, Gate) {
        let dir = tempfile::tempdir().unwrap();
        let store = DaemonStore::new(Paths::new(dir.path().join("h"))).unwrap();
        store.set_config(&Config { email: Some("v@m.com".into()), ..Config::default() });
        let g = Gate::new(store, Arc::new(FakeAgents::with(&["Docs FA", "Telas do FA"])));
        (dir, g)
    }
}
