//! handoff-tray as a library: the Rune state, the views and the daemon link (main.rs only starts it).
pub mod host;
pub mod icons;
pub mod link;
pub mod update;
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
pub const H: f32 = 500.0;
/// The prototype's spring (mass 1, stiffness 210, damping 22): `trayui::motion::spring_from`.
pub const SPRING: Spring = Spring::new(0.434, 0.241);

/// What the shell thread applies: show/hide the box and redraw the tray icon.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shell { pub visible: bool, pub tray: TrayState, pub signed_in: bool, pub hue: f32, pub focus: bool, pub update: bool }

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
    /// The contact list's search.
    pub who: TextEdit,
    pub fx: Fx,
    /// The box has the keyboard focus (the window's `on_focus`).
    pub focused: bool,
    /// The app's own clock: it runs while the window is hidden, unlike the frames.
    epoch: std::time::Instant,
    /// When the box last became visible.
    opened_at: Option<f64>,
    /// This app's handle, to take the focus back.
    pub handle: Option<AppHandle<State>>,
    /// The relay this app started in the background, if it hosts one.
    relay: Option<std::process::Child>,
    /// The login codes the hosted relay wrote recently (e-mail, code), and when they were read.
    pub codes: Vec<(String, String)>,
    codes_read: f64,
    /// The connection whose link button the pointer is over (it turns red and breaks).
    pub hover_link: Option<String>,
    /// Each person's orb image, drawn once (the view only reads the state).
    orbs: std::cell::RefCell<std::collections::HashMap<String, Pixels>>,
    settings: Settings,
    last: Option<Shell>,
    saved: Contacts,
    /// The screen the text fields were last filled for.
    kind: Option<(std::mem::Discriminant<Screen>, bool)>,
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

/// A drag has started (the button held 120 ms or more and the cursor moved 8 points or more):
/// the drop zone goes up over the dot at once, so it is there before the cursor arrives.
pub fn dragging(held_ms: u64, moved_px: i32, scale: f64) -> bool { held_ms >= 120 && moved_px as f64 >= 8.0 * scale }

/// The drop zone: a small window that appears over the dot only while a drag heads there, so
/// files dropped on the dot land in the black hole (spec §10 risk 6). Its state only forwards.
#[derive(Default)]
pub struct DropZone { pub main: Option<AppHandle<State>> }
/// The zone's size in points.
pub const ZONE: f32 = 56.0;

pub fn drop_view(_z: &DropZone, _cx: &mut rune::Cx<DropZone>) -> rune::El {
    // almost invisible: Windows only routes a drag to a window it can see
    rune::el().w_full().h_full().radius(ZONE / 2.0).fill(rune::Color::BLACK.alpha(0.02))
        .on_drop_hover(|z: &mut DropZone, over: bool, _| { if let Some(m) = &z.main { m.update(move |s, tx| { s.act(Action::DropHover(over)); tx.animated(); tx.motion(SPRING); }) } })
        .on_drop_files(|z: &mut DropZone, files: &[PathBuf], _| {
            let paths: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
            if let Some(m) = &z.main { m.update(move |s, tx| { s.act(Action::DropFiles(paths)); tx.animated(); tx.motion(SPRING); }) }
        })
}

/// Pressed mouse button and cursor, read from Windows (the drag watch).
#[cfg(windows)]
fn mouse() -> (bool, (i32, i32)) {
    use windows_sys::Win32::{Foundation::POINT, UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON}, UI::WindowsAndMessaging::GetCursorPos};
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: plain reads of the input state into a local.
    let down = unsafe { GetCursorPos(&mut p); (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0 };
    (down, (p.x, p.y))
}
#[cfg(not(windows))]
fn mouse() -> (bool, (i32, i32)) { (false, (0, 0)) }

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

/// Debug trace of actions and focus, only when HANDOFF_TRAY_LOG names a file.
pub fn trace(line: &str) {
    use std::io::Write;
    static FILE: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> = std::sync::OnceLock::new();
    let f = FILE.get_or_init(|| std::env::var_os("HANDOFF_TRAY_LOG").and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok()).map(std::sync::Mutex::new));
    if let Some(f) = f { if let Ok(mut f) = f.lock() { let _ = writeln!(f, "{line}"); } }
}

