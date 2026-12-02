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
    pub local_only: bool,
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

/// The screen the relay opens with, as text: the orb, and beside it the name, version and address, then four
/// setup steps, each marked done (`√`) or recommended (`!`) with the variable that changes it: reach
/// (`local_only`), where the programs come from (`dist` when it holds all five, else the official release), how
/// login codes arrive (`by_email`) and who may log in
/// (`allow`); last, the command that connects a PC. A rule closes it; console lines follow below.
pub fn header(f: &Facts, color: bool) -> String {
    let dim = |t: &str| paint(color, "2", t);
    let url = f.address.trim_end_matches('/');
    let port = url.rsplit(':').next().filter(|p| p.chars().all(|c| c.is_ascii_digit())).unwrap_or("8787");
    let mut side = vec![
        String::new(),
        format!("{} {}", paint(color, "1", "handoff relay"), dim(concat!("v", env!("CARGO_PKG_VERSION")))),
        paint(color, "38;2;100;210;255", url),
        String::new(),
        dim("PRÓXIMOS PASSOS"),
    ];
    let mut step = |mark: &str, title: String, hints: &[String]| {
        let sgr = match mark { "√" => "32", "×" => "31", _ => "33" };
        side.push(format!("{} {title}", paint(color, sgr, mark)));
        for h in hints { side.push(format!("  {}", dim(h))) }
    };
    if f.local_only {
        step("!", "só este PC alcança o relay".into(), &[format!("para a rede toda: HANDOFF_BIND=0.0.0.0:{port}")]);
    } else {
        step("√", format!("endereço {url}"), &[]);
    }
    match f.dist {
        Some(dir) if crate::install::complete(dir) => step("√", format!("programas da sua versão, em {}", dir.display()), &[]),
        _ => step("√", "programas da versão oficial (GitHub)".into(), &["para usar a sua versão: HANDOFF_DIST=<pasta com os 5 .exe>".into()]),
    }
    if f.by_email {
        step("√", "códigos de login vão por e-mail".into(), &[]);
    } else {
        step("!", "códigos de login aparecem aqui, no console".into(), &["por e-mail: HANDOFF_SMTP_URL=smtps://usuário:senha@host:465?from=<remetente>".into()]);
    }
    match f.allow {
        Some(list) => step("√", format!("entram: {}", list.join(", ")), &[]),
        None => step("!", "qualquer e-mail entra".into(), &["para limitar: HANDOFF_ALLOW=@suaempresa.com,ana@gmail.com".into()]),
    }
    if f.local_only || !f.by_email || f.allow.is_none() {
        side.push(dim("mude as variáveis e reinicie o relay"));
    }
    side.push(String::new());
    side.push(format!("{} num PC: {}", paint(color, "38;2;100;210;255", "→"), paint(color, "1", &format!("irm {url}/install | iex"))));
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
    fn the_header_lists_what_is_done_and_what_to_do_next() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("handoff.exe"), b"x").unwrap();
        let allow = vec!["@m.com".to_string()];
        let h = header(&Facts { address: "https://relay.m.com/".into(), allow: Some(&allow), by_email: true, dist: Some(dir.path()), local_only: false }, false);
        assert!(h.contains("num PC: irm https://relay.m.com/install | iex") && h.contains("entram: @m.com") && h.contains("√ códigos de login vão por e-mail"), "{h}");
        assert!(h.contains("versão oficial") && h.contains("HANDOFF_DIST=<pasta com os 5 .exe>"), "a folder with one program is not a build: {h}");
        for p in crate::install::PROGRAMS { std::fs::write(dir.path().join(p), b"x").unwrap() }
        let h = header(&Facts { address: "https://relay.m.com".into(), allow: Some(&allow), by_email: true, dist: Some(dir.path()), local_only: false }, false);
        assert!(h.contains("programas da sua versão") && !h.contains("reinicie"), "{h}");
        let h = header(&Facts { address: "http://127.0.0.1:8799".into(), allow: None, by_email: false, dist: None, local_only: true }, false);
        for want in ["HANDOFF_BIND=0.0.0.0:8799", "HANDOFF_SMTP_URL=", "HANDOFF_ALLOW=", "reinicie o relay"] { assert!(h.contains(want), "{want}: {h}") }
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
