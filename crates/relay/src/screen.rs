use std::io::IsTerminal;
use std::path::Path;
use std::io::Write;
use std::sync::{Mutex, OnceLock};

use trayui::fx::Canvas;
use trayui::fx::orb::Orb;

pub struct Facts<'a> {
    pub address: String,
    pub allow: Option<&'a [String]>,
    pub by_email: bool,
    pub dist: Option<&'a Path>,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Online(String),
    Offline(String),
    CodeSent(String),
    Code { email: String, code: String },
    LoggedIn(String),
    Refused { email: String, why: &'static str },
    Calling { from: String, to: String },
    Paired { a: String, b: String },
    Package { from: String, to: String, bytes: usize },
    Text { from: String, to: String },
    Ended { by: String },
    Limited(String),
}

/// Whether the screen is drawn in colour: `HANDOFF_COLOR=always` or `never` decide; otherwise colour only when
/// stderr is a terminal and `NO_COLOR` is not set. Decided once per process.
pub fn color() -> bool {
    static C: OnceLock<bool> = OnceLock::new();
    *C.get_or_init(|| match std::env::var("HANDOFF_COLOR").as_deref() {
        Ok("always") => true,
        Ok("never") => false,
        _ => std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal(),
    })
}

fn paint(color: bool, sgr: &str, t: &str) -> String { if color { format!("\x1b[{sgr}m{t}\x1b[0m") } else { t.to_string() } }

const ORB_ROWS: u32 = 10;
static OUT: Mutex<()> = Mutex::new(());

/// The Handoff orb at rest, as `orb_at` draws it at time 1.1 s, fully gathered.
pub fn orb(rows: u32, color: bool) -> Vec<String> { orb_at(rows, color, 1.1, 1.0) }