/// The `handoff` installed next to this app, as the AI instructions name it (forward slashes).
pub fn cli_path() -> String {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("handoff.exe"))).map(|p| p.display().to_string().replace('\\', "/")).unwrap_or_else(|| "handoff".into())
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
        // hosting resumes from the start: no early save may record it as off
        if settings.host_relay { ui.host = trayui::ui::HostState::Starting }
        State { ui, t: 0.0, out: None, shell: None, fx: Fx::new(), focused: false, epoch: std::time::Instant::now(), opened_at: None, handle: None, relay: None, codes: vec![], codes_read: 0.0, hover_link: None, orbs: Default::default(), settings, last: None, saved: contacts, kind: None, email: TextEdit::new(""), code: TextEdit::new(""), query: TextEdit::new(""), note: TextEdit::new(""), to: TextEdit::new(""), who: TextEdit::new("") }
    }

    pub fn send(&self, reqs: Vec<LocalReq>) {
        if let Some(out) = &self.out { for r in reqs { let _ = out.send(r); } }
    }

    /// Starts (or adopts) the relay off the UI thread; the outcome comes back as an action.
    fn start_hosting(&mut self) {
        let Some(h) = self.handle.clone() else { return };
        std::thread::spawn(move || {
            let r = host::start();
            h.update(move |s, tx| {
                match r {
                    Ok(child) => { s.relay = child; s.act(Action::HostUp(host::lan().unwrap_or_else(|| "http://127.0.0.1:8787".into()))) }
                    Err(why) => s.act(Action::HostFailed(why)),
                }
                tx.animated();
            });
        });
    }

    /// Asks the network who hosts a Handoff relay, off the UI thread; the answer comes back as `RelaysFound`.
    fn scan(&mut self) {
        let Some(h) = self.handle.clone() else { return };
        std::thread::spawn(move || {
            let target = local::discover::BROADCAST.parse().expect("broadcast address");
            let urls = local::discover::discover(target, Duration::from_millis(800));
            h.update(move |s, tx| { s.act(Action::RelaysFound(urls)); tx.animated(); });
        });
    }

    /// The app opens hosting again if it was hosting when it closed.
    pub fn resume_hosting(&mut self) { if matches!(self.ui.host, trayui::ui::HostState::Starting) && self.relay.is_none() { self.start_hosting() } }

    /// `email`'s orb (the prototype's `.mo` glow in their colour), drawn the first time it is needed.
    pub fn orb_px(&self, email: &str) -> Pixels {
        self.orbs.borrow_mut().entry(email.to_string()).or_insert_with(|| {
            let c = trayui::fx::person_orb(trayui::contacts::hue_of(email), 56);
            let px = Pixels::new();
            px.set(56, 56, c.straight());
            px
        }).clone()
    }

    /// Closes Handoff on this PC: stops the relay this tray hosts, ends handoffd (open chats lose Handoff until it
    /// starts again from the Start menu) and exits the tray.
    pub fn quit(&mut self) {
        if let Some(mut c) = self.relay.take() { let _ = c.kill(); } else { host::stop_adopted() }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill").args(["/F", "/IM", "handoffd.exe"]).creation_flags(0x0800_0000).status();
        }
        std::process::exit(0);
    }

    /// Seconds since the app started, from its own clock.
    pub fn now(&self) -> f64 { self.epoch.elapsed().as_secs_f64() }

    /// The window's focus moved. Returns whether to take it back: Explorer grabs the focus
    /// ~50 ms after a tray click opens the box, which must not count as clicking elsewhere.
    pub fn focus_changed(&mut self, focused: bool, now: f64) -> bool {
        self.focused = focused;
        if focused { return false }
        if self.opened_at.is_some_and(|o| now - o < 0.6) { return true }
        self.act(Action::Blur);
        false
    }

    pub fn act(&mut self, a: Action) {
        self.t = self.now();
        trace(&format!("{:.2} act {:?}", self.t, a));
        let host = if let Action::SetHost(on) = &a { Some(*on) } else { None };
        let check = matches!(a, Action::CheckUpdate) && self.ui.update != trayui::ui::UpdateState::Updating;
        let install = matches!(a, Action::StartUpdate) && self.ui.update != trayui::ui::UpdateState::Updating;
        if let Action::DropHover(over) = &a { self.fx.hole.set_over(*over) }
        let before = files_in(&self.ui.screen);
        let r = self.ui.act(a, self.t);
        // each file that lands in the send falls into the black hole
        for _ in before..files_in(&self.ui.screen) { self.fx.hole.throw() }
        self.send(r);
        trace(&format!("{:.2}   -> {:?}", self.t, std::mem::discriminant(&self.ui.screen)));
        match host {
            Some(true) => self.start_hosting(),
            Some(false) => match self.relay.take() { Some(mut c) => { let _ = c.kill(); } None => host::stop_adopted() },
            None => {}
        }
        if check { self.check_update() }
        if install { self.start_update() }
        self.after();
    }

    /// Asks the relay for its version off the UI thread; the answer comes back as `UpdateChecked`.
    fn check_update(&mut self) {
        let Some(h) = self.handle.clone() else { return };
        std::thread::spawn(move || { let r = update::check(); h.update(move |s, tx| { s.act(Action::UpdateChecked(r)); tx.animated(); }); });
    }

    /// Runs the installer in update mode. It closes this app when it installs; when it ends with
    /// the app still open, the version is asked again and the outcome comes back as `UpdateEnded`.
    fn start_update(&mut self) {
        let Some(h) = self.handle.clone() else { return };
        std::thread::spawn(move || {
            let r = update::start().and_then(|mut child| { let _ = child.wait(); update::check() });
            h.update(move |s, tx| { s.act(Action::UpdateEnded(r)); tx.animated(); });
        });
    }

    /// Asks the relay for its version now and every 6 hours while the app runs.
    pub fn watch_updates(&mut self) {
        let Some(h) = self.handle.clone() else { return };
        std::thread::spawn(move || loop {
            h.update(|s, tx| { s.act(Action::CheckUpdate); tx.animated(); });
            std::thread::sleep(Duration::from_secs(6 * 3600));
        });
    }

    /// After any change: tell the shell when visibility or the tray state moved, and keep contacts on disk.
    pub fn after(&mut self) {
        if std::mem::take(&mut self.ui.scan) { self.scan() }
        self.sync_edits();
        let now = Shell { visible: !matches!(self.ui.screen, Screen::Hidden), tray: self.ui.tray(), signed_in: self.ui.email.is_some(), hue: self.ui.hue, focus: trayui::ui::wants_focus(&self.ui.screen), update: self.ui.update == trayui::ui::UpdateState::Available };
        if self.last.is_none_or(|l| !l.visible) && now.visible { self.opened_at = Some(self.t) }
        if self.last != Some(now) {
            self.last = Some(now);
            if let Some(sh) = &self.shell { let _ = sh.send(now); }
        }
        if self.ui.hue != self.settings.hue { self.settings.hue = self.ui.hue; self.settings.save(&settings_file()); }
        let hosting = matches!(self.ui.host, trayui::ui::HostState::Starting | trayui::ui::HostState::On { .. });
        if hosting != self.settings.host_relay { self.settings.host_relay = hosting; self.settings.save(&settings_file()); }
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

    /// A screen starts with its fields showing what the Ui holds (empty for a new one), never the last use's text;
    /// the login's e-mail step and code step count as different screens.
    fn sync_edits(&mut self) {
        let k = (std::mem::discriminant(&self.ui.screen), matches!(self.ui.screen, Screen::Login { step: trayui::ui::LoginStep::Code, .. }));
        if self.kind == Some(k) { return }
        self.kind = Some(k);
        match &self.ui.screen {
            Screen::Login { email, code, .. } => { self.email = TextEdit::new(email.as_str()); self.code = TextEdit::new(code.as_str()); }
            Screen::PickChat { query, .. } => self.query = TextEdit::new(query.as_str()),
            Screen::Compose { note, to, .. } => { self.note = TextEdit::new(note.as_str()); self.to = TextEdit::new(to.as_str()); }
            Screen::Contacts { query, .. } => self.who = TextEdit::new(query.as_str()),
            _ => {}
        }
    }

    /// Something on screen moves: the countdown, the threads or a pill that will expire.
    pub fn animating(&self) -> bool {
        matches!(self.ui.screen, Screen::Incoming { .. } | Screen::PickChat { deadline: Some(_), .. } | Screen::Pill { .. } | Screen::Working { .. })
            // a failed call stays for the choice, but its threads stop once they have faded
            || matches!(self.ui.screen, Screen::Calling { .. }) && !self.fx.threads.faded()
            // a send left open behind other windows stops turning (no CPU for nobody)
            || matches!(self.ui.screen, Screen::Compose { .. }) && (self.focused || self.fx.hole.busy())
            || matches!(self.ui.screen, Screen::Settings) && self.ui.update == trayui::ui::UpdateState::Updating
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

pub fn poll(s: &mut State, _frame: f64, tx: &mut Tx) -> bool {
    // the app's own clock: the frame clock stops while the window is hidden
    let now = s.now();
    s.t = now;
    let r = s.ui.tick(now);
    s.send(r);
    s.step_fx(now);
    s.after();
    // the hosted relay's login codes, reread every 2 s while the settings are open
    if matches!(s.ui.screen, Screen::Settings) && matches!(s.ui.host, trayui::ui::HostState::On { .. }) {
        if now - s.codes_read >= 2.0 {
            s.codes_read = now;
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
            s.codes = trayui::host::last_codes(&std::fs::read_to_string(host::codes_file()).unwrap_or_default(), ms);
        }
        if !s.animating() { tx.wake_after(Duration::from_secs(2)); return true }
    }
    if s.animating() { tx.wake_after(Duration::from_millis(16)); true } else { false }
}

/// No native menu: with none, the patched Rune reports the right click (`Secondary`) and the
/// app shows its own menu (spec §6).
fn make_tray(sh: Shell, handle: AppHandle<State>) -> Option<Tray> {
    let (w, h, mut px) = tray_icon(sh.tray, sh.hue, 0.0);
    if sh.update { trayui::icon::update_badge(&mut px) }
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
    // the contact list: arrows move the highlight, Esc goes back to the send (Enter is the field's submit)
    if matches!(s.ui.screen, Screen::Contacts { .. }) {
        let a = match ev.key { rune::Key::Up => Action::ContactMove(-1), rune::Key::Down => Action::ContactMove(1), rune::Key::Escape => Action::Back, _ => return false };
        s.act(a);
        return true;
    }
    if ev.key == rune::Key::Escape && !matches!(s.ui.screen, Screen::Hidden) { s.act(Action::Close); return true }
    false
}

/// Owns the tray icon (Rune only changes an icon by making the tray again) and the box's visibility.
pub fn shell_thread(rx: std_mpsc::Receiver<Shell>, handle: AppHandle<State>, zone: AppHandle<DropZone>) {
    std::thread::spawn(move || {
        let mut tray: Option<Tray> = None;
        let mut shown: Option<Shell> = None;
        let start = std::time::Instant::now();
        let icon = |sh: Shell| {
            let (w, h, mut px) = tray_icon(sh.tray, sh.hue, start.elapsed().as_secs_f64());
            if sh.update { trayui::icon::update_badge(&mut px) }
            TrayIcon::rgba(w, h, px)
        };
        // the drag watch: where and when the button went down, whether the zone is up, when the button rose
        let (mut press, mut zone_up, mut released): (Option<(std::time::Instant, (i32, i32))>, bool, Option<std::time::Instant>) = (None, false, None);
        loop {
            if let (Some(t), Some(&(scale, _))) = (&tray, SCREEN.get()) {
                let (down, at) = mouse();
                if down {
                    released = None;
                    let (since, from) = *press.get_or_insert((std::time::Instant::now(), at));
                    let moved = ((at.0 - from.0) as f64).hypot((at.1 - from.1) as f64) as i32;
                    if !zone_up && dragging(since.elapsed().as_millis() as u64, moved, scale) && let Some(r) = t.icon_rect() {
                        let side = (ZONE as f64 * scale).round() as i32;
                        zone.set_position((r.0 + r.2 / 2 - side / 2, r.1 + r.3 / 2 - side / 2));
                        // shown without taking the focus: the drag source keeps it, the box stays open
                        zone.show();
                        zone_up = true;
                    }
                } else {
                    press = None;
                    // the drop arrives as the button rises: give it a moment before the zone goes
                    if zone_up && released.get_or_insert_with(std::time::Instant::now).elapsed() > Duration::from_millis(600) {
                        zone.hide();
                        zone_up = false;
                        released = None;
                    }
                }
            }
            // a living dot (breathing, blinking, shimmering) gets a new frame 15 times a second
            // a living dot (breathing, blinking, shimmering) gets a new frame 15 times a second; the
            // drag watch looks 10 times a second otherwise
            let alive = shown.is_some_and(|p| matches!(p.tray, TrayState::Live | TrayState::Mail | TrayState::Ink));
            // while the button is held the watch looks 30 times a second, so a quick drag finds the zone
            let next = match rx.recv_timeout(Duration::from_millis(if press.is_some() || zone_up { 33 } else if alive { 66 } else { 100 })) {
                Ok(sh) => Some(sh), Err(std_mpsc::RecvTimeoutError::Timeout) => None, Err(_) => return,
            };
            let Some(mut sh) = next else {
                if alive && let (Some(t), Some(sh)) = (&tray, shown) { t.set_icon(icon(sh)) }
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
                trace(&format!("shell visible={}", sh.visible));
                if sh.visible {
                    // open right above the dot, wherever the taskbar puts it
                    if let (Some(t), Some(&(scale, display))) = (&tray, SCREEN.get()) {
                        if let Some(rect) = t.icon_rect() { handle.set_position(anchor(rect, scale, display)) }
                    }
                    // a pill or a request shows without taking the keyboard from where the person types
                    if sh.focus { handle.open() } else { handle.show() }
                } else { handle.close() }
            } else if sh.visible && sh.focus && shown.is_some_and(|p| !p.focus) {
                // a request the person clicked becomes the chat list: now it may take the keyboard
                handle.focus()
            }
            shown = Some(sh);
        }
    });
}

