//! Every rule of the tray app as plain state: daemon events and user actions in, daemon requests out.
//! Times are seconds on the UI clock.
use std::collections::VecDeque;

use local::{ConnView, LocalChat, LocalEvent, LocalReq, MailView};
use proto::msg::{FailReason, Kind, PairState, Person};

use crate::contacts::{Contacts, valid_email};

const PILL_SECS: f64 = 2.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayState { Out, Idle, Live, Mail, Ink }

#[derive(Clone, Debug, PartialEq)]
/// Hosting this network's relay from the tray (Configurações → Relay desta rede).
pub enum HostState { Off, Starting, On { url: String }, Failed(String) }

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateState { Unknown, Checking, Current { checked_at: f64 }, Available, Updating, Failed(String) }

/// A send waiting for its recipient (files and note), kept while the contact list is open.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft { pub files: Vec<String>, pub note: String }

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
    /// First start: how to keep the dot in sight (Windows hides new tray icons under "^").
    PinHint,
    /// The right-click menu, in the app's style: Novo envio, Contatos, Configurações, Sair.
    Menu,
    /// The prototype's contact list. With a `draft` it picks who a send goes to; without, it
    /// browses (from the menu) and a pick starts a send to them. `sel` is the highlighted row.
    Contacts { query: String, sel: usize, draft: Option<Draft> },
    Pill { text: String, until: f64 },
    /// Something takes a few seconds (a delivery into a chat): three dots and what it is, until it
    /// lands (then a pill) or `until` passes.
    Working { text: String, until: f64 },
    Disconnected,
    /// Relays that answered on the network: the person picks the one to use.
    FoundRelays { urls: Vec<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    SetHost(bool), HostUp(String), HostFailed(String), Copied(String), Discard, KeepInMailbox,
    TrayClick, TrayRightClick, MenuContacts, SendTo(String), ChooseContact, ContactQuery(String), ContactMove(i32), ContactPick(usize), Back, DropHover(bool), DropFiles(Vec<String>), Blur, Accept, Ignore, Hover(bool), SetHue(f32), Pick(usize), Query(String), Tab(Tab), EndConn(String), OpenMail(String), DiscardMail(String),
    MenuNewSend, MenuSettings, MenuSignOut, MenuSignIn, LoginEmail(String), LoginCode(String), LoginBack, SetDnd(bool),
    AddFiles(Vec<String>), Note(String), To(String), Send, ToggleFav(String), Close,
    /// "Procurar o Handoff na rede"; its answer: the relays found (none: ask for the invite).
    FindRelays, RelaysFound(Vec<String>), UseRelay(String), SetVisible(bool), SetPaused(bool),
    CheckUpdate, UpdateChecked(Result<bool, String>), StartUpdate,
    UpdateEnded(Result<bool, String>),
}

/// What the asking side reads when its pairing ends.
/// What a failed call offers, by reason (spec §12: the person chooses, case by case).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FailChoice { Discard, Mailbox, Cancel, SeeConns, Close }

pub fn fail_choices(screen: &Screen) -> Vec<FailChoice> {
    match screen {
        Screen::Calling { state: PairState::Failed { reason: FailReason::Limit, .. }, .. } => vec![FailChoice::Cancel, FailChoice::SeeConns],
        Screen::Calling { state: PairState::Failed { in_mailbox: true, .. }, .. } => vec![FailChoice::Discard, FailChoice::Mailbox],
        Screen::Calling { state: PairState::Failed { .. }, .. } => vec![FailChoice::Close],
        _ => vec![],
    }
}

/// The failed call's title and line, as the prototype words them.
pub fn fail_text(screen: &Screen) -> Option<(String, String)> {
    let Screen::Calling { peer, state: PairState::Failed { reason, .. }, .. } = screen else { return None };
    let n = crate::contacts::display_name(peer);
    let (t, l) = match reason {
        FailReason::Offline => (format!("{n} está offline"), "Tente de novo quando ele voltar".to_string()),
        FailReason::Busy => (format!("{n} está ocupado"), "Ele está em outra conversa".to_string()),
        FailReason::Dnd => (format!("{n} está ocupado"), "Em não perturbe".to_string()),
        FailReason::NotShown => (format!("Não chegou à tela de {n}"), "O app recebeu, mas não exibiu em 10 s".to_string()),
        FailReason::NoAnswer => (format!("{n} não respondeu"), "Ficou 2 min na tela; está na caixa postal dele".to_string()),
        FailReason::Limit => (format!("Limite de {} conexões", proto::timing::MAX_CONNS), "Encerre uma para parear".to_string()),
        FailReason::Cancelled => ("Pedido cancelado".to_string(), "O admin do time cancelou este pareamento".to_string()),
    };
    Some((t, l))
}

pub fn pairing_text(peer: &str, state: &PairState) -> Option<String> {
    match state {
        PairState::Paired { .. } => Some(format!("Pareado com {peer}")),
        PairState::Failed { reason, .. } => Some(format!("{peer} {}", match reason {
            FailReason::Offline => "está offline", FailReason::Busy => "está ocupado", FailReason::Dnd => "está em não perturbe (ficou na caixa postal)",
            FailReason::NotShown => "não recebeu o pedido na tela", FailReason::NoAnswer => "não respondeu", FailReason::Limit => "atingiu o limite de 5 conexões", FailReason::Cancelled => "teve o pedido cancelado pelo admin",
        })),
        _ => None,
    }
}

/// Whether the box takes the keyboard when it shows. What arrives on its own (a pill, the dots,
/// a request, a call's outcome) never does: the person may be typing elsewhere (Alice, 18/11).
pub fn wants_focus(screen: &Screen) -> bool {
    !matches!(screen, Screen::Hidden | Screen::Pill { .. } | Screen::Working { .. } | Screen::Incoming { .. } | Screen::Calling { .. } | Screen::Disconnected | Screen::PinHint)
}

/// How a chat reads in the list: its name and where it lives.
pub fn chat_label(c: &LocalChat) -> String { format!("{} · {}", c.name, if c.app { "app" } else { "terminal" }) }

/// How long the box says it is working before giving up on hearing back.
const WORK_SECS: f64 = 60.0;

/// A tray click this soon after a blur is the same gesture that blurred the box.
const BLUR_CLICK_SECS: f64 = 0.8;

/// How long ago, as the mailbox shows it: "agora", "5 min", "2 h", "ontem", "3 dias".
pub fn ago(at_ms: u64, now_ms: u64) -> String {
    let m = now_ms.saturating_sub(at_ms) / 60_000;
    match m { 0 => "agora".into(), 1..=59 => format!("{m} min"), 60..=1439 => format!("{} h", m / 60), 1440..=2879 => "ontem".into(), _ => format!("{} dias", m / 1440) }
}

/// The five colours, as the prototype offers them.
pub const HUES: [(f32, &str); 5] = [(211.0, "Azul"), (145.0, "Verde"), (265.0, "Roxo"), (28.0, "Laranja"), (330.0, "Rosa")];

