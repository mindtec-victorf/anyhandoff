//! Every rule of the tray app as plain state: daemon events and user actions in, daemon requests out.
//! Times are seconds on the UI clock.
use std::collections::VecDeque;

use local::{ConnView, LocalChat, LocalEvent, LocalReq, MailView};
use proto::msg::{Kind, PairState};

use crate::contacts::Contacts;

const PILL_SECS: f64 = 2.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayState { Out, Idle, Live, Mail, Ink }

#[derive(Clone, Debug, PartialEq)]
pub struct Request { pub pkg: String, pub from: String, pub from_chat: String, pub summary: String, pub files: usize, pub from_mailbox: bool, pub kind: Kind }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab { Conns, Mail }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginStep { Email, Code }

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Hidden,
    Incoming { req: Request, deadline: Option<f64>, hover: bool },
    PickChat { req: Request, deadline: Option<f64>, chats: Vec<LocalChat>, query: String },
    Panel { tab: Tab },
    Calling { pkg: String, peer: String, state: PairState },
    Login { step: LoginStep, email: String, code: String, error: Option<String> },
    Compose { files: Vec<String>, note: String, to: String, error: Option<String> },
    Settings,
    Pill { text: String, until: f64 },
    Disconnected,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    TrayClick, Accept, Ignore, Pick(usize), Query(String), Tab(Tab), EndConn(String), OpenMail(String), DiscardMail(String),
    MenuNewSend, MenuSettings, MenuSignOut, MenuSignIn, LoginEmail(String), LoginCode(String), SetDnd(bool),
    AddFiles(Vec<String>), Note(String), To(String), Send, ToggleFav(String), Close,
}

pub fn empty_hint() -> &'static str { "Nenhum chat aberto — abra um e peça \"pega o pacote\"" }

pub struct Ui {
    pub screen: Screen,
    pub email: Option<String>,
    pub dnd: bool,
    pub conns: Vec<ConnView>,
    pub mailbox: Vec<MailView>,
    pub mailbox_count: usize,
    pub contacts: Contacts,
    pub up: bool,
    queue: VecDeque<Request>,
}

impl Ui {
    pub fn new(contacts: Contacts) -> Ui {
        Ui { screen: Screen::Hidden, email: None, dnd: false, conns: vec![], mailbox: vec![], mailbox_count: 0, contacts, up: false, queue: VecDeque::new() }
    }

    pub fn tray(&self) -> TrayState {
        if !self.up || self.email.is_none() { return TrayState::Out; }
        if matches!(self.screen, Screen::Incoming { .. } | Screen::PickChat { .. }) { return TrayState::Ink; }
        if self.mailbox_count > 0 { return TrayState::Mail; }
        if !self.conns.is_empty() { return TrayState::Live; }
        TrayState::Idle
    }

    pub fn connected(&mut self, up: bool) {
        self.up = up;
        self.screen = if up { Screen::Hidden } else { Screen::Disconnected };
    }

    /// Whether a received request (or its chat list) holds the screen.
    fn busy_with_request(&self) -> bool { matches!(self.screen, Screen::Incoming { .. } | Screen::PickChat { .. }) }

    fn current_pkg(&self) -> Option<&str> {
        match &self.screen { Screen::Incoming { req, .. } | Screen::PickChat { req, .. } => Some(&req.pkg), _ => None }
    }

    pub(crate) fn pill(&mut self, text: impl Into<String>, now: f64) { self.screen = Screen::Pill { text: text.into(), until: now + PILL_SECS }; }

    /// Shows the next waiting request, if any; returns what showing it asks of the daemon.
    fn next(&mut self) -> Vec<LocalReq> {
        match self.queue.pop_front() { Some(req) => self.show(req), None => { self.screen = Screen::Hidden; vec![] } }
    }

    fn show(&mut self, req: Request) -> Vec<LocalReq> {
        let out = if req.kind == Kind::Pairing && !req.from_mailbox { vec![LocalReq::OnScreen { pkg: req.pkg.clone() }] } else { vec![] };
        self.screen = Screen::Incoming { req, deadline: None, hover: false };
        out
    }

