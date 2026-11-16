//! handoff-tray as a library: the Rune state, the views and the daemon link (main.rs only starts it).
pub mod link;
pub mod views;

use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use local::LocalReq;
use rune::{AppHandle, Pixels, Spring, Tray, TrayEvent, TrayIcon, TraySpec, TextEdit, Tx};
use tokio::sync::mpsc;
use trayui::contacts::Contacts;
use trayui::settings::Settings;
use trayui::fx::{Canvas, hole::Hole, orb::Orb, threads::{ThreadGoal, Threads}};
use trayui::icon::tray_icon;
use trayui::ui::{Action, Screen, TrayState, Ui};

/// The window: transparent, with the box anchored at its bottom right (largest box + margin).
pub const W: f32 = 320.0;
pub const H: f32 = 440.0;
/// The prototype's spring (mass 1, stiffness 210, damping 22): `trayui::motion::spring_from`.
pub const SPRING: Spring = Spring::new(0.434, 0.241);

/// What the shell thread applies: show/hide the box and redraw the tray icon.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shell { pub visible: bool, pub tray: TrayState, pub signed_in: bool, pub hue: f32 }

pub struct State {
    pub ui: Ui,
    pub t: f64,
    pub out: Option<mpsc::UnboundedSender<LocalReq>>,
    pub shell: Option<std_mpsc::Sender<Shell>>,
    /// Text fields: Rune keeps the caret and selection here; the Ui gets the text through actions.
    pub email: TextEdit,
    pub code: TextEdit,
    pub query: TextEdit,
    pub note: TextEdit,
    pub to: TextEdit,
    pub fx: Fx,
    settings: Settings,
    last: Option<Shell>,
    saved: Contacts,
    /// The screen the text fields were last filled for.
    kind: Option<std::mem::Discriminant<Screen>>,
}

/// The particle cloud, the threads and the black hole, drawn in software and shown as images.
pub struct Fx {
    pub orb: Orb, pub threads: Threads, pub hole: Hole,
    pub orb_px: Pixels, pub threads_px: Pixels, pub hole_px: Pixels,
    /// The cloud's convergence, 0 (spread) to 1 (sphere).
    k: f32,
    last: Option<f64>,
    /// The package the cloud or threads were made for: a new one starts them over.
    scene: Option<String>,
}

impl Fx {
    fn new() -> Fx {
        Fx { orb: Orb::new(1), threads: Threads::new(211.0), hole: Hole::new(1), orb_px: Pixels::new(), threads_px: Pixels::new(), hole_px: Pixels::new(), k: 0.0, last: None, scene: None }
    }
}

/// The same sender always gets the same cloud (spec §11): FNV-1a of the email.
fn seed(email: &str) -> u64 { email.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)) }

fn goal(state: &proto::msg::PairState) -> ThreadGoal {
    use proto::msg::PairState::*;
    match state { Calling | Delivered => ThreadGoal::Calling, OnScreen { .. } => ThreadGoal::OnScreen, Paired { .. } => ThreadGoal::Paired, Failed { .. } => ThreadGoal::Failed }
}

fn files_in(screen: &Screen) -> usize { if let Screen::Compose { files, .. } = screen { files.len() } else { 0 } }

/// The primary display (scale, x, y, width, height in physical pixels), set once at start.
pub static SCREEN: std::sync::OnceLock<(f64, (i32, i32, u32, u32))> = std::sync::OnceLock::new();

/// Where the window goes so the box, anchored at the window's bottom centre, sits centred just
/// above the tray icon and never leaves the display. All in physical pixels.
pub fn anchor(icon: (i32, i32, i32, i32), scale: f64, display: (i32, i32, u32, u32)) -> (i32, i32) {
    let px = |v: f32| (v as f64 * scale).round() as i32;
    let (w, h, margin, gap) = (px(W), px(H), px(4.0), px(8.0));
    let x = (icon.0 + icon.2 / 2 - w / 2).clamp(display.0 + margin, display.0 + display.2 as i32 - w - margin);
    let y = (icon.1 - h - gap).max(display.1 + margin);
    (x, y)
}

fn settings_file() -> PathBuf { contacts_file().with_file_name("settings.json") }