/// What a login error tells the person to do, in Portuguese: the relay's `wrong_code`, `expired`,
/// `too_many_attempts`, `not_allowed`, `too_soon` and `daily_limit` become instructions; any other error reads
/// "Não deu certo: <error>".
pub fn login_error_text(code: &str) -> String {
    let known = [
        ("wrong_code", "Código errado. Confira e tente de novo."),
        ("expired", "O código venceu. Volte e peça outro."),
        ("too_many_attempts", "Muitas tentativas. Volte e peça outro código."),
        ("not_allowed", "Este e-mail não está liberado neste Handoff. Fale com quem hospeda."),
        ("too_soon", "Muitos códigos pedidos para este e-mail. Espere um pouco e peça de novo."),
        ("daily_limit", "O relay chegou ao limite de códigos de hoje. Tente amanhã ou fale com quem hospeda o relay."),
    ];
    known.iter().find(|(k, _)| code.contains(&format!("\"{k}\""))).map_or_else(|| format!("Não deu certo: {code}"), |(_, t)| t.to_string())
}

pub fn empty_hint() -> &'static str { "Nenhum chat aberto — abra um e peça para rodar `handoff take`" }

pub struct Ui {
    pub screen: Screen,
    pub email: Option<String>,
    pub dnd: bool,
    pub conns: Vec<ConnView>,
    pub mailbox: Vec<MailView>,
    pub mailbox_count: usize,
    pub contacts: Contacts,
    pub up: bool,
    /// The user's colour (`HUES`).
    pub hue: f32,
    /// Whether this PC hosts the relay.
    pub host: HostState,
    /// When a blur last closed a box: the tray click that caused it must not reopen it.
    blurred_at: Option<f64>,
    /// When the request on screen appeared: it "thinks" (three dots) for a moment first.
    shown_at: f64,
    queue: VecDeque<Request>,
    /// Who the loose send in flight goes to, until the daemon answers.
    sending: Option<String>,
    /// Colleagues online in the same company, as the relay last listed them.
    pub people: Vec<Person>,
    /// Whether this PC shows up in its colleagues' list ("Aparecer nas sugestões da empresa").
    pub visible: bool,
    pub paused: bool,
    /// The app should look for relays on the network (it runs the search, then `RelaysFound`).
    pub scan: bool,
    pub update: UpdateState,
}