/// The Handoff orb (the tray's particle sphere) at time `t` in seconds, `k` from 0 (particles spread) to 1
/// (sphere), as `rows` lines of `2 × rows` characters: each cell stands for a patch of the sphere twice as tall
/// as wide, drawn with a character from ` .:-=+*#%@` as dense as the patch is lit, in the patch's own colour when
/// `color`.
pub fn orb_at(rows: u32, color: bool, t: f32, k: f32) -> Vec<String> {
    const SS: u32 = 4;
    const RAMP: [char; 10] = [' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];
    let cols = rows * 2;
    let side = cols * SS;
    let mut c = Canvas::new(side, side);
    Orb::new(7).draw(&mut c, t, k);
    (0..rows).map(|row| (0..cols).map(|x| {
        let mut sum = [0u32; 4];
        for dy in 0..SS * 2 { for dx in 0..SS {
            let i = (((row * SS * 2 + dy) * side + x * SS + dx) * 4) as usize;
            for k in 0..4 { sum[k] += c.rgba[i + k] as u32 }
        } }
        let light = (sum[3] as f32 / (SS * SS * 2 * 255) as f32 * 1.8).min(1.0).powf(0.6);
        let ch = RAMP[((light * RAMP.len() as f32) as usize).min(RAMP.len() - 1)];
        if !color || ch == ' ' { return ch.to_string() }
        let v = |k: usize| (sum[k] as f32 / sum[3] as f32 * 255.0).min(255.0) as u8;
        format!("\x1b[38;2;{};{};{}m{ch}\x1b[0m", v(0), v(1), v(2))
    }).collect()).collect()
}

/// The screen the relay opens with: the orb, and beside it the name and version, the address, how to install
/// a PC, who may log in, where login codes go, and a warning for each program missing from `dist` (or for no
/// `dist` at all); then a rule under which the live events follow.
pub fn header(f: &Facts, color: bool) -> String {
    let dim = |t: &str| paint(color, "2", t);
    let mut side = vec![
        String::new(),
        format!("{} {}", paint(color, "1", "handoff relay"), dim(concat!("v", env!("CARGO_PKG_VERSION")))),
        paint(color, "38;2;100;210;255", &f.address),
        String::new(),
        format!("{} {}", dim("instalar  "), format_args!("irm {}/install | iex", f.address.trim_end_matches('/'))),
        format!("{} {}", dim("entra     "), f.allow.map_or("qualquer e-mail".to_string(), |l| l.join(", "))),
        format!("{} {}", dim("códigos   "), if f.by_email { "por e-mail" } else { "aparecem aqui, no console" }),
    ];
    let missing: Vec<&str> = match f.dist {
        None => crate::install::PROGRAMS.to_vec(),
        Some(dir) => crate::install::PROGRAMS.iter().copied().filter(|p| !dir.join(p).is_file()).collect(),
    };
    if !missing.is_empty() {
        side.push(String::new());
        side.push(paint(color, "33", &format!("▲ o instalador não funciona: faltam {} de 5 programas em {}", missing.len(), f.dist.map_or("HANDOFF_DIST (não definido)".into(), |d| d.display().to_string()))));
    }
    let art = orb(ORB_ROWS, color);
    let mut out = String::from("\n");
    for i in 0..art.len().max(side.len()) {
        out.push_str(&format!("  {}   {}\n", art.get(i).map_or(" ".repeat(20), |s| s.clone()), side.get(i).map_or("", |s| s.as_str())));
    }
    out.push_str(&format!("\n  {}\n", dim(&"─".repeat(72))));
    out
}

/// One console line for `ev` at `hms` (hours, minutes, seconds): the time dimmed, a coloured mark, the text. A
/// login code is printed spaced apart and bold, so it is easy to read out.
pub fn line(hms: (u32, u32, u32), ev: &Event, color: bool) -> String {
    let (mark, sgr, text) = match ev {
        Event::Online(e) => ("●", "32", format!("{e} conectou")),
        Event::Offline(e) => ("○", "2", format!("{e} saiu")),
        Event::CodeSent(e) => ("»", "36", format!("código enviado para {e}")),
        Event::Code { email, code } => ("»", "36", format!("código de {email}   {}", paint(color, "1", &code.chars().map(String::from).collect::<Vec<_>>().join(" ")))),
        Event::LoggedIn(e) => ("√", "32", format!("{e} entrou")),
        Event::Refused { email, why } => ("×", "31", format!("{email} recusado: {why}")),
        Event::Calling { from, to } => ("→", "34", format!("{from} chamou {to}")),
        Event::Paired { a, b } => ("↔", "35", format!("{a} e {b} pareados")),
        Event::Package { from, to, bytes } => ("►", "34", format!("pacote {from} → {to}  {}", size(*bytes))),
        Event::Text { from, to } => ("·", "2", format!("{from} → {to}")),
        Event::Ended { by } => ("–", "2", format!("{by} encerrou uma conexão")),
        Event::Limited(ip) => ("▲", "33", format!("{ip} passou do limite de logins por minuto")),
    };
    format!("  {}  {}  {text}", paint(color, "2", &format!("{:02}:{:02}:{:02}", hms.0, hms.1, hms.2)), paint(color, sgr, mark))
}

fn size(bytes: usize) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

/// Prints `ev` on stderr as a console `line`, stamped with the local time, never in the middle of an orb frame.
pub fn log(ev: Event) {
    use chrono::Timelike;
    let now = chrono::Local::now();
    let text = line((now.hour(), now.minute(), now.second()), &ev, color());
    let _one = OUT.lock().unwrap_or_else(|e| e.into_inner());
    eprintln!("{text}");
}

/// Whether the orb turns: only with colour on a real terminal, so a log file or a panel's log viewer gets the
/// still screen once.
pub fn animated() -> bool { color() && std::io::stderr().is_terminal() }

/// Clears the terminal, prints `header` at the top and keeps the lines below it as the only scrolling area, so
/// events scroll under a fixed header; then a background thread redraws the orb in place about 14 times a
/// second, gathering from spread particles in the first two seconds and turning from then on.
pub fn live(header: &str) {
    let top = header.lines().count() + 1;
    {
        let _one = OUT.lock().unwrap_or_else(|e| e.into_inner());
        eprint!("\x1b[2J\x1b[H{header}\x1b[{top}r\x1b[{top};1H");
    }
    std::thread::spawn(|| {
        for frame in 0u32.. {
            let x = (frame as f32 / 28.0).min(1.0);
            let art = orb_at(ORB_ROWS, true, 1.1 + frame as f32 * 0.07, 1.0 - (1.0 - x).powi(3));
            let mut out = String::from("\x1b7");
            for (i, l) in art.iter().enumerate() { out.push_str(&format!("\x1b[{};3H{l}", i + 2)) }
            out.push_str("\x1b8");
            {
                let _one = OUT.lock().unwrap_or_else(|e| e.into_inner());
                let mut err = std::io::stderr().lock();
                let _ = err.write_all(out.as_bytes());
                let _ = err.flush();
            }
            std::thread::sleep(std::time::Duration::from_millis(70));
        }
    });
}

/// Gives the terminal back its whole height for scrolling, for when the relay stops after `live`.
pub fn restore() {
    let _one = OUT.lock().unwrap_or_else(|e| e.into_inner());
    eprint!("\x1b[r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_says_how_to_install_and_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("handoff.exe"), b"x").unwrap();
        let allow = vec!["@m.com".to_string()];
        let h = header(&Facts { address: "https://relay.m.com/".into(), allow: Some(&allow), by_email: true, dist: Some(dir.path()) }, false);
        assert!(h.contains("irm https://relay.m.com/install | iex") && h.contains("@m.com") && h.contains("por e-mail"), "{h}");
        assert!(h.contains("faltam 4 de 5"), "{h}");
        let h = header(&Facts { address: "http://x".into(), allow: None, by_email: false, dist: None }, false);
        assert!(h.contains("qualquer e-mail") && h.contains("faltam 5 de 5") && h.contains("aparecem aqui"), "{h}");
    }

    #[test]
    fn the_orb_is_round_and_lit_in_the_middle() {
        let rows = orb(9, false);
        assert_eq!(rows.len(), 9);
        assert!(rows.iter().all(|r| r.chars().count() == 18));
        assert!(rows[4].trim().len() > rows[0].trim().len(), "{rows:#?}");
        assert!(orb(9, true)[4].contains("\x1b[38;2;"));
    }

    #[test]
    fn a_code_line_is_easy_to_read_out() {
        let l = line((9, 5, 3), &Event::Code { email: "ana@m.com".into(), code: "482917".into() }, false);
        assert_eq!(l, "  09:05:03  »  código de ana@m.com   4 8 2 9 1 7");
        assert!(line((0, 0, 0), &Event::Package { from: "a".into(), to: "b".into(), bytes: 3 * 1024 * 1024 }, false).ends_with("3.0 MB"));
    }
}