fn contacts_file() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Handoff").join("contacts.json")
}

impl State {
    pub fn new() -> State {
        let contacts: Contacts = std::fs::read_to_string(contacts_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let settings = Settings::load(&settings_file());
        let mut ui = Ui::new(contacts.clone());
        ui.hue = settings.hue;
        State { ui, t: 0.0, out: None, shell: None, fx: Fx::new(), settings, last: None, saved: contacts, kind: None, email: TextEdit::new(""), code: TextEdit::new(""), query: TextEdit::new(""), note: TextEdit::new(""), to: TextEdit::new("") }
    }

    pub fn send(&self, reqs: Vec<LocalReq>) {
        if let Some(out) = &self.out { for r in reqs { let _ = out.send(r); } }
    }

    pub fn act(&mut self, a: Action) {
        let before = files_in(&self.ui.screen);
        let r = self.ui.act(a, self.t);
        // each file that lands in the send falls into the black hole
        for _ in before..files_in(&self.ui.screen) { self.fx.hole.throw() }
        self.send(r);
        self.after();
    }

    /// After any change: tell the shell when visibility or the tray state moved, and keep contacts on disk.
    pub fn after(&mut self) {
        self.sync_edits();
        let now = Shell { visible: !matches!(self.ui.screen, Screen::Hidden), tray: self.ui.tray(), signed_in: self.ui.email.is_some(), hue: self.ui.hue };
        if self.last != Some(now) {
            self.last = Some(now);
            if let Some(sh) = &self.shell { let _ = sh.send(now); }
        }
        if self.ui.hue != self.settings.hue { self.settings.hue = self.ui.hue; self.settings.save(&settings_file()); }
        if self.ui.contacts != self.saved {
            self.saved = self.ui.contacts.clone();
            let f = contacts_file();
            if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
            let _ = std::fs::write(f, serde_json::to_string_pretty(&self.saved).unwrap_or_default());
        }
    }

    /// First connection after install: teach pinning the dot (spec §10 risk 3), once ever.
    pub fn pin_hint_once(&mut self) {
        if self.settings.pinned_hint_seen || !matches!(self.ui.screen, Screen::Hidden) { return }
        self.settings.pinned_hint_seen = true;
        self.settings.save(&settings_file());
        self.ui.screen = Screen::PinHint;
    }

    /// A screen starts with its fields showing what the Ui holds (empty for a new one), never the last use's text.
    fn sync_edits(&mut self) {
        let k = std::mem::discriminant(&self.ui.screen);
        if self.kind == Some(k) { return }
        self.kind = Some(k);
        match &self.ui.screen {
            Screen::Login { email, code, .. } => { self.email = TextEdit::new(email.as_str()); self.code = TextEdit::new(code.as_str()); }
            Screen::PickChat { query, .. } => self.query = TextEdit::new(query.as_str()),
            Screen::Compose { note, to, .. } => { self.note = TextEdit::new(note.as_str()); self.to = TextEdit::new(to.as_str()); }
            _ => {}
        }
    }

    /// Something on screen moves: the countdown, the threads or a pill that will expire.
    pub fn animating(&self) -> bool {
        matches!(self.ui.screen, Screen::Incoming { .. } | Screen::PickChat { deadline: Some(_), .. } | Screen::Calling { .. } | Screen::Pill { .. } | Screen::Compose { .. })
    }

    /// Advances and draws the effect of the screen on show; nothing runs for the others.
    pub fn step_fx(&mut self, now: f64) {
        let fx = &mut self.fx;
        let dt = fx.last.map_or(1.0 / 60.0, |l| (now - l).clamp(0.0, 0.05)) as f32;
        fx.last = Some(now);
        match &self.ui.screen {
            Screen::Incoming { req, .. } => {
                if fx.scene.as_deref() != Some(req.pkg.as_str()) { fx.scene = Some(req.pkg.clone()); fx.orb = Orb::new(seed(&req.from)); fx.k = 0.0; }
                fx.k += (1.0 - fx.k) * (dt * 2.4).min(1.0);
                let mut c = Canvas::new(240, 240);
                fx.orb.draw(&mut c, now as f32, fx.k);
                fx.orb_px.set(240, 240, c.straight());
            }
            Screen::Calling { pkg, state, .. } => {
                if fx.scene.as_deref() != Some(pkg.as_str()) { fx.scene = Some(pkg.clone()); fx.threads = Threads::new(self.ui.hue); }
                fx.threads.set_goal(goal(state));
                fx.threads.step(dt);
                let mut c = Canvas::new(464, 240);
                fx.threads.draw(&mut c);
                fx.threads_px.set(464, 240, c.straight());
            }
            Screen::Compose { .. } => {
                fx.hole.step(dt);
                let mut c = Canvas::new(352, 352);
                fx.hole.draw(&mut c);
                fx.hole_px.set(352, 352, c.straight());
            }
            _ => { fx.last = None; fx.scene = None; }
        }
    }
}

pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    s.t = now;
    let r = s.ui.tick(now);
    s.send(r);
    s.step_fx(now);
    s.after();
    if s.animating() { tx.wake_after(Duration::from_millis(16)); true } else { false }
}

