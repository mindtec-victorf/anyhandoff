//! handoff-tray: the Windows tray face of Handoff. HANDOFF_LOCAL (ws://127.0.0.1:8788/local), HANDOFF_DIR.
// no console window: closing a console would kill the app
#![windows_subsystem = "windows"]
use std::sync::mpsc as std_mpsc;

use handoff_tray::{H, SCREEN, State, W, link, on_key, poll, shell_thread, views};
use rune::{App, AppSpec, RunOptions, WindowOptions, WindowSpec};

fn main() {
    let spec = AppSpec { poll: Some(poll), on_key: Some(on_key), min_size: Some((W, H)), ..AppSpec::new("Handoff", (W, H), State::new, views::view) };
    let app = App::new(spec).keep_running();
    let handle = app.handle();
    let (sh_tx, sh_rx) = std_mpsc::channel();
    shell_thread(sh_rx, handle.clone());
    let out = link::start(handle.clone());
    handle.update(move |s, _| { s.out = Some(out); s.shell = Some(sh_tx); s.after(); });
    rune::run_windows_with_args(RunOptions::default(), Vec::<String>::new(), move |displays| {
        if let Some(d) = displays.iter().find(|d| d.primary).or(displays.first()) {
            let _ = SCREEN.set((d.scale, (d.position.0, d.position.1, d.size.0, d.size.1)));
        }
        let pos = displays.iter().find(|d| d.primary).or(displays.first()).map(|d| {
            let (w, h) = ((W as f64 * d.scale) as i32, (H as f64 * d.scale) as i32);
            (d.position.0 + d.size.0 as i32 - w - (190.0 * d.scale) as i32, d.position.1 + d.size.1 as i32 - h - (52.0 * d.scale) as i32)
        });
        vec![WindowSpec::from_app("handoff", app).options(WindowOptions {
            transparent: true, borderless: true, always_on_top: true, skip_taskbar: true, resizable: false, visible: false,
            position: pos, min_size: Some((W, H)), max_size: Some((W, H)), ..Default::default()
        })]
    });
}