    pub fn on_event(&mut self, ev: LocalEvent, now: f64) -> Vec<LocalReq> {
        match ev {
            LocalEvent::State { email, dnd, conns, mailbox } => { self.email = email; self.dnd = dnd; self.conns = conns; self.mailbox_count = mailbox; vec![] }
            LocalEvent::Incoming { pkg, from, from_chat, kind, summary, files, from_mailbox } => {
                let req = Request { pkg, from, from_chat, summary, files, from_mailbox, kind };
                if self.busy_with_request() { self.queue.push_back(req); vec![] } else { self.show(req) }
            }
            LocalEvent::Pairing { pkg, peer: None, state } if self.current_pkg() == Some(pkg.as_str()) => {
                match state {
                    PairState::OnScreen { remaining_ms } => {
                        let d = now + remaining_ms as f64 / 1000.0;
                        if let Screen::Incoming { deadline, .. } | Screen::PickChat { deadline, .. } = &mut self.screen { *deadline = Some(d); }
                        vec![]
                    }
                    PairState::Failed { .. } => { self.pill("O tempo acabou", now); vec![] }
                    _ => vec![],
                }
            }
            LocalEvent::Chats { chats } => {
                if let Screen::PickChat { chats: c, .. } = &mut self.screen { *c = chats; }
                vec![]
            }
            LocalEvent::Delivered { chat, .. } => { self.pill(format!("Entregue em {chat}"), now); vec![] }
            _ => vec![],
        }
    }

    pub fn act(&mut self, a: Action, now: f64) -> Vec<LocalReq> {
        match a {
            Action::Accept => match std::mem::replace(&mut self.screen, Screen::Hidden) {
                Screen::Incoming { req, deadline, .. } => { self.screen = Screen::PickChat { req, deadline, chats: vec![], query: String::new() }; vec![LocalReq::ListChats] }
                other => { self.screen = other; vec![] }
            },
            Action::Pick(i) => {
                let Screen::PickChat { req, deadline, chats, .. } = &self.screen else { return vec![] };
                if deadline.is_some_and(|d| now > d) { return vec![]; }
                let Some(chat) = chats.get(i).map(|c| c.name.clone()) else { return vec![] };
                let pkg = req.pkg.clone();
                let mut out = vec![LocalReq::Accept { pkg, chat }];
                out.extend(self.next());
                out
            }
            Action::Query(q) => { if let Screen::PickChat { query, .. } = &mut self.screen { *query = q; } vec![] }
            Action::Ignore => if self.busy_with_request() { self.next() } else { vec![] },
            _ => vec![],
        }
    }

    pub fn tick(&mut self, now: f64) -> Vec<LocalReq> {
        match &self.screen {
            Screen::Incoming { deadline: Some(d), .. } | Screen::PickChat { deadline: Some(d), .. } if now > *d => { self.pill("O tempo acabou", now); vec![] }
            Screen::Pill { until, .. } if now > *until => self.next(),
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use local::{LocalChat, LocalEvent, LocalReq};
    use proto::msg::{Kind, PairState};

    use super::*;
    use crate::contacts::Contacts;

    fn incoming(pkg: &str, kind: Kind) -> LocalEvent {
        LocalEvent::Incoming { pkg: pkg.into(), from: "v@m.com".into(), from_chat: "Docs FA".into(), kind, summary: "Vamos colaborar".into(), files: 1, from_mailbox: false }
    }
    fn chats(names: &[&str]) -> LocalEvent { LocalEvent::Chats { chats: names.iter().map(|n| LocalChat { name: (*n).into(), session_id: (*n).into(), busy: false }).collect() } }
    fn online() -> Ui {
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![], mailbox: 0 }, 0.0);
        u
    }
    fn is_accept(r: &LocalReq) -> bool { matches!(r, LocalReq::Accept { .. }) }

    #[test]
    fn an_incoming_pairing_opens_the_box_and_says_on_screen() {
        let mut u = online();
        assert_eq!(u.on_event(incoming("p1", Kind::Pairing), 1.0), vec![LocalReq::OnScreen { pkg: "p1".into() }]);
        assert!(matches!(u.screen, Screen::Incoming { .. }));
        assert_eq!(u.tray(), TrayState::Ink);
    }