/// No native menu: with none, the patched Rune reports the right click (`Secondary`) and the
/// app shows its own menu (spec §6).
fn make_tray(sh: Shell, handle: AppHandle<State>) -> Option<Tray> {
    let (w, h, px) = tray_icon(sh.tray, sh.hue, 0.0);
    Tray::new(TraySpec::new("handoff", "Handoff", TrayIcon::rgba(w, h, px)).tooltip("Handoff"), move |ev| {
        let a = match ev {
            TrayEvent::Activate { .. } => Action::TrayClick,
            TrayEvent::Secondary { .. } => Action::TrayRightClick,
            _ => return,
        };
        handle.update(move |s, tx| { s.act(a); tx.animated(); tx.motion(SPRING); });
    }).ok()
}

/// Esc closes whatever box is open (a request is never dismissed by a stray key).
pub fn on_key(s: &mut State, ev: &rune::KeyEvent, _tx: &mut Tx) -> bool {
    if ev.key == rune::Key::Escape && !matches!(s.ui.screen, Screen::Hidden) { s.act(Action::Close); return true }
    false
}

/// Owns the tray icon (Rune only changes an icon by making the tray again) and the box's visibility.
pub fn shell_thread(rx: std_mpsc::Receiver<Shell>, handle: AppHandle<State>) {
    std::thread::spawn(move || {
        let mut tray: Option<Tray> = None;
        let mut shown: Option<Shell> = None;
        let start = std::time::Instant::now();
        let icon = |sh: Shell| { let (w, h, px) = tray_icon(sh.tray, sh.hue, start.elapsed().as_secs_f64()); TrayIcon::rgba(w, h, px) };
        loop {
            // a living dot (breathing, blinking, shimmering) gets a new frame 15 times a second
            let alive = shown.is_some_and(|p| matches!(p.tray, TrayState::Live | TrayState::Mail | TrayState::Ink));
            let next = if alive {
                match rx.recv_timeout(Duration::from_millis(66)) { Ok(sh) => Some(sh), Err(std_mpsc::RecvTimeoutError::Timeout) => None, Err(_) => return }
            } else {
                match rx.recv() { Ok(sh) => Some(sh), Err(_) => return }
            };
            let Some(mut sh) = next else {
                if let (Some(t), Some(sh)) = (&tray, shown) { t.set_icon(icon(sh)) }
                continue;
            };
            while let Ok(newer) = rx.try_recv() { sh = newer; }
            if tray.is_none() || shown.is_none_or(|p| p.signed_in != sh.signed_in) {
                drop(tray.take());
                tray = make_tray(sh, handle.clone());
            } else if shown.is_none_or(|p| p.tray != sh.tray || p.hue != sh.hue) {
                if let Some(t) = &tray { t.set_icon(icon(sh)) }
            }
            if shown.is_none_or(|p| p.visible != sh.visible) {
                if sh.visible {
                    // open right above the dot, wherever the taskbar puts it
                    if let (Some(t), Some(&(scale, display))) = (&tray, SCREEN.get()) {
                        if let Some(rect) = t.icon_rect() { handle.set_position(anchor(rect, scale, display)) }
                    }
                    handle.open()
                } else { handle.close() }
            }
            shown = Some(sh);
        }
    });
}

