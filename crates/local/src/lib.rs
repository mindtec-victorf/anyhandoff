//! What the tray app and the MCP server say to the daemon, and the sealed package body.
pub mod claude;
pub mod discover;
pub mod prompt;

fn yes() -> bool { true }

use proto::msg::{Kind, PairState};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FileBlob { pub name: String, pub data_b64: String }

/// Sealed into `ClientMsg::Send.body`; the summary is sealed apart as plain UTF-8.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PackageBody { pub message: String, pub files: Vec<FileBlob> }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
/// `app`: a Claude Desktop chat (otherwise a terminal one); older daemons leave it out.
pub struct LocalChat { pub name: String, pub session_id: String, pub busy: bool, #[serde(default)] pub app: bool }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ConnView { pub id: String, pub peer: String, pub peer_chat: String, pub my_chat: String, #[serde(default)] pub code: String }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MailView { pub pkg: String, pub from: String, pub from_chat: String, pub kind: Kind, pub summary: String, pub at_ms: u64 }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum LocalReq {
    Login { email: String },
    Code { email: String, code: String },
    Logout,
    SetDnd { on: bool },
    ListChats,
    OnScreen { pkg: String },
    Busy { pkg: String },
    Accept { pkg: String, chat: String },
    SendLoose { to: String, message: String, files: Vec<String> },
    /// `new`: open another connection even when this chat already talks to `to` (else the open one is used).
    Pair { to: String, summary: String, message: String, files: Vec<String>, my_chat: String, #[serde(default)] new: bool },
    ToMailbox { pkg: String },
    Discard { pkg: String },
    FetchMailbox,
    OpenMail { pkg: String },
    DiscardMail { pkg: String },
    /// Take back a package still in `to`'s mailbox (the failed call's "Descartar").
    Recall { pkg: String, to: String },
    /// Who of my company is online now.
    Directory,
    /// Use another relay (found on the network): signs out, as accounts belong to a relay.
    SetRelay { url: String },
    /// Show up (or not) in colleagues' directory; kept across restarts.
    SetVisible { visible: bool },
    Say { conn: String, text: String },
    End { conn: String },
    Conns,
    Take { from: Option<String>, my_chat: String },
    Ping { conn: String },
    SetPaused { on: bool },
    /// Deliver mailbox item `pkg` into the local chat `chat` (a name or a session id), taking it off the mailbox.
    MailTo { pkg: String, chat: String },
    ReadMail { pkg: String },
    /// Move this side of `conn` to the local chat `chat` (a name or a session id).
    Rechat { conn: String, chat: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum LocalEvent {
    /// `visible`: shown in colleagues' directory ("Aparecer nas sugestões da empresa").
    State { email: Option<String>, dnd: bool, conns: Vec<ConnView>, mailbox: usize, #[serde(default = "yes")] visible: bool, #[serde(default)] paused: bool },
    CodeSent,
    LoginError { code: String },
    Incoming { pkg: String, from: String, from_chat: String, kind: Kind, summary: String, files: usize, from_mailbox: bool },
    Chats { chats: Vec<LocalChat> },
    /// `peer` is set on the side that asked (the UI shows "Chamando <peer>…"); the receiving side knows it from Incoming.
    Pairing { pkg: String, peer: Option<String>, state: PairState },
    Sent { pkg: String, to_mailbox: bool },
    Mailbox { items: Vec<MailView> },
    Delivered { pkg: String, chat: String },
    DeliveryFailed { pkg: String, reason: String },
    Taken { pkg: String, from: String, summary: String, message: String, paths: Vec<String> },
    Ok,
    /// Whether the recall took the package back.
    Recalled { pkg: String, ok: bool },
    /// A pairing request went through the connection already open with that person instead.
    Reused { conn: String },
    /// Colleagues online now (the answer to `LocalReq::Directory`).
    Directory { people: Vec<proto::msg::Person> },
    PeerState { conn: String, online: bool },
    /// Whether the chat on the other side of `conn` is open to receive (the answer to a `Ping` once the peer is online).
    PeerChat { conn: String, open: bool },
    Error { code: String },
}

/// Whether `ev` answers `req`; other events (state broadcasts, pairings) are skipped. `end`, `conns` and `rechat` answer
/// with the state; `say` and `ping` only with the relay's `PeerState` or an error; `fetch_mailbox` with the mailbox;
/// `mail_to` with the delivery of that package; `read_mail` with that package taken. A `ping` that finds the peer online is answered again by `PeerChat`.
pub fn answers(req: &LocalReq, ev: &LocalEvent) -> bool {
    let peer = matches!(req, LocalReq::Say { .. } | LocalReq::Ping { .. });
    match (req, ev) {
        (_, LocalEvent::Error { .. }) => true,
        (LocalReq::MailTo { pkg, .. }, LocalEvent::Delivered { pkg: p, .. } | LocalEvent::DeliveryFailed { pkg: p, .. }) => p == pkg,
        (LocalReq::MailTo { .. }, _) => false,
        (LocalReq::ReadMail { pkg }, LocalEvent::Taken { pkg: p, .. }) => p == pkg,
        (LocalReq::ReadMail { .. }, _) => false,
        (LocalReq::FetchMailbox, LocalEvent::Mailbox { .. }) => true,
        (LocalReq::Ping { conn }, LocalEvent::PeerChat { conn: c, .. }) => c == conn,
        (_, LocalEvent::PeerState { .. }) => peer,
        (_, LocalEvent::Ok | LocalEvent::Taken { .. } | LocalEvent::Reused { .. }) => !peer,
        (_, LocalEvent::State { .. }) => matches!(req, LocalReq::End { .. } | LocalReq::Conns | LocalReq::Rechat { .. }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_req_round_trips() {
        let r = LocalReq::Accept { pkg: "p1".into(), chat: "Telas do FA".into() };
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(s, r#"{"t":"accept","pkg":"p1","chat":"Telas do FA"}"#);
        assert_eq!(serde_json::from_str::<LocalReq>(&s).unwrap(), r);
    }

    #[test]
    fn read_mail_is_answered_only_by_that_package_taken() {
        let r = LocalReq::ReadMail { pkg: "p1".into() };
        let taken = |pkg: &str| LocalEvent::Taken { pkg: pkg.into(), from: "c@m.com".into(), summary: "s".into(), message: "m".into(), paths: vec![] };
        assert!(answers(&r, &taken("p1")));
        assert!(!answers(&r, &taken("p2")));
        assert!(!answers(&r, &LocalEvent::Ok));
        assert!(answers(&r, &LocalEvent::Error { code: "offline".into() }));
    }

    #[test]
    fn package_body_round_trips() {
        let b = PackageBody { message: "oi".into(), files: vec![FileBlob { name: "tela.png".into(), data_b64: "AAEC".into() }] };
        assert_eq!(serde_json::from_str::<PackageBody>(&serde_json::to_string(&b).unwrap()).unwrap(), b);
    }

    #[test]
    fn recall_travels_as_json() {
        let r = LocalReq::Recall { pkg: "p1".into(), to: "c@m.com".into() };
        assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"t":"recall","pkg":"p1","to":"c@m.com"}"#);
        let e: LocalEvent = serde_json::from_str(r#"{"t":"recalled","pkg":"p1","ok":true}"#).unwrap();
        assert_eq!(e, LocalEvent::Recalled { pkg: "p1".into(), ok: true });
    }
}