    #[test]
    fn the_countdown_comes_from_the_relay() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Pairing), 1.0);
        u.on_event(LocalEvent::Pairing { pkg: "p1".into(), peer: None, state: PairState::OnScreen { remaining_ms: 30_000 } }, 10.0);
        assert!(matches!(u.screen, Screen::Incoming { deadline: Some(d), .. } if (d - 40.0).abs() < 1e-9));
    }

    #[test]
    fn accept_then_pick_sends_accept_with_the_chat_name() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Pairing), 1.0);
        assert_eq!(u.act(Action::Accept, 2.0), vec![LocalReq::ListChats]);
        u.on_event(chats(&["Docs FA", "Telas"]), 2.1);
        assert_eq!(u.act(Action::Pick(1), 3.0), vec![LocalReq::Accept { pkg: "p1".into(), chat: "Telas".into() }]);
    }

    #[test]
    fn nothing_is_accepted_without_a_click() {
        let mut u = online();
        let mut all = vec![];
        all.extend(u.on_event(incoming("p1", Kind::Pairing), 1.0));
        all.extend(u.on_event(LocalEvent::Pairing { pkg: "p1".into(), peer: None, state: PairState::OnScreen { remaining_ms: 30_000 } }, 1.5));
        all.extend(u.on_event(chats(&["Docs FA"]), 2.0));
        for t in 0..40 { all.extend(u.tick(2.0 + t as f64)); }
        assert!(!all.iter().any(is_accept), "{all:?}");
    }

    #[test]
    fn time_running_out_on_the_chat_list_closes_without_accepting() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Pairing), 1.0);
        u.on_event(LocalEvent::Pairing { pkg: "p1".into(), peer: None, state: PairState::OnScreen { remaining_ms: 30_000 } }, 1.0);
        u.act(Action::Accept, 2.0);
        u.on_event(chats(&["Docs FA"]), 2.0);
        u.tick(31.1);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "O tempo acabou"));
        assert_eq!(u.act(Action::Pick(0), 31.2), vec![]);
    }

    #[test]
    fn a_second_request_waits_its_turn() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Pairing), 1.0);
        assert_eq!(u.on_event(incoming("p2", Kind::Loose), 1.5), vec![]);
        assert!(matches!(&u.screen, Screen::Incoming { req, .. } if req.pkg == "p1"));
        u.act(Action::Ignore, 2.0);
        assert!(matches!(&u.screen, Screen::Incoming { req, .. } if req.pkg == "p2"));
    }

    #[test]
    fn no_open_chat_says_how_to_take_it_later() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Loose), 1.0);
        u.act(Action::Accept, 2.0);
        u.on_event(chats(&[]), 2.0);
        assert!(matches!(&u.screen, Screen::PickChat { chats, .. } if chats.is_empty()));
        assert_eq!(empty_hint(), "Nenhum chat aberto — abra um e peça \"pega o pacote\"");
    }

    #[test]
    fn daemon_gone_shows_disconnected() {
        let mut u = online();
        u.connected(false);
        assert!(matches!(u.screen, Screen::Disconnected));
        assert_eq!(u.tray(), TrayState::Out);
        u.connected(true);
        assert!(matches!(u.screen, Screen::Hidden));
    }

    #[test]
    fn tray_state_priority() {
        let mut u = Ui::new(Contacts::default());
        assert_eq!(u.tray(), TrayState::Out);
        u.connected(true);
        let conn = local::ConnView { id: "k".into(), peer: "v@m.com".into(), peer_chat: "x".into(), my_chat: "y".into() };
        u.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![conn.clone()], mailbox: 2 }, 0.0);
        assert_eq!(u.tray(), TrayState::Mail);
        u.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![conn], mailbox: 0 }, 0.0);
        assert_eq!(u.tray(), TrayState::Live);
        u.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![], mailbox: 0 }, 0.0);
        assert_eq!(u.tray(), TrayState::Idle);
    }
}