impl Ui {
    pub fn new(contacts: Contacts) -> Ui {
        Ui { screen: Screen::Hidden, email: None, dnd: false, conns: vec![], mailbox: vec![], mailbox_count: 0, contacts, up: false, hue: 211.0, host: HostState::Off, blurred_at: None, shown_at: f64::NEG_INFINITY, queue: VecDeque::new(), sending: None, people: vec![], visible: true, paused: false, scan: false, update: UpdateState::Unknown }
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

    /// A pill that never covers a request on screen (it would be lost: the pill's end pops the queue).
    fn note(&mut self, text: impl Into<String>, now: f64) { if !self.busy_with_request() { self.pill(text, now) } }

    /// Shows the next waiting request, if any; returns what showing it asks of the daemon.
    fn next(&mut self, now: f64) -> Vec<LocalReq> {
        match self.queue.pop_front() { Some(req) => self.show(req, now), None => { self.screen = Screen::Hidden; vec![] } }
    }

    /// The request box shows three dots for its first 0.9 s, as the prototype's island "thinks".
    pub fn thinking(&self, now: f64) -> bool { matches!(self.screen, Screen::Incoming { .. }) && now - self.shown_at < 0.9 }

    fn show(&mut self, req: Request, now: f64) -> Vec<LocalReq> {
        self.shown_at = now;
        let out = if req.kind == Kind::Pairing && !req.from_mailbox { vec![LocalReq::OnScreen { pkg: req.pkg.clone() }] } else { vec![] };
        self.screen = Screen::Incoming { req, deadline: None, hover: false };
        out
    }

    pub fn on_event(&mut self, ev: LocalEvent, now: f64) -> Vec<LocalReq> {
        match ev {
            LocalEvent::State { email, dnd, conns, mailbox, visible, paused } => {
                let signed_in = email.clone().filter(|_| matches!(self.screen, Screen::Login { .. }));
                self.email = email; self.dnd = dnd; self.conns = conns; self.mailbox_count = mailbox; self.visible = visible; self.paused = paused;
                if let Some(e) = signed_in { self.pill(format!("Entrou como {e}"), now); }
                vec![]
            }
            LocalEvent::Mailbox { items } => { self.mailbox_count = items.len(); self.mailbox = items; vec![] }
            LocalEvent::CodeSent => { if let Screen::Login { step, error, .. } = &mut self.screen { *step = LoginStep::Code; *error = None; } vec![] }
            // the relay never answered (an HTTP answer starts "request_code:"): look for one nearby
            LocalEvent::LoginError { code } if matches!(self.screen, Screen::Login { step: LoginStep::Email, .. }) && !code.starts_with("request_code:") => {
                self.act(Action::FindRelays, now)
            }
            LocalEvent::LoginError { code } => { if let Screen::Login { error, .. } = &mut self.screen { *error = Some(login_error_text(&code)); } vec![] }
            LocalEvent::Directory { people } => { self.people = people; vec![] }
            LocalEvent::Pairing { pkg, peer: Some(peer), state } => {
                if self.busy_with_request() { return vec![]; }
                // a failed call waits for the person's choice (discard or mailbox, spec §12)
                match pairing_text(&peer, &state).filter(|_| !matches!(state, PairState::Failed { .. })) {
                    // paired: the asking chat is told by a courier, which takes seconds
                    Some(_) if matches!(state, PairState::Paired { .. }) => {
                        self.screen = Screen::Working { text: format!("Pareado com {} · avisando o seu chat…", crate::contacts::display_name(&peer)), until: now + WORK_SECS };
                    }
                    Some(text) => self.pill(text, now),
                    None => self.screen = Screen::Calling { pkg, peer, state },
                }
                vec![]
            }
            LocalEvent::Incoming { pkg, from, from_chat, kind, summary, files, from_mailbox } => {
                let req = Request { pkg, from, from_chat, summary, files, from_mailbox, kind };
                if self.busy_with_request() { self.queue.push_back(req); vec![] } else { self.show(req, now) }
            }
            // the relay gave up on a request still waiting in line (it never reached the screen)
            LocalEvent::Pairing { pkg, peer: None, state: PairState::Failed { .. } } if self.queue.iter().any(|r| r.pkg == pkg) => {
                self.queue.retain(|r| r.pkg != pkg); vec![]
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
            LocalEvent::Recalled { ok, .. } => { self.note(if ok { "Descartado" } else { "Já foi entregue" }, now); vec![] }
            LocalEvent::Delivered { chat, .. } => { self.note(format!("Entregue em {chat}"), now); vec![] }
            LocalEvent::Sent { to_mailbox, .. } => {
                if let Some(n) = self.sending.take() { self.note(if to_mailbox { format!("Ficou na caixa postal de {n}") } else { format!("Enviado para {n}") }, now); }
                vec![]
            }
            LocalEvent::DeliveryFailed { reason, .. } => { self.note(format!("Não entregou: {reason}"), now); vec![] }
            LocalEvent::Error { code } => { self.sending = None; self.note(format!("Não foi: {code}"), now); vec![] }
            _ => vec![],
        }
    }

    pub fn act(&mut self, a: Action, now: f64) -> Vec<LocalReq> {
        match a {
            // pressing the dot blurs the box before its click arrives: that click only closed it
            Action::TrayClick | Action::TrayRightClick if self.blurred_at.take().is_some_and(|t| now - t < BLUR_CLICK_SECS) => vec![],
            Action::Accept => match std::mem::replace(&mut self.screen, Screen::Hidden) {
                Screen::Incoming { req, deadline, .. } => { self.screen = Screen::PickChat { req, deadline, chats: vec![], query: String::new() }; vec![LocalReq::ListChats] }
                other => { self.screen = other; vec![] }
            },
            Action::Pick(i) => {
                let Screen::PickChat { req, deadline, chats, .. } = &self.screen else { return vec![] };
                if deadline.is_some_and(|d| now > d) { return vec![]; }
                let Some(chat) = chats.get(i).map(|c| c.name.clone()) else { return vec![] };
                let pkg = req.pkg.clone();
                let mut out = vec![LocalReq::Accept { pkg, chat: chat.clone() }];
                out.extend(self.next(now));
                // the courier takes seconds to reach the chat: say so while it works
                if matches!(self.screen, Screen::Hidden) { self.screen = Screen::Working { text: format!("Entregando em {chat}…"), until: now + WORK_SECS } }
                out
            }
            Action::TrayRightClick => {
                if self.busy_with_request() { return vec![] }
                self.screen = if matches!(self.screen, Screen::Menu) { Screen::Hidden } else { Screen::Menu };
                vec![]
            }
            Action::MenuContacts => {
                if self.busy_with_request() { return vec![] }
                self.screen = Screen::Contacts { query: String::new(), sel: 0, draft: None };
                vec![LocalReq::Directory]
            }
            // step two of a send: who it goes to (straight out when the recipient is already known)
            Action::ChooseContact => {
                let Screen::Compose { files, note, to, error } = &mut self.screen else { return vec![] };
                if files.is_empty() && note.trim().is_empty() { *error = Some("Arraste arquivos ou escreva".into()); return vec![] }
                if !to.trim().is_empty() { return self.act(Action::Send, now) }
                let draft = Draft { files: files.clone(), note: note.clone() };
                self.screen = Screen::Contacts { query: String::new(), sel: 0, draft: Some(draft) };
                vec![LocalReq::Directory]
            }
            Action::ContactQuery(q) => { if let Screen::Contacts { query, sel, .. } = &mut self.screen { *query = q; *sel = 0; } vec![] }
            Action::ContactMove(d) => {
                let Screen::Contacts { query, sel, .. } = &self.screen else { return vec![] };
                let n = self.contacts.flat(query, &self.people).len();
                let to = (*sel as i64 + d as i64).clamp(0, n.saturating_sub(1) as i64) as usize;
                if let Screen::Contacts { sel, .. } = &mut self.screen { *sel = to }
                vec![]
            }
            Action::ContactPick(i) => {
                let Screen::Contacts { query, draft, .. } = &self.screen else { return vec![] };
                let Some(row) = self.contacts.flat(query, &self.people).into_iter().nth(i) else { return vec![] };
                match draft.clone() {
                    Some(d) => self.send_to(row.email, d.files, d.note, now),
                    None => { self.compose_screen(row.email); vec![] }
                }
            }
            Action::Back => {
                self.screen = match std::mem::replace(&mut self.screen, Screen::Hidden) {
                    Screen::Contacts { draft: Some(d), .. } => Screen::Compose { files: d.files, note: d.note, to: String::new(), error: None },
                    Screen::Contacts { .. } => Screen::Hidden,
                    Screen::FoundRelays { .. } => Screen::Login { step: LoginStep::Email, email: String::new(), code: String::new(), error: None },
                    other => other,
                };
                vec![]
            }
            Action::SendTo(to) => {
                if !self.busy_with_request() { self.compose_screen(to) }
                vec![]
            }
            Action::DropHover(true) | Action::DropFiles(_) if self.busy_with_request() => vec![],
            Action::DropHover(over) => {
                if over && !matches!(self.screen, Screen::Compose { .. }) { self.compose_screen(String::new()) }
                vec![]
            }
            Action::DropFiles(paths) => {
                if !matches!(self.screen, Screen::Compose { .. }) { self.compose_screen(String::new()) }
                self.act(Action::AddFiles(paths), now)
            }
            // clicking elsewhere closes what is only browsed; a request, a send or a login stays
            Action::Blur => {
                if matches!(self.screen, Screen::Menu | Screen::Panel { .. } | Screen::Contacts { .. } | Screen::Settings) { self.screen = Screen::Hidden; self.blurred_at = Some(now) }
                vec![]
            }
            Action::SetHost(on) => { self.host = if on { HostState::Starting } else { HostState::Off }; vec![] }
            Action::Discard => {
                let Screen::Calling { pkg, peer, state: PairState::Failed { in_mailbox: true, .. } } = &self.screen else { return vec![] };
                vec![LocalReq::Recall { pkg: pkg.clone(), to: peer.clone() }]
            }
            Action::KeepInMailbox => {
                let Screen::Calling { peer, .. } = &self.screen else { return vec![] };
                let n = crate::contacts::display_name(peer).to_string();
                self.pill(format!("Na caixa postal de {n}"), now);
                vec![]
            }
            Action::Copied(what) => { self.note(what, now); vec![] }
            Action::HostUp(url) => { self.host = HostState::On { url }; vec![] }
            Action::HostFailed(why) => { self.host = HostState::Failed(why); vec![] }
            Action::CheckUpdate => { if self.update != UpdateState::Updating { self.update = UpdateState::Checking } vec![] }
            Action::UpdateChecked(r) => {
                if self.update != UpdateState::Updating {
                    self.update = match r { Ok(true) => UpdateState::Available, Ok(false) => UpdateState::Current { checked_at: now }, Err(why) => UpdateState::Failed(why) };
                }
                vec![]
            }
            Action::StartUpdate => { self.update = UpdateState::Updating; self.screen = Screen::Settings; vec![] }
            Action::UpdateEnded(r) => {
                self.update = match r {
                    Ok(false) => UpdateState::Current { checked_at: now },
                    Ok(true) => UpdateState::Failed("A atualização não terminou. Rode handoff update no terminal para ver o motivo.".into()),
                    Err(why) => UpdateState::Failed(why),
                };
                vec![]
            }
            Action::SetHue(h) => { self.hue = h; vec![] }
            Action::Hover(on) => { if let Screen::Incoming { hover, .. } = &mut self.screen { *hover = on; } vec![] }
            Action::Query(q) => { if let Screen::PickChat { query, .. } = &mut self.screen { *query = q; } vec![] }
            Action::Ignore => if self.busy_with_request() { self.next(now) } else { vec![] },
            Action::TrayClick => {
                if self.busy_with_request() { return vec![]; }
                if !matches!(self.screen, Screen::Hidden | Screen::Pill { .. } | Screen::Working { .. }) { self.screen = Screen::Hidden; return vec![]; }
                if self.email.is_none() { self.login_screen(); return vec![]; }
                self.screen = Screen::Panel { tab: Tab::Conns };
                vec![LocalReq::Conns]
            }
            Action::Tab(tab) => { self.screen = Screen::Panel { tab }; if tab == Tab::Mail { vec![LocalReq::FetchMailbox] } else { vec![LocalReq::Conns] } }
            Action::DiscardMail(pkg) => { self.mailbox.retain(|m| m.pkg != pkg); self.mailbox_count = self.mailbox.len(); vec![LocalReq::DiscardMail { pkg }] }
            Action::OpenMail(pkg) => { self.mailbox.retain(|m| m.pkg != pkg); self.mailbox_count = self.mailbox.len(); self.screen = Screen::Hidden; vec![LocalReq::OpenMail { pkg }] }
            Action::EndConn(conn) => vec![LocalReq::End { conn }],
            Action::MenuSignIn => { if !self.busy_with_request() { self.login_screen(); } vec![] }
            Action::LoginEmail(e) => {
                let Screen::Login { email, error, .. } = &mut self.screen else { return vec![] };
                if !valid_email(&e) { *error = Some("Digite um e-mail válido".into()); return vec![]; }
                *email = e.trim().to_lowercase(); *error = None;
                vec![LocalReq::Login { email: email.clone() }]
            }
            Action::LoginCode(c) => {
                let Screen::Login { email, code, error, .. } = &mut self.screen else { return vec![] };
                let c = c.trim().to_string();
                if c.len() != 6 || !c.chars().all(|x| x.is_ascii_digit()) { *error = Some("O código tem 6 dígitos".into()); return vec![]; }
                *code = c.clone(); *error = None;
                vec![LocalReq::Code { email: email.clone(), code: c }]
            }
            Action::LoginBack => {
                if let Screen::Login { step, code, error, .. } = &mut self.screen { *step = LoginStep::Email; code.clear(); *error = None; }
                vec![]
            }
            Action::MenuSettings => { if !self.busy_with_request() { self.screen = Screen::Settings; } vec![] }
            Action::SetDnd(on) => { self.dnd = on; vec![LocalReq::SetDnd { on }] }
            Action::MenuSignOut => { self.email = None; self.note("Você saiu", now); vec![LocalReq::Logout] }
            Action::MenuNewSend => { if !self.busy_with_request() { self.screen = Screen::Compose { files: vec![], note: String::new(), to: String::new(), error: None }; } vec![] }
            Action::AddFiles(paths) => {
                if let Screen::Compose { files, error, .. } = &mut self.screen { for p in paths { if !files.contains(&p) { files.push(p) } } *error = None; }
                vec![]
            }
            Action::Note(n) => { if let Screen::Compose { note, .. } = &mut self.screen { *note = n; } vec![] }
            Action::To(t) => { if let Screen::Compose { to, .. } = &mut self.screen { *to = t; } vec![] }
            Action::ToggleFav(e) => { self.contacts.toggle_fav(&e); vec![] }
            Action::Send => {
                let Screen::Compose { files, note, to, error } = &mut self.screen else { return vec![] };
                if !valid_email(to) { *error = Some("Digite um e-mail válido".into()); return vec![]; }
                if files.is_empty() && note.trim().is_empty() { *error = Some("Arraste arquivos ou escreva".into()); return vec![]; }
                let (to, files, note) = (to.clone(), files.clone(), note.clone());
                self.send_to(to, files, note, now)
            }
            Action::Close => { if !self.busy_with_request() { self.screen = Screen::Hidden; } vec![] }
            Action::FindRelays => {
                self.scan = true;
                self.screen = Screen::Working { text: "Procurando o Handoff na rede…".into(), until: now + WORK_SECS };
                vec![]
            }
            Action::RelaysFound(urls) if urls.is_empty() => {
                self.screen = Screen::Login { step: LoginStep::Email, email: String::new(), code: String::new(), error: Some("Peça o convite a quem hospeda o Handoff".into()) };
                vec![]
            }
            Action::RelaysFound(urls) => { self.screen = Screen::FoundRelays { urls }; vec![] }
            Action::UseRelay(url) => { self.login_screen(); vec![LocalReq::SetRelay { url }] }
            Action::SetVisible(on) => { self.visible = on; vec![LocalReq::SetVisible { visible: on }] }
            Action::SetPaused(on) => { self.paused = on; vec![LocalReq::SetPaused { on }] }
        }
    }

    /// The send goes out; the box waits for the daemon's answer ("Enviando…" until `Sent`).
    fn send_to(&mut self, to: String, files: Vec<String>, note: String, now: f64) -> Vec<LocalReq> {
        let to = to.trim().to_lowercase();
        self.contacts.used(&to);
        let name = to.split('@').next().unwrap_or(&to).to_string();
        self.pill(format!("Enviando para {name}…"), now);
        self.sending = Some(name);
        vec![LocalReq::SendLoose { to, message: note, files }]
    }

    fn compose_screen(&mut self, to: String) { self.screen = Screen::Compose { files: vec![], note: String::new(), to, error: None } }

    fn login_screen(&mut self) { self.screen = Screen::Login { step: LoginStep::Email, email: String::new(), code: String::new(), error: None }; }

    pub fn tick(&mut self, now: f64) -> Vec<LocalReq> {
        match &self.screen {
            Screen::Incoming { deadline: Some(d), .. } | Screen::PickChat { deadline: Some(d), .. } if now > *d => { self.pill("O tempo acabou", now); vec![] }
            Screen::Pill { until, .. } | Screen::Working { until, .. } if now > *until => self.next(now),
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
    fn chats(names: &[&str]) -> LocalEvent { LocalEvent::Chats { chats: names.iter().map(|n| LocalChat { name: (*n).into(), session_id: (*n).into(), busy: false, app: false }).collect() } }
    fn online() -> Ui {
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![], mailbox: 0, visible: true, paused: false }, 0.0);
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
        assert_eq!(empty_hint(), "Nenhum chat aberto — abra um e peça para rodar `handoff take`");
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
        let conn = local::ConnView { id: "k".into(), peer: "v@m.com".into(), peer_chat: "x".into(), my_chat: "y".into(), code: String::new() };
        u.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![conn.clone()], mailbox: 2, visible: true, paused: false }, 0.0);
        assert_eq!(u.tray(), TrayState::Mail);
        u.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![conn], mailbox: 0, visible: true, paused: false }, 0.0);
        assert_eq!(u.tray(), TrayState::Live);
        u.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![], mailbox: 0, visible: true, paused: false }, 0.0);
        assert_eq!(u.tray(), TrayState::Idle);
    }

    fn mail(pkg: &str) -> local::MailView { local::MailView { pkg: pkg.into(), from: "v@m.com".into(), from_chat: "x".into(), kind: Kind::Loose, summary: "s".into(), at_ms: 1 } }

    #[test]
    fn tray_click_toggles_the_panel_and_asks_for_state() {
        let mut u = online();
        assert_eq!(u.act(Action::TrayClick, 1.0), vec![LocalReq::Conns]);
        assert!(matches!(u.screen, Screen::Panel { tab: Tab::Conns }));
        assert_eq!(u.act(Action::TrayClick, 2.0), vec![]);
        assert!(matches!(u.screen, Screen::Hidden));
        let mut out = Ui::new(Contacts::default());
        out.connected(true);
        out.act(Action::TrayClick, 1.0);
        assert!(matches!(out.screen, Screen::Login { step: LoginStep::Email, .. }), "signed out → login");
    }

    #[test]
    fn mail_tab_fetches_and_discard_removes_locally() {
        let mut u = online();
        u.act(Action::TrayClick, 1.0);
        assert_eq!(u.act(Action::Tab(Tab::Mail), 1.1), vec![LocalReq::FetchMailbox]);
        u.on_event(LocalEvent::Mailbox { items: vec![mail("m1"), mail("m2")] }, 1.2);
        assert_eq!(u.act(Action::DiscardMail("m1".into()), 1.3), vec![LocalReq::DiscardMail { pkg: "m1".into() }]);
        assert_eq!(u.mailbox.iter().map(|m| m.pkg.as_str()).collect::<Vec<_>>(), ["m2"]);
        assert_eq!(u.act(Action::OpenMail("m2".into()), 1.4), vec![LocalReq::OpenMail { pkg: "m2".into() }]);
    }

    #[test]
    fn ending_a_connection_asks_the_daemon() {
        let mut u = online();
        assert_eq!(u.act(Action::EndConn("k1".into()), 1.0), vec![LocalReq::End { conn: "k1".into() }]);
    }

    #[test]
    fn ai_pairing_shows_calling_then_a_pill() {
        let mut u = online();
        u.on_event(LocalEvent::Pairing { pkg: "q".into(), peer: Some("c@m.com".into()), state: PairState::Calling }, 1.0);
        assert!(matches!(&u.screen, Screen::Calling { peer, .. } if peer == "c@m.com"));
        let conn = proto::msg::Conn { id: "k".into(), a: "c@m.com".into(), a_chat: "x".into(), b: "v@m.com".into(), b_chat: "y".into() };
        u.on_event(LocalEvent::Pairing { pkg: "q".into(), peer: Some("c@m.com".into()), state: PairState::Paired { conn } }, 5.0);
        assert!(matches!(&u.screen, Screen::Working { text, .. } if text.starts_with("Pareado com c")));
        u.tick(66.0);
        assert!(matches!(u.screen, Screen::Hidden));
    }

    #[test]
    fn login_rejects_a_bad_email_without_asking() {
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.act(Action::TrayClick, 1.0);
        assert_eq!(u.act(Action::LoginEmail("alice@".into()), 1.1), vec![]);
        assert!(matches!(&u.screen, Screen::Login { error: Some(e), .. } if e == "Digite um e-mail válido"));
    }

    #[test]
    fn the_code_step_can_go_back_to_the_email() {
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.act(Action::TrayClick, 1.0);
        u.act(Action::LoginEmail("c@m.com".into()), 1.1);
        u.on_event(LocalEvent::CodeSent, 1.2);
        assert_eq!(u.act(Action::LoginBack, 1.3), vec![]);
        assert!(matches!(&u.screen, Screen::Login { step: LoginStep::Email, email, error: None, .. } if email == "c@m.com"));
    }

    #[test]
    fn login_errors_read_as_what_to_do() {
        assert_eq!(login_error_text(r#"verify: 401 Unauthorized {"error":"wrong_code"}"#), "Código errado. Confira e tente de novo.");
        assert_eq!(login_error_text(r#"verify: 401 Unauthorized {"error":"expired"}"#), "O código venceu. Volte e peça outro.");
        assert!(login_error_text(r#"request_code: 403 Forbidden {"error":"not_allowed"}"#).contains("não está liberado"));
        assert!(login_error_text(r#"request_code: 429 Too Many Requests {"error":"too_soon"}"#).contains("Espere"));
        assert_eq!(login_error_text("o relay não respondeu em 15 s"), "Não deu certo: o relay não respondeu em 15 s");
    }

    #[test]
    fn login_goes_email_code_signed_in() {
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.act(Action::TrayClick, 1.0);
        assert_eq!(u.act(Action::LoginEmail("c@m.com".into()), 1.1), vec![LocalReq::Login { email: "c@m.com".into() }]);
        u.on_event(LocalEvent::CodeSent, 1.2);
        assert!(matches!(u.screen, Screen::Login { step: LoginStep::Code, .. }));
        assert_eq!(u.act(Action::LoginCode("12345".into()), 1.3), vec![], "five digits is not a code");
        assert_eq!(u.act(Action::LoginCode("123456".into()), 1.4), vec![LocalReq::Code { email: "c@m.com".into(), code: "123456".into() }]);
        u.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![], mailbox: 0, visible: true, paused: false }, 1.5);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Entrou como c@m.com"));
    }

    #[test]
    fn signing_out_says_so() {
        let mut u = online();
        assert_eq!(u.act(Action::MenuSettings, 1.0), vec![]);
        assert!(matches!(u.screen, Screen::Settings));
        assert_eq!(u.act(Action::SetDnd(true), 1.1), vec![LocalReq::SetDnd { on: true }]);
        assert_eq!(u.act(Action::MenuSignOut, 1.2), vec![LocalReq::Logout]);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Você saiu"));
    }

    #[test]
    fn compose_validates_before_sending() {
        let mut u = online();
        u.act(Action::MenuNewSend, 1.0);
        u.act(Action::To("x".into()), 1.1);
        u.act(Action::Note("oi".into()), 1.2);
        assert_eq!(u.act(Action::Send, 1.3), vec![]);
        assert!(matches!(&u.screen, Screen::Compose { error: Some(e), .. } if e == "Digite um e-mail válido"));
        u.act(Action::To("c@m.com".into()), 1.4);
        u.act(Action::Note("".into()), 1.5);
        assert_eq!(u.act(Action::Send, 1.6), vec![]);
        assert!(matches!(&u.screen, Screen::Compose { error: Some(e), .. } if e == "Arraste arquivos ou escreva"));
    }

    #[test]
    fn compose_sends_and_remembers_the_contact() {
        let mut u = online();
        u.act(Action::MenuNewSend, 1.0);
        u.act(Action::AddFiles(vec!["C:/a.png".into()]), 1.1);
        u.act(Action::AddFiles(vec!["C:/a.png".into(), "C:/b.md".into()]), 1.2);
        u.act(Action::Note("veja".into()), 1.3);
        u.act(Action::To("bob@m.com".into()), 1.4);
        assert_eq!(u.act(Action::Send, 1.5), vec![LocalReq::SendLoose { to: "bob@m.com".into(), message: "veja".into(), files: vec!["C:/a.png".into(), "C:/b.md".into()] }]);
        assert_eq!(u.contacts.recent[0], "bob@m.com");
        // the box waits for the daemon: "Enviado" only once it says so
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Enviando para bob…"));
        u.on_event(LocalEvent::Sent { pkg: "p".into(), to_mailbox: false }, 1.6);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Enviado para bob"));
    }

    #[test]
    fn a_refused_send_says_so() {
        let mut u = online();
        u.act(Action::MenuNewSend, 1.0);
        u.act(Action::Note("veja".into()), 1.1);
        u.act(Action::To("ninguem@m.com".into()), 1.2);
        u.act(Action::Send, 1.3);
        u.on_event(LocalEvent::Error { code: "unknown_recipient".into() }, 1.4);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Não foi: unknown_recipient"), "{:?}", u.screen);
    }

    #[test]
    fn a_late_delivered_notice_does_not_wipe_the_next_request() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Loose), 1.0);
        u.on_event(incoming("p2", Kind::Loose), 1.1);
        u.act(Action::Accept, 2.0);
        u.on_event(chats(&["Docs FA"]), 2.1);
        u.act(Action::Pick(0), 2.2);
        assert!(matches!(&u.screen, Screen::Incoming { req, .. } if req.pkg == "p2"));
        u.on_event(LocalEvent::Delivered { pkg: "p1".into(), chat: "Docs FA".into() }, 3.0);
        assert!(matches!(&u.screen, Screen::Incoming { req, .. } if req.pkg == "p2"), "{:?}", u.screen);
        u.act(Action::MenuSignIn, 3.1);
        assert!(matches!(&u.screen, Screen::Incoming { req, .. } if req.pkg == "p2"), "{:?}", u.screen);
    }

    #[test]
    fn a_queued_pairing_that_failed_is_dropped() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Pairing), 1.0);
        u.on_event(incoming("p2", Kind::Pairing), 1.1);
        // the relay gave up on p2 while it waited behind p1 (it goes to the mailbox)
        u.on_event(LocalEvent::Pairing { pkg: "p2".into(), peer: None, state: PairState::Failed { reason: proto::msg::FailReason::NotShown, in_mailbox: true } }, 12.0);
        u.act(Action::Ignore, 13.0);
        assert!(matches!(u.screen, Screen::Hidden), "{:?}", u.screen);
    }

    #[test]
    fn the_chat_list_says_app_or_terminal() {
        let c = |app| LocalChat { name: "Docs FA".into(), session_id: "d".into(), busy: false, app };
        assert_eq!(chat_label(&c(true)), "Docs FA · app");
        assert_eq!(chat_label(&c(false)), "Docs FA · terminal");
    }

    #[test]
    fn hovering_the_request_shows_its_buttons() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Loose), 1.0);
        u.act(Action::Hover(true), 1.1);
        assert!(matches!(u.screen, Screen::Incoming { hover: true, .. }));
        u.act(Action::Hover(false), 1.2);
        assert!(matches!(u.screen, Screen::Incoming { hover: false, .. }));
    }

    #[test]
    fn choosing_a_colour_changes_it_at_once() {
        let mut u = online();
        assert_eq!(u.hue, 211.0);
        u.act(Action::SetHue(145.0), 1.0);
        assert_eq!(u.hue, 145.0);
        assert_eq!(HUES.map(|h| h.0), [211.0, 145.0, 265.0, 28.0, 330.0]);
    }

    #[test]
    fn the_pin_hint_closes_like_any_box() {
        let mut u = online();
        let before = u.tray();
        u.screen = Screen::PinHint;
        assert_eq!(u.tray(), before, "the hint does not change the dot");
        u.act(Action::Close, 1.0);
        assert!(matches!(u.screen, Screen::Hidden));
    }

    #[test] fn right_click_opens_the_app_menu() {
        let mut u = online();
        u.act(Action::TrayRightClick, 1.0);
        assert!(matches!(u.screen, Screen::Menu));
        u.act(Action::MenuContacts, 1.1);
        assert!(matches!(u.screen, Screen::Contacts { .. }));
    }
    #[test] fn right_click_never_covers_a_request() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Loose), 1.0);
        u.act(Action::TrayRightClick, 1.1);
        assert!(matches!(u.screen, Screen::Incoming { .. }));
    }
    #[test] fn a_contact_starts_a_send_to_them() {
        let mut u = online();
        u.contacts.used("bob@m.com");
        u.act(Action::SendTo("bob@m.com".into()), 1.0);
        assert!(matches!(&u.screen, Screen::Compose { to, .. } if to == "bob@m.com"));
    }
    #[test] fn right_click_twice_closes_the_menu() {
        let mut u = online();
        u.act(Action::TrayRightClick, 1.0);
        u.act(Action::TrayRightClick, 1.1);
        assert!(matches!(u.screen, Screen::Hidden));
    }

    #[test] fn dragging_over_opens_the_hole() {
        let mut u = online();
        u.act(Action::DropHover(true), 1.0);
        assert!(matches!(u.screen, Screen::Compose { .. }));
    }
    #[test] fn dropping_many_files_adds_each_once() {
        let mut u = online();
        u.act(Action::DropFiles(vec!["C:/a.png".into(), "C:/b.md".into(), "C:/a.png".into()]), 1.0);
        assert!(matches!(&u.screen, Screen::Compose { files, .. } if files == &vec!["C:/a.png".to_string(), "C:/b.md".to_string()]));
    }
    #[test] fn a_drop_never_covers_a_request() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Loose), 1.0);
        u.act(Action::DropFiles(vec!["C:/a.png".into()]), 1.1);
        assert!(matches!(u.screen, Screen::Incoming { .. }));
    }
    #[test] fn losing_focus_closes_menus_but_never_a_request() {
        let mut u = online();
        u.act(Action::TrayRightClick, 1.0);
        u.act(Action::Blur, 1.1);
        assert!(matches!(u.screen, Screen::Hidden));
        u.on_event(incoming("p1", Kind::Loose), 1.2);
        u.act(Action::Blur, 1.3);
        assert!(matches!(u.screen, Screen::Incoming { .. }));
    }

    #[test]
    fn clicking_the_dot_to_close_does_not_reopen() {
        // the mouse-down on the taskbar blurs the box first, then the tray click arrives
        let mut u = online();
        u.act(Action::TrayClick, 1.0);
        assert!(matches!(u.screen, Screen::Panel { .. }));
        u.act(Action::Blur, 2.0);
        u.act(Action::TrayClick, 2.1);
        assert!(matches!(u.screen, Screen::Hidden), "{:?}", u.screen);
        u.act(Action::TrayRightClick, 3.0);
        u.act(Action::Blur, 4.0);
        u.act(Action::TrayRightClick, 4.1);
        assert!(matches!(u.screen, Screen::Hidden), "{:?}", u.screen);
        // a click well after a blur opens as usual
        u.act(Action::TrayClick, 5.0);
        assert!(matches!(u.screen, Screen::Panel { .. }));
    }

    #[test]
    fn clicking_the_dot_closes_any_open_box_but_never_a_request() {
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.act(Action::TrayClick, 1.0);
        assert!(matches!(u.screen, Screen::Login { .. }));
        u.act(Action::TrayClick, 3.0);
        assert!(matches!(u.screen, Screen::Hidden), "a second click closes the login");
        let mut u = online();
        u.act(Action::MenuNewSend, 1.0);
        u.act(Action::TrayClick, 3.0);
        assert!(matches!(u.screen, Screen::Hidden), "and a send being written");
        u.on_event(incoming("p1", Kind::Loose), 4.0);
        u.act(Action::TrayClick, 5.0);
        assert!(matches!(u.screen, Screen::Incoming { .. }), "a request stays until answered");
    }

    fn with_contacts() -> Ui {
        let mut u = online();
        u.contacts.used("ana@m.com");
        u.contacts.used("bob@m.com");
        u
    }

    #[test]
    fn a_send_has_two_steps_like_the_prototype() {
        let mut u = with_contacts();
        u.act(Action::MenuNewSend, 1.0);
        u.act(Action::Note("veja".into()), 1.1);
        assert_eq!(u.act(Action::ChooseContact, 1.2), vec![LocalReq::Directory]);
        assert!(matches!(&u.screen, Screen::Contacts { draft: Some(d), .. } if d.note == "veja"));
        // the list shows Recentes: bob (latest) then ana
        let out = u.act(Action::ContactPick(0), 1.3);
        assert_eq!(out, vec![LocalReq::SendLoose { to: "bob@m.com".into(), message: "veja".into(), files: vec![] }]);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Enviando para bob…"));
    }

    #[test]
    fn choosing_a_contact_needs_something_to_send() {
        let mut u = with_contacts();
        u.act(Action::MenuNewSend, 1.0);
        u.act(Action::ChooseContact, 1.1);
        assert!(matches!(&u.screen, Screen::Compose { error: Some(e), .. } if e == "Arraste arquivos ou escreva"));
    }

    #[test]
    fn going_back_keeps_the_draft() {
        let mut u = with_contacts();
        u.act(Action::MenuNewSend, 1.0);
        u.act(Action::AddFiles(vec!["C:/a.png".into()]), 1.1);
        u.act(Action::Note("veja".into()), 1.2);
        u.act(Action::ChooseContact, 1.3);
        u.act(Action::Back, 1.4);
        assert!(matches!(&u.screen, Screen::Compose { files, note, .. } if files.len() == 1 && note == "veja"));
    }

    #[test]
    fn arrows_move_the_selection_inside_the_list() {
        let mut u = with_contacts();
        u.act(Action::MenuContacts, 1.0);
        u.act(Action::ContactMove(1), 1.1);
        u.act(Action::ContactMove(1), 1.2);
        assert!(matches!(u.screen, Screen::Contacts { sel: 1, .. }), "two rows: stops at the last");
        u.act(Action::ContactMove(-5), 1.3);
        assert!(matches!(u.screen, Screen::Contacts { sel: 0, .. }));
        u.act(Action::ContactQuery("ana".into()), 1.4);
        assert!(matches!(&u.screen, Screen::Contacts { query, sel: 0, .. } if query == "ana"));
    }

    #[test]
    fn browsing_contacts_from_the_menu_starts_a_send_to_them() {
        let mut u = with_contacts();
        u.act(Action::MenuContacts, 1.0);
        assert_eq!(u.act(Action::ContactPick(1), 1.1), vec![]);
        assert!(matches!(&u.screen, Screen::Compose { to, .. } if to == "ana@m.com"));
        // with the recipient known, the send goes straight out
        u.act(Action::Note("oi".into()), 1.2);
        assert_eq!(u.act(Action::ChooseContact, 1.3), vec![LocalReq::SendLoose { to: "ana@m.com".into(), message: "oi".into(), files: vec![] }]);
    }

    #[test]
    fn a_busy_port_is_said_plainly() {
        let mut u = online();
        u.act(Action::SetHost(true), 1.0);
        assert_eq!(u.host, HostState::Starting);
        u.act(Action::HostFailed("A porta 8787 já está em uso".into()), 1.1);
        assert!(matches!(&u.host, HostState::Failed(m) if m.contains("8787")));
        u.act(Action::HostUp("http://192.168.15.14:8787".into()), 1.2);
        assert_eq!(u.host, HostState::On { url: "http://192.168.15.14:8787".into() });
        u.act(Action::SetHost(false), 1.3);
        assert_eq!(u.host, HostState::Off);
    }

    #[test]
    fn copying_shows_a_short_confirmation() {
        let mut u = online();
        u.act(Action::MenuSettings, 1.0);
        u.act(Action::Copied("Convite copiado".into()), 1.1);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Convite copiado"));
    }

    #[test]
    fn mailbox_times_read_like_people_talk() {
        let now = 10 * 86_400_000;
        assert_eq!(ago(now - 20_000, now), "agora");
        assert_eq!(ago(now - 5 * 60_000, now), "5 min");
        assert_eq!(ago(now - 2 * 3_600_000, now), "2 h");
        assert_eq!(ago(now - 30 * 3_600_000, now), "ontem");
        assert_eq!(ago(now - 3 * 86_400_000, now), "3 dias");
    }

    fn failed(reason: FailReason, in_mailbox: bool) -> LocalEvent {
        LocalEvent::Pairing { pkg: "q".into(), peer: Some("bob@m.com".into()), state: PairState::Failed { reason, in_mailbox } }
    }

    #[test]
    fn a_failed_call_offers_discard_or_mailbox() {
        let mut u = online();
        u.on_event(LocalEvent::Pairing { pkg: "q".into(), peer: Some("bob@m.com".into()), state: PairState::Calling }, 1.0);
        u.on_event(failed(FailReason::NoAnswer, true), 2.0);
        assert!(matches!(&u.screen, Screen::Calling { state: PairState::Failed { .. }, .. }), "stays on screen: {:?}", u.screen);
        assert_eq!(fail_choices(&u.screen), vec![FailChoice::Discard, FailChoice::Mailbox]);
        assert_eq!(u.act(Action::Discard, 2.1), vec![LocalReq::Recall { pkg: "q".into(), to: "bob@m.com".into() }]);
        u.on_event(LocalEvent::Recalled { pkg: "q".into(), ok: true }, 2.2);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Descartado"));
    }

    #[test]
    fn keeping_it_in_the_mailbox_says_where_it_is() {
        let mut u = online();
        u.on_event(failed(FailReason::Dnd, true), 1.0);
        assert_eq!(u.act(Action::KeepInMailbox, 1.1), vec![]);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Na caixa postal de bob"));
    }

    #[test]
    fn a_recall_too_late_says_it_was_delivered() {
        let mut u = online();
        u.on_event(failed(FailReason::NoAnswer, true), 1.0);
        u.act(Action::Discard, 1.1);
        u.on_event(LocalEvent::Recalled { pkg: "q".into(), ok: false }, 1.2);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Já foi entregue"));
    }

    #[test]
    fn the_limit_offers_the_connections() {
        let mut u = online();
        u.on_event(failed(FailReason::Limit, false), 1.0);
        assert_eq!(fail_choices(&u.screen), vec![FailChoice::Cancel, FailChoice::SeeConns]);
        u.on_event(failed(FailReason::Offline, false), 2.0);
        assert_eq!(fail_choices(&u.screen), vec![FailChoice::Close]);
        assert_eq!(fail_text(&u.screen), Some(("bob está offline".into(), "Tente de novo quando ele voltar".into())));
    }

    #[test]
    fn a_request_thinks_before_it_shows() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Loose), 10.0);
        assert!(u.thinking(10.5));
        assert!(!u.thinking(11.0));
        u.act(Action::Ignore, 11.1);
        assert!(!u.thinking(11.2));
    }

    #[test]
    fn accepting_shows_work_until_the_chat_has_it() {
        let mut u = online();
        u.on_event(incoming("p1", Kind::Loose), 1.0);
        u.act(Action::Accept, 2.0);
        u.on_event(chats(&["Docs FA"]), 2.1);
        u.act(Action::Pick(0), 2.2);
        assert!(matches!(&u.screen, Screen::Working { text, .. } if text == "Entregando em Docs FA…"), "{:?}", u.screen);
        u.on_event(LocalEvent::Delivered { pkg: "p1".into(), chat: "Docs FA".into() }, 9.0);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text == "Entregue em Docs FA"));
    }

    #[test]
    fn the_asker_sees_work_while_its_chat_is_told() {
        let mut u = online();
        let conn = proto::msg::Conn { id: "k".into(), a: "v@m.com".into(), a_chat: "x".into(), b: "bob@m.com".into(), b_chat: "y".into() };
        u.on_event(LocalEvent::Pairing { pkg: "q".into(), peer: Some("bob@m.com".into()), state: PairState::Paired { conn } }, 1.0);
        assert!(matches!(&u.screen, Screen::Working { text, .. } if text == "Pareado com bob · avisando o seu chat…"), "{:?}", u.screen);
        assert!(u.tray() != TrayState::Out);
        u.tick(62.0);
        assert!(matches!(u.screen, Screen::Hidden), "gives up after 60 s");
    }

    fn person(e: &str) -> proto::msg::Person { proto::msg::Person { email: e.into(), status: proto::msg::Status::Available } }

    #[test]
    fn found_relays_let_the_person_choose() {
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.act(Action::RelaysFound(vec!["http://192.168.0.2:8787".into(), "http://192.168.0.9:8787".into()]), 1.0);
        assert!(matches!(&u.screen, Screen::FoundRelays { urls } if urls.len() == 2));
        assert_eq!(u.act(Action::UseRelay("http://192.168.0.9:8787".into()), 1.1), vec![LocalReq::SetRelay { url: "http://192.168.0.9:8787".into() }]);
        assert!(matches!(u.screen, Screen::Login { .. }));
    }

    #[test]
    fn nothing_found_points_to_the_invite() {
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.act(Action::RelaysFound(vec![]), 1.0);
        assert!(matches!(&u.screen, Screen::Login { error: Some(e), .. } if e == "Peça o convite a quem hospeda o Handoff"), "{:?}", u.screen);
    }

    #[test]
    fn colleagues_appear_under_your_company() {
        let mut u = with_contacts();
        u.on_event(LocalEvent::Directory { people: vec![person("ana@m.com"), person("bia@m.com")] }, 1.0);
        let s = u.contacts.sections("", &u.people);
        let company = s.iter().find(|x| x.0 == "Da sua empresa").expect("section");
        // ana is already in Recentes: she is not repeated
        assert_eq!(company.1.iter().map(|r| r.email.as_str()).collect::<Vec<_>>(), ["bia@m.com"]);
        assert!(company.1[0].online.is_some());
    }

    #[test]
    fn opening_contacts_asks_for_the_directory() {
        let mut u = with_contacts();
        assert_eq!(u.act(Action::MenuContacts, 1.0), vec![LocalReq::Directory]);
        u.act(Action::MenuNewSend, 1.1);
        u.act(Action::Note("oi".into()), 1.2);
        assert_eq!(u.act(Action::ChooseContact, 1.3), vec![LocalReq::Directory]);
    }

    #[test]
    fn showing_up_for_colleagues_is_a_switch() {
        let mut u = online();
        assert!(u.visible);
        assert_eq!(u.act(Action::SetVisible(false), 1.0), vec![LocalReq::SetVisible { visible: false }]);
        assert!(!u.visible);
        assert_eq!(u.act(Action::SetPaused(true), 1.0), vec![LocalReq::SetPaused { on: true }]);
        assert!(u.paused);
    }

    #[test]
    fn an_unreachable_relay_starts_the_search() {
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.act(Action::TrayClick, 1.0);
        u.act(Action::LoginEmail("a@m.com".into()), 1.1);
        u.on_event(LocalEvent::LoginError { code: "error sending request".into() }, 1.2);
        assert!(u.scan);
        assert!(matches!(&u.screen, Screen::Working { text, .. } if text.contains("Procurando")));
        // the relay answered with a refusal: that is said, not searched
        let mut u = Ui::new(Contacts::default());
        u.connected(true);
        u.act(Action::TrayClick, 1.0);
        u.on_event(LocalEvent::LoginError { code: "request_code: 429".into() }, 1.2);
        assert!(!u.scan);
    }

    #[test]
    fn a_failed_delivery_is_said() {
        let mut u = online();
        u.on_event(LocalEvent::Incoming { pkg: "p1".into(), from: "c@m.com".into(), from_chat: "Telas".into(), kind: Kind::Pairing, summary: "s".into(), files: 0, from_mailbox: false }, 0.0);
        u.act(Action::Accept, 1.0);
        u.on_event(LocalEvent::Chats { chats: vec![LocalChat { name: "Docs".into(), session_id: "a".into(), busy: false, app: true }] }, 1.1);
        u.act(Action::Pick(0), 1.2);
        assert!(matches!(u.screen, Screen::Working { .. }));
        u.on_event(LocalEvent::DeliveryFailed { pkg: "p1".into(), reason: "o chat fechou".into() }, 2.0);
        assert!(matches!(&u.screen, Screen::Pill { text, .. } if text.contains("Não entregou") && text.contains("o chat fechou")), "{:?}", u.screen);
    }

    #[test]
    fn no_answer_says_two_minutes_and_the_mailbox() {
        let s = Screen::Calling { pkg: "q".into(), peer: "bob@m.com".into(), state: PairState::Failed { reason: FailReason::NoAnswer, in_mailbox: true } };
        assert_eq!(fail_text(&s), Some(("bob não respondeu".into(), "Ficou 2 min na tela; está na caixa postal dele".into())));
    }

    #[test]
    fn what_arrives_on_its_own_never_takes_the_keyboard() {
        let mut u = online();
        // the person may be typing elsewhere: a pill, the dots or a request show without focus
        u.pill("Entregue em Docs", 1.0);
        assert!(!wants_focus(&u.screen));
        u.on_event(LocalEvent::Incoming { pkg: "p1".into(), from: "c@m.com".into(), from_chat: "T".into(), kind: Kind::Pairing, summary: "s".into(), files: 0, from_mailbox: false }, 2.0);
        assert!(!wants_focus(&u.screen));
        // what the person opened takes it: typing and click-elsewhere-closes need it
        u.act(Action::Accept, 3.0);
        assert!(wants_focus(&u.screen), "the chat list has a search field");
        for s in [Screen::Menu, Screen::Settings, Screen::Panel { tab: Tab::Conns }, Screen::Contacts { query: String::new(), sel: 0, draft: None }] { assert!(wants_focus(&s), "{s:?}") }
    }

    #[test]
    fn the_version_check_and_the_update_move_the_settings() {
        let mut u = online();
        assert_eq!(u.update, UpdateState::Unknown);
        u.act(Action::CheckUpdate, 1.0);
        assert_eq!(u.update, UpdateState::Checking);
        u.act(Action::UpdateChecked(Ok(false)), 2.0);
        assert_eq!(u.update, UpdateState::Current { checked_at: 2.0 });
        u.act(Action::UpdateChecked(Err("O relay não respondeu".into())), 3.0);
        assert!(matches!(&u.update, UpdateState::Failed(m) if m.contains("relay")));
        u.act(Action::UpdateChecked(Ok(true)), 4.0);
        assert_eq!(u.update, UpdateState::Available);
        u.act(Action::StartUpdate, 5.0);
        assert_eq!((u.update.clone(), u.screen.clone()), (UpdateState::Updating, Screen::Settings));
        u.act(Action::UpdateChecked(Ok(false)), 6.0);
        assert_eq!(u.update, UpdateState::Updating, "an answer arriving late does not undo the update");
        u.act(Action::UpdateEnded(Ok(true)), 7.0);
        assert!(matches!(&u.update, UpdateState::Failed(m) if m.contains("handoff update")));
        u.act(Action::UpdateEnded(Ok(false)), 8.0);
        assert_eq!(u.update, UpdateState::Current { checked_at: 8.0 });
    }
}
