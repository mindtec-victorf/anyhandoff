//! handoff-tray: the Windows tray face of Handoff. HANDOFF_LOCAL (ws://127.0.0.1:8788/local), HANDOFF_DIR.
mod link;
mod views;

use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use local::LocalReq;
use rune::{App, AppHandle, AppSpec, RunOptions, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx, WindowOptions, WindowSpec};
use tokio::sync::mpsc;
use trayui::contacts::Contacts;
use trayui::icon::tray_icon;
use trayui::ui::{Action, Screen, TrayState, Ui};

const W: f32 = 300.0;
const H: f32 = 360.0;

/// What the shell thread applies: show/hide the box and redraw the tray icon.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shell { pub visible: bool, pub tray: TrayState, pub signed_in: bool }

pub struct State {
    pub ui: Ui,
    pub t: f64,
    out: Option<mpsc::UnboundedSender<LocalReq>>,
    shell: Option<std_mpsc::Sender<Shell>>,
    last: Option<Shell>,
    saved: Contacts,
}

fn contacts_file() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Handoff").join("contacts.json")
}

impl State {
    fn new() -> State {
        let contacts: Contacts = std::fs::read_to_string(contacts_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        State { ui: Ui::new(contacts.clone()), t: 0.0, out: None, shell: None, last: None, saved: contacts }
    }

    pub fn send(&self, reqs: Vec<LocalReq>) {
        if let Some(out) = &self.out { for r in reqs { let _ = out.send(r); } }
    }

    pub fn act(&mut self, a: Action) {
        let r = self.ui.act(a, self.t);
        self.send(r);
        self.after();
    }

    /// After any change: tell the shell when visibility or the tray state moved, and keep contacts on disk.
    pub fn after(&mut self) {
        let now = Shell { visible: !matches!(self.ui.screen, Screen::Hidden), tray: self.ui.tray(), signed_in: self.ui.email.is_some() };
        if self.last != Some(now) {
            self.last = Some(now);
            if let Some(sh) = &self.shell { let _ = sh.send(now); }
        }
        if self.ui.contacts != self.saved {
            self.saved = self.ui.contacts.clone();
            let f = contacts_file();
            if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
            let _ = std::fs::write(f, serde_json::to_string_pretty(&self.saved).unwrap_or_default());
        }
    }

    /// Something on screen moves: the countdown, the threads or a pill that will expire.
    fn animating(&self) -> bool {
        matches!(self.ui.screen, Screen::Incoming { deadline: Some(_), .. } | Screen::PickChat { deadline: Some(_), .. } | Screen::Calling { .. } | Screen::Pill { .. })
    }
}

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    s.t = now;
    let r = s.ui.tick(now);
    s.send(r);
    s.after();
    if s.animating() { tx.wake_after(Duration::from_millis(16)); true } else { false }
}

fn menu(signed_in: bool) -> Vec<TrayItem> {
    if signed_in {
        vec![TrayItem::action("send", "Novo envio"), TrayItem::action("settings", "Configurações"), TrayItem::action("out", "Sair")]
    } else {
        vec![TrayItem::action("in", "Entrar")]
    }
}

fn make_tray(sh: Shell, handle: AppHandle<State>) -> Option<Tray> {
    let (w, h, px) = tray_icon(sh.tray, 211.0);
    Tray::new(TraySpec::new("handoff", "Handoff", TrayIcon::rgba(w, h, px)).tooltip("Handoff").menu(menu(sh.signed_in)), move |ev| {
        let a = match ev {
            TrayEvent::Activate { .. } => Action::TrayClick,
            TrayEvent::Menu(id) => match id.as_str() { "send" => Action::MenuNewSend, "settings" => Action::MenuSettings, "out" => Action::MenuSignOut, _ => Action::MenuSignIn },
            _ => return,
        };
        handle.update(move |s, _| s.act(a));
    }).ok()
}

/// Owns the tray icon (Rune only changes an icon by making the tray again) and the box's visibility.
fn shell_thread(rx: std_mpsc::Receiver<Shell>, handle: AppHandle<State>) {
    std::thread::spawn(move || {
        let mut tray: Option<Tray> = None;
        let mut shown: Option<Shell> = None;
        while let Ok(mut sh) = rx.recv() {
            while let Ok(newer) = rx.try_recv() { sh = newer; }
            if shown.is_none_or(|p| p.tray != sh.tray || p.signed_in != sh.signed_in) {
                drop(tray.take());
                tray = make_tray(sh, handle.clone());
            }
            if shown.is_none_or(|p| p.visible != sh.visible) { if sh.visible { handle.open() } else { handle.close() } }
            shown = Some(sh);
        }
    });
}

fn main() {
    let spec = AppSpec { poll: Some(poll), min_size: Some((W, H)), ..AppSpec::new("Handoff", (W, H), State::new, views::view) };
    let app = App::new(spec).keep_running();
    let handle = app.handle();
    let (sh_tx, sh_rx) = std_mpsc::channel();
    shell_thread(sh_rx, handle.clone());
    let out = link::start(handle.clone());
    handle.update(move |s, _| { s.out = Some(out); s.shell = Some(sh_tx); s.after(); });
    rune::run_windows_with_args(RunOptions::default(), Vec::<String>::new(), move |displays| {
        let pos = displays.iter().find(|d| d.primary).or(displays.first()).map(|d| {
            let (w, h) = ((W as f64 * d.scale) as i32, (H as f64 * d.scale) as i32);
            (d.position.0 + d.size.0 as i32 - w - (190.0 * d.scale) as i32, d.position.1 + d.size.1 as i32 - h - (52.0 * d.scale) as i32)
        });
        vec![WindowSpec::from_app("handoff", app).options(WindowOptions {
            transparent: true, borderless: true, always_on_top: true, resizable: false, visible: false,
            position: pos, min_size: Some((W, H)), max_size: Some((W, H)), ..Default::default()
        })]
    });
}
