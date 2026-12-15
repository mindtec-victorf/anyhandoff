//! Every message on the wire. JSON, tagged by `t`.
use serde::{Deserialize, Serialize};

use crate::seal::Sealed;

pub type Email = String;
pub type PkgId = String;
pub type ConnId = String;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status { Available, Dnd }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind { Loose, Pairing }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stage { Delivered, OnScreen }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailReason { Offline, Busy, Dnd, NotShown, NoAnswer, Limit, Cancelled }

/// Two chats linked after an accepted pairing: `a` asked, `b` accepted.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Conn { pub id: ConnId, pub a: Email, pub a_chat: String, pub b: Email, pub b_chat: String }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "s", rename_all = "snake_case")]
pub enum PairState {
    Calling,
    Delivered,
    OnScreen { remaining_ms: u64 },
    Paired { conn: Conn },
    Failed { reason: FailReason, in_mailbox: bool },
}

/// Someone online in the same company, as the contact list shows them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Person { pub email: Email, pub status: Status }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LoginBy { Email, Host }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RelayInfo { pub service: String, pub version: String, pub login: LoginBy, pub restricted: bool, pub programs: usize, #[serde(default)] pub own_build: bool }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MailItem { pub pkg: PkgId, pub from: Email, pub from_chat: String, pub kind: Kind, pub summary: Sealed, pub body: Sealed, pub at_ms: u64 }

/// Client → relay. `summary` is the short intent line, sealed apart so the box can show it before the body opens.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello { pubkey: String, status: Status },
    Heartbeat,
    SetStatus { status: Status },
    PubkeyOf { email: Email },
    Send { pkg: PkgId, to: Email, kind: Kind, from_chat: String, summary: Sealed, body: Sealed },
    Receipt { pkg: PkgId, stage: Stage },
    Busy { pkg: PkgId },
    Accept { pkg: PkgId, chat: String },
    ToMailbox { pkg: PkgId },
    FetchMailbox,
    OpenMail { pkg: PkgId },
    DiscardMail { pkg: PkgId },
    /// The sender takes back a package still waiting in `to`'s mailbox (spec §12: discard or mailbox).
    Recall { pkg: PkgId, to: Email },
    /// Who of my company is online now.
    Directory,
    /// Whether I show up in my colleagues' directory (default: yes).
    SetVisible { visible: bool },
    Peer { conn: ConnId, text: Sealed, #[serde(default, skip_serializing_if = "Option::is_none")] files: Option<Sealed> },
    Park { conn: ConnId, pkg: PkgId, summary: Sealed, body: Sealed },
    End { conn: ConnId },
    Ping { conn: ConnId },
    Expect { bytes: u64 },
}

/// Relay → client.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    Welcome { email: Email, conns: Vec<Conn> },
    Kicked,
    Pubkey { email: Email, pubkey: Option<String> },
    Incoming { pkg: PkgId, from: Email, from_chat: String, kind: Kind, summary: Sealed, body: Sealed, from_mailbox: bool },
    Sent { pkg: PkgId, to_mailbox: bool },
    Pairing { pkg: PkgId, state: PairState },
    Mailbox { items: Vec<MailItem> },
    Peer { conn: ConnId, from: Email, text: Sealed, #[serde(default, skip_serializing_if = "Option::is_none")] files: Option<Sealed> },
    Ended { conn: ConnId },
    /// Whether a `Recall` took the package back (false: not there anymore, or not yours).
    Recalled { pkg: PkgId, ok: bool },
    /// Colleagues online now: same corporate domain, visible, at most 20, by email.
    Directory { people: Vec<Person> },
    Pong { conn: ConnId, online: bool },
    Error { code: String },
    Expect { bytes: u64 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_msg_round_trips() {
        let m = ClientMsg::Accept { pkg: "p1".into(), chat: "Telas do FA".into() };
        let s = serde_json::to_string(&m).unwrap();
        assert_eq!(s, r#"{"t":"accept","pkg":"p1","chat":"Telas do FA"}"#);
        assert_eq!(serde_json::from_str::<ClientMsg>(&s).unwrap(), m);
    }

    #[test]
    fn pairing_failed_round_trips() {
        let m = ServerMsg::Pairing { pkg: "p1".into(), state: PairState::Failed { reason: FailReason::NotShown, in_mailbox: false } };
        let back: ServerMsg = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(back, m);
    }
}
