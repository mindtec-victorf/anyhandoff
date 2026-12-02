use std::io::IsTerminal;
use std::path::Path;
use std::sync::OnceLock;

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

/// The Handoff orb (the tray's particle sphere at rest) as `rows` lines of text, two pixels per character
/// cell. In colour each cell is a half block with the top pixel as foreground and the bottom one as background;
/// without colour, a character whose density follows the light of both pixels.
pub fn orb(rows: u32, color: bool) -> Vec<String> {
    const SS: u32 = 4;
    let side = rows * 2;
    let mut c = Canvas::new(side * SS, side * SS);
    Orb::new(7).draw(&mut c, 1.1, 1.0);
    let px = |x: u32, y: u32| {
        let mut sum = [0u32; 4];
        for dy in 0..SS { for dx in 0..SS {
            let i = (((y * SS + dy) * side * SS + x * SS + dx) * 4) as usize;
            for k in 0..4 { sum[k] += c.rgba[i + k] as u32 }
        } }
        if sum[3] == 0 { return [0, 0, 0, 0] }
        let a = sum[3] as f32 / (SS * SS * 255) as f32;
        let light = (a * 1.8).min(1.0).powf(0.45);
        let c = |v: u32| (v as f32 / sum[3] as f32 * 255.0 * light).min(255.0) as u8;
        [c(sum[0]), c(sum[1]), c(sum[2]), (light * 255.0) as u8]
    };
    (0..rows).map(|row| (0..side).map(|x| {
        let (t, b) = (px(x, row * 2), px(x, row * 2 + 1));
        let lit = |p: [u8; 4]| p[3] > 24;
        if !color {
            let light = (t[3] as u32 + b[3] as u32) / 2;
            return [' ', '.', ':', '+', '*', '#', '@'][(light as usize * 7 / 256).min(6)].to_string();
        }
        match (lit(t), lit(b)) {
            (false, false) => " ".to_string(),
            (true, false) => format!("\x1b[38;2;{};{};{}m▀\x1b[0m", t[0], t[1], t[2]),
            (false, true) => format!("\x1b[38;2;{};{};{}m▄\x1b[0m", b[0], b[1], b[2]),
            (true, true) => format!("\x1b[38;2;{};{};{};48;2;{};{};{}m▀\x1b[0m", t[0], t[1], t[2], b[0], b[1], b[2]),
        }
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
    let art = orb(9, color);
    let mut out = String::from("\n");
    for i in 0..art.len().max(side.len()) {
        out.push_str(&format!("  {}   {}\n", art.get(i).map_or(" ".repeat(18), |s| s.clone()), side.get(i).map_or("", |s| s.as_str())));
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
        Event::CodeSent(e) => ("✉", "36", format!("código enviado para {e}")),
        Event::Code { email, code } => ("✉", "36", format!("código de {email}   {}", paint(color, "1", &code.chars().map(String::from).collect::<Vec<_>>().join(" ")))),
        Event::LoggedIn(e) => ("✓", "32", format!("{e} entrou")),
        Event::Refused { email, why } => ("✕", "31", format!("{email} recusado: {why}")),
        Event::Calling { from, to } => ("⇢", "34", format!("{from} chamou {to}")),
        Event::Paired { a, b } => ("⇄", "35", format!("{a} e {b} pareados")),
        Event::Package { from, to, bytes } => ("→", "34", format!("pacote {from} → {to}  {}", size(*bytes))),
        Event::Text { from, to } => ("›", "2", format!("{from} → {to}")),
        Event::Ended { by } => ("─", "2", format!("{by} encerrou uma conexão")),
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

/// Prints `ev` on stderr as a console `line`, stamped with the local time.
pub fn log(ev: Event) {
    use chrono::Timelike;
    let now = chrono::Local::now();
    eprintln!("{}", line((now.hour(), now.minute(), now.second()), &ev, color()));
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
        assert_eq!(l, "  09:05:03  ✉  código de ana@m.com   4 8 2 9 1 7");
        assert!(line((0, 0, 0), &Event::Package { from: "a".into(), to: "b".into(), bytes: 3 * 1024 * 1024 }, false).ends_with("3.0 MB"));
    }
}
