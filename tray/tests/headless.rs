//! Screens driven without a window: Rune's headless runtime, same renderer and layout.
use handoff_tray::{State, views};
use local::{LocalChat, LocalEvent, LocalReq};
use proto::msg::Kind;
use rune::{Env, Runtime};
use tokio::sync::mpsc;

fn runtime(state: State) -> Runtime<State> { Runtime::new(state, views::view, (handoff_tray::W, handoff_tray::H), Env { system_dark: true, scale: 2.0 }) }

fn signed_in() -> (State, mpsc::UnboundedReceiver<LocalReq>) {
    let mut s = State::new();
    let (tx, rx) = mpsc::unbounded_channel();
    s.out = Some(tx);
    s.ui.connected(true);
    s.ui.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![], mailbox: 0, visible: true }, 0.0);
    (s, rx)
}

fn click(rt: &mut Runtime<State>, key: &str) {
    rt.frame(1.0 / 60.0);
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[test]
fn clicking_accept_then_a_chat_sends_accept() {
    let (mut s, mut rx) = signed_in();
    s.ui.on_event(LocalEvent::Incoming { pkg: "p1".into(), from: "v@m.com".into(), from_chat: "Docs FA".into(), kind: Kind::Loose, summary: "Oi".into(), files: 0, from_mailbox: false }, 0.0);
    // the buttons show while the pointer is over the box, as in the prototype
    s.act(trayui::ui::Action::Hover(true));
    // past the first 0.9 s, when the request stops "thinking"
    s.t = 1.0;
    let mut rt = runtime(s);
    click(&mut rt, "accept");
    // as the daemon link does in the app: change the state through the runtime so the view re-runs
    rt.update(|s, _| { s.ui.on_event(LocalEvent::Chats { chats: ["Docs FA", "Telas"].iter().map(|n| LocalChat { name: (*n).into(), session_id: (*n).into(), busy: false, app: false }).collect() }, 0.0); });
    click(&mut rt, "chat-1");
    let mut got = vec![];
    while let Ok(r) = rx.try_recv() { got.push(r); }
    assert!(got.contains(&LocalReq::Accept { pkg: "p1".into(), chat: "Telas".into() }), "{got:?}");
}

#[test]
fn the_countdown_wedge_shrinks() {
    assert_eq!(views::clock_fraction(10.0, 130.0), 1.0);
    assert!((views::clock_fraction(70.0, 130.0) - 0.5).abs() < 1e-6);
    assert_eq!(views::clock_fraction(131.0, 130.0), 0.0);
}

#[test]
fn login_screen_shows_the_error() {
    let mut s = State::new();
    s.ui.connected(true);
    s.act(trayui::ui::Action::TrayClick);
    s.act(trayui::ui::Action::LoginEmail("x".into()));
    let mut rt = runtime(s);
    rt.frame(1.0 / 60.0);
    assert!(rt.find("login-error").is_some());
}

#[test]
fn text_fields_start_empty_each_time() {
    use trayui::ui::Action;
    let (mut s, _rx) = signed_in();
    s.act(Action::MenuNewSend);
    s.to = rune::TextEdit::new("bob@m.com");
    s.act(Action::To("bob@m.com".into()));
    s.act(Action::Note("veja".into()));
    s.act(Action::Send);
    s.act(Action::MenuNewSend);
    assert_eq!(s.to.text, "", "the second send must not show the last address");
    // the chat search box of one request does not leak into the next
    s.ui.on_event(LocalEvent::Incoming { pkg: "p1".into(), from: "v@m.com".into(), from_chat: "Docs FA".into(), kind: Kind::Loose, summary: "Oi".into(), files: 0, from_mailbox: false }, 0.0);
    s.ui.on_event(LocalEvent::Incoming { pkg: "p2".into(), from: "v@m.com".into(), from_chat: "Docs FA".into(), kind: Kind::Loose, summary: "Oi".into(), files: 0, from_mailbox: false }, 0.0);
    s.act(Action::Accept);
    s.query = rune::TextEdit::new("zzz");
    s.ui.on_event(LocalEvent::Chats { chats: vec![LocalChat { name: "Docs FA".into(), session_id: "d".into(), busy: false, app: false }] }, 0.0);
    s.act(Action::Pick(0));
    s.act(Action::Accept);
    assert_eq!(s.query.text, "");
}

fn incoming_pairing(pkg: &str) -> LocalEvent {
    LocalEvent::Incoming { pkg: pkg.into(), from: "v@m.com".into(), from_chat: "Docs FA".into(), kind: Kind::Pairing, summary: "Oi".into(), files: 0, from_mailbox: false }
}

#[test]
fn closing_stops_the_frames() {
    let (mut s, _rx) = signed_in();
    s.ui.on_event(incoming_pairing("p1"), 0.0);
    assert!(s.animating());
    s.act(trayui::ui::Action::Ignore);
    assert!(!s.animating());
}

#[test]
fn the_cloud_is_drawn_while_a_request_is_open() {
    let (mut s, _rx) = signed_in();
    s.ui.on_event(incoming_pairing("p1"), 0.0);
    s.step_fx(0.5);
    assert_eq!(s.fx.orb_px.size(), (240, 240));
}

#[test]
fn the_box_sits_centred_above_the_tray_icon() {
    // icon at x 1688..1720, y 1168 on a 1920×1200 display at 100 %: the 320×500 window centres on it
    let (x, y) = handoff_tray::anchor((1688, 1168, 32, 32), 1.0, (0, 0, 1920, 1200));
    assert_eq!((x, y), (1704 - 160, 1168 - 500 - 8));
    // near the right edge it stays on screen
    let (x, _) = handoff_tray::anchor((1900, 1168, 20, 32), 1.0, (0, 0, 1920, 1200));
    assert_eq!(x, 1920 - 320 - 4);
    // at 150 % the window is 480×750 physical pixels: centred it would cross the right edge
    let (x, y) = handoff_tray::anchor((1688, 1168, 32, 32), 1.5, (0, 0, 1920, 1200));
    assert_eq!((x, y), (1920 - 480 - 6, 1168 - 750 - 12));
}

/// Every screen, with long and realistic text: no text may leave its box. One run lists every
/// break, so a layout pass fixes them all at once instead of one per build.
#[test]
fn every_screen_keeps_its_text_inside_the_box() {
    use local::{ConnView, MailView};
    use proto::msg::PairState;
    use trayui::ui::{LoginStep, Request, Screen, Tab};
    let long_chat = "Documentação do Faça Acontecer e telas do portal";
    let req = |pkg: &str| Request { pkg: pkg.into(), from: "alice.ferreira@ifsolucoes.com".into(), from_chat: long_chat.into(), summary: "Vamos colaborar na documentação do Faça Acontecer e revisar as telas novas juntos".into(), files: 3, from_mailbox: false, kind: Kind::Pairing };
    let screens: Vec<(&str, Screen)> = vec![
        ("disconnected", Screen::Disconnected),
        ("pill", Screen::Pill { text: "Entregue em Documentação do Faça Acontecer".into(), until: 99.0 }),
        ("incoming", Screen::Incoming { req: req("p1"), deadline: Some(30.0), hover: false }),
        ("incoming-hover", Screen::Incoming { req: req("p1"), deadline: Some(30.0), hover: true }),
        ("pick", Screen::PickChat { req: req("p1"), deadline: Some(30.0), chats: vec![LocalChat { name: long_chat.into(), session_id: "a".into(), busy: false, app: true }, LocalChat { name: "Testes".into(), session_id: "b".into(), busy: true, app: false }], query: String::new() }),
        ("pick-empty", Screen::PickChat { req: req("p1"), deadline: Some(30.0), chats: vec![], query: String::new() }),
        ("conns", Screen::Panel { tab: Tab::Conns }),
        ("conns-empty", Screen::Panel { tab: Tab::Conns }),
        ("mail", Screen::Panel { tab: Tab::Mail }),
        ("calling", Screen::Calling { pkg: "p2".into(), peer: "bob.henrique@ifsolucoes.com".into(), state: PairState::OnScreen { remaining_ms: 30000 } }),
        ("call-failed", Screen::Calling { pkg: "p3".into(), peer: "bob.henrique.de.oliveira@ifsolucoes.com".into(), state: PairState::Failed { reason: proto::msg::FailReason::NotShown, in_mailbox: true } }),
        ("call-limit", Screen::Calling { pkg: "p4".into(), peer: "bob@ifsolucoes.com".into(), state: PairState::Failed { reason: proto::msg::FailReason::Limit, in_mailbox: false } }),
        ("login", Screen::Login { step: LoginStep::Email, email: String::new(), code: String::new(), error: Some("Não deu certo: o relay não respondeu em 15 s".into()) }),
        ("code", Screen::Login { step: LoginStep::Code, email: "alice@ifsolucoes.com".into(), code: String::new(), error: None }),
        ("compose", Screen::Compose { files: vec!["C:/Users/Alice/Documents/relatorio-final-do-chamado-3877857.pdf".into(), "C:/a/tela.png".into()], note: String::new(), to: String::new(), error: Some("Digite um e-mail válido".into()) }),
        ("compose-typing", Screen::Compose { files: vec!["C:/a/tela.png".into()], note: "Segue o relatório".into(), to: "c".into(), error: Some("Digite um e-mail válido".into()) }),
        ("settings", Screen::Settings),
        ("settings-host", Screen::Settings),
        ("settings-failed", Screen::Settings),
        ("pin", Screen::PinHint),
        ("menu", Screen::Menu),
        ("working", Screen::Working { text: "Entregando em Documentação do Faça Acontecer…".into(), until: 99.0 }),
        ("contacts", Screen::Contacts { query: String::new(), sel: 0, draft: None }),
        ("choose", Screen::Contacts { query: String::new(), sel: 1, draft: Some(trayui::ui::Draft { files: vec!["C:/a.png".into()], note: "veja".into() }) }),
        ("contacts-company", Screen::Contacts { query: String::new(), sel: 0, draft: None }),
        ("found-relays", Screen::FoundRelays { urls: vec!["http://192.168.15.14:8787".into(), "http://192.168.100.200:8787".into()] }),
        ("login-searching", Screen::Working { text: "Procurando o Handoff na rede…".into(), until: 99.0 }),
        ("choose-invite", Screen::Contacts { query: "novo.colega.de.trabalho@ifsolucoes.com".into(), sel: 0, draft: Some(trayui::ui::Draft { files: vec![], note: "oi".into() }) }),
    ];
    let mut breaks = vec![];
    for (name, screen) in screens {
        let (mut s, _rx) = signed_in();
        s.ui.email = Some("alice.ferreira@ifsolucoes.com".into());
        if name != "conns-empty" {
            s.ui.conns = (1..=3).map(|i| ConnView { id: format!("k{i}"), peer: format!("bob.henrique.{i}@ifsolucoes.com"), peer_chat: long_chat.into(), my_chat: "App de handoff entre agentes IA".into() }).collect();
        }
        s.ui.mailbox = (1..=3).map(|i| MailView { pkg: format!("m{i}"), from: format!("bob.henrique.{i}@ifsolucoes.com"), from_chat: long_chat.into(), summary: "Revisão das telas novas do portal antes da homologação".into(), kind: if i == 1 { Kind::Pairing } else { Kind::Loose }, at_ms: 1_794_860_000_000 }).collect();
        s.ui.mailbox_count = 3;
        s.ui.contacts.used("bob.henrique.de.oliveira.santos@ifsolucoes.com");
        s.ui.contacts.toggle_fav("bob.henrique.de.oliveira.santos@ifsolucoes.com");
        s.ui.contacts.used("ana@ifsolucoes.com");
        for i in 0..8 { s.ui.contacts.used(&format!("colega.numero.{i}@ifsolucoes.com")) }
        if name == "compose-typing" { s.to = rune::TextEdit::new("c"); }
        if name == "contacts-company" {
            s.ui.people = (1..=5).map(|i| proto::msg::Person { email: format!("colega.da.empresa.{i}@ifsolucoes.com"), status: if i == 2 { proto::msg::Status::Dnd } else { proto::msg::Status::Available } }).collect();
        }
        if name == "settings-host" {
            s.ui.host = trayui::ui::HostState::On { url: "http://192.168.15.14:8787".into() };
            s.codes = vec![("bob.henrique.de.oliveira@ifsolucoes.com".into(), "123456".into()), ("ana@ifsolucoes.com".into(), "654321".into())];
        }
        if name == "settings-failed" { s.ui.host = trayui::ui::HostState::Failed("A porta 8787 já está em uso".into()); }
        s.ui.screen = screen;
        s.step_fx(0.0);
        let mut rt = runtime(s);
        for _ in 0..90 { rt.frame(1.0 / 60.0); }
        let els = rt.elements();
        let Some(b) = els.iter().find(|e| e.key.as_deref() == Some("box") && !e.exiting).map(|e| e.rect) else { breaks.push(format!("{name}: no box")); continue };
        if b[1] < -0.5 || b[0] < -0.5 || b[0] + b[2] > handoff_tray::W + 0.5 || b[1] + b[3] > handoff_tray::H + 0.5 { breaks.push(format!("{name}: the box {:?} leaves the window", b.map(|v| v.round()))) }
        // a text field never collapses: it takes the box's inner width (box minus 20 + 20 padding)
        for e in els.iter().filter(|e| matches!(e.key.as_deref(), Some("note" | "query" | "email" | "code" | "who")) && !e.exiting) {
            if e.rect[2] < (b[2] - 40.0) * 0.9 { breaks.push(format!("{name}: field {:?} is {:.0} wide in a {:.0} box", e.key.as_deref().unwrap_or(""), e.rect[2], b[2])) }
        }
        for e in els.iter().filter(|e| e.text.as_deref().is_some_and(|t| !t.trim().is_empty()) && !e.exiting && e.opacity > 0.05) {
            let r = e.rect;
            // text keeps 4 points clear of the box's edges (its padding, at least)
            let m = 4.0;
            let out = r[0] < b[0] + m - 0.5 || r[1] < b[1] + m - 0.5 || r[0] + r[2] > b[0] + b[2] - m + 0.5 || r[1] + r[3] > b[1] + b[3] - m + 0.5;
            if out { breaks.push(format!("{name}: {:?} at {:?} leaves the box {:?}", e.text.as_deref().unwrap_or(""), r.map(|v| v.round()), b.map(|v| v.round()))) }
        }
    }
    assert!(breaks.is_empty(), "{} layout breaks:\n{}", breaks.len(), breaks.join("\n"));
}

#[test]
fn any_file_drag_readies_the_drop_zone() {
    use handoff_tray::dragging;
    // the zone is up over the dot before the cursor gets there, wherever the drag starts
    assert!(dragging(150, 10, 1.0), "held and moving");
    assert!(!dragging(100, 40, 1.0), "a click is not a drag");
    assert!(!dragging(300, 5, 1.0), "held still is not a drag");
    assert!(!dragging(150, 10, 1.5), "the threshold grows with the scale");
}

#[test]
fn a_forgotten_send_stops_animating() {
    let (mut s, _rx) = signed_in();
    s.act(trayui::ui::Action::MenuNewSend);
    s.focused = true;
    assert!(s.animating(), "the hole turns while the box is in use");
    s.focused = false;
    assert!(!s.animating(), "left open behind other windows, it stops drawing");
    s.act(trayui::ui::Action::AddFiles(vec!["C:/a.png".into()]));
    assert!(s.animating(), "a file still falling keeps it moving");
}

#[test]
fn the_taskbar_taking_focus_right_after_opening_does_not_close_the_box() {
    use trayui::ui::{Action, Screen};
    let (mut s, _rx) = signed_in();
    s.act(Action::TrayClick);
    assert!(matches!(s.ui.screen, Screen::Panel { .. }));
    let opened = s.now();
    // Explorer takes the focus back ~50 ms after the click: the box keeps itself open and asks for focus again
    assert!(s.focus_changed(false, opened + 0.05), "asks to refocus");
    assert!(matches!(s.ui.screen, Screen::Panel { .. }));
    // a real click elsewhere, later, closes it
    assert!(!s.focus_changed(false, opened + 2.0));
    assert!(matches!(s.ui.screen, Screen::Hidden));
}


#[test]
fn ending_a_connection_from_its_link_button() {
    let (mut s, mut rx) = signed_in();
    s.ui.conns = vec![local::ConnView { id: "k1".into(), peer: "c@m.com".into(), peer_chat: "Telas".into(), my_chat: "Docs".into() }];
    s.ui.screen = trayui::ui::Screen::Panel { tab: trayui::ui::Tab::Conns };
    let mut rt = runtime(s);
    click(&mut rt, "link-k1");
    let mut got = vec![];
    while let Ok(r) = rx.try_recv() { got.push(r); }
    assert!(got.contains(&LocalReq::End { conn: "k1".into() }), "{got:?}");
}
