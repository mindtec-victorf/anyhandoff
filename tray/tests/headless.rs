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
    let mut rt = runtime(s);
    click(&mut rt, "accept");
    // as the daemon link does in the app: change the state through the runtime so the view re-runs
    rt.update(|s, _| { s.ui.on_event(LocalEvent::Chats { chats: ["Docs FA", "Telas"].iter().map(|n| LocalChat { name: (*n).into(), session_id: (*n).into(), busy: false }).collect() }, 0.0); });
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
