//! Screens driven without a window: Rune's headless runtime, same renderer and layout.
use handoff_tray::{State, views};
use local::{LocalChat, LocalEvent, LocalReq};
use proto::msg::Kind;
use rune::{Env, Runtime};
use tokio::sync::mpsc;

fn runtime(state: State) -> Runtime<State> { Runtime::new(state, views::view, (300.0, 360.0), Env { system_dark: true, scale: 2.0 }) }

fn signed_in() -> (State, mpsc::UnboundedReceiver<LocalReq>) {
    let mut s = State::new();
    let (tx, rx) = mpsc::unbounded_channel();
    s.out = Some(tx);
    s.ui.connected(true);
    s.ui.on_event(LocalEvent::State { email: Some("c@m.com".into()), dnd: false, conns: vec![], mailbox: 0 }, 0.0);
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
    assert_eq!(views::clock_fraction(10.0, 40.0), 1.0);
    assert!((views::clock_fraction(25.0, 40.0) - 0.5).abs() < 1e-6);
    assert_eq!(views::clock_fraction(41.0, 40.0), 0.0);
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
    // icon at x 1688..1720, y 1168 on a 1920×1200 display at 100 %: the 320×440 window centres on it
    let (x, y) = handoff_tray::anchor((1688, 1168, 32, 32), 1.0, (0, 0, 1920, 1200));
    assert_eq!((x, y), (1704 - 160, 1168 - 440 - 8));
    // near the right edge it stays on screen
    let (x, _) = handoff_tray::anchor((1900, 1168, 20, 32), 1.0, (0, 0, 1920, 1200));
    assert_eq!(x, 1920 - 320 - 4);
    // at 150 % the window is 480×660 physical pixels: centred it would cross the right edge
    let (x, y) = handoff_tray::anchor((1688, 1168, 32, 32), 1.5, (0, 0, 1920, 1200));
    assert_eq!((x, y), (1920 - 480 - 6, 1168 - 660 - 12));
}
