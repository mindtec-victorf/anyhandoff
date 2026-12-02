use std::path::Path;

pub struct Facts<'a> {
    pub address: String,
    pub allow: Option<&'a [String]>,
    pub mail: String,
    pub db: &'a str,
    pub dist: Option<&'a Path>,
}

const LOGO: &str = r"
   _                     _        __  __
  | |__   __ _ _ __   __| | ___  / _|/ _|
  | '_ \ / _` | '_ \ / _` |/ _ \| |_| |_
  | | | | (_| | | | | (_| | (_) |  _|  _|
  |_| |_|\__,_|_| |_|\__,_|\___/|_| |_|   relay";

/// The screen the relay prints on start: the logo, then one line each for the address, the installer command,
/// who may log in, where login codes go, the database and the programs on offer (how many of the five are in
/// `dist`, and which are missing).
pub fn banner(f: &Facts) -> String {
    let who = match f.allow {
        Some(list) => list.join(", "),
        None => "qualquer e-mail (relay sem lista)".into(),
    };
    let programs = match f.dist {
        None => "nenhum (HANDOFF_DIST não definido): o instalador não funciona".into(),
        Some(dir) => {
            let missing: Vec<&str> = crate::install::PROGRAMS.iter().copied().filter(|p| !dir.join(p).is_file()).collect();
            if missing.is_empty() { format!("os 5 em {}", dir.display()) } else { format!("faltam {} em {}: {}", missing.len(), dir.display(), missing.join(", ")) }
        }
    };
    let rows = [
        ("Endereço", f.address.clone()),
        ("Instalar", format!("irm {}/install | iex", f.address.trim_end_matches('/'))),
        ("Quem entra", who),
        ("Códigos", f.mail.clone()),
        ("Banco", f.db.to_string()),
        ("Programas", programs),
    ];
    let mut out = format!("{LOGO}\n\n");
    for (k, v) in rows { out.push_str(&format!("  {k:<11} {v}\n")); }
    out
}

/// A login code framed so it stands out in a log: the e-mail and the digits spaced apart.
pub fn code_box(email: &str, code: &str) -> String {
    let digits = code.chars().map(String::from).collect::<Vec<_>>().join(" ");
    let inner = format!("  {email}   {digits}  ");
    let width = inner.chars().count().max(22);
    let title = " código de login ";
    format!("  ┌─{title}{}┐\n  │{inner:<width$}│\n  └{}┘", "─".repeat(width - 1 - title.chars().count()), "─".repeat(width))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banner_says_how_to_install_and_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("handoff.exe"), b"x").unwrap();
        let allow = vec!["@m.com".to_string()];
        let b = banner(&Facts { address: "https://relay.m.com/".into(), allow: Some(&allow), mail: "por e-mail".into(), db: "/data/relay.redb", dist: Some(dir.path()) });
        assert!(b.contains("irm https://relay.m.com/install | iex"), "{b}");
        assert!(b.contains("@m.com") && b.contains("faltam 4") && !b.contains("faltam 4 em x: handoff.exe"), "{b}");
        assert!(banner(&Facts { address: "http://x".into(), allow: None, mail: String::new(), db: "", dist: None }).contains("qualquer e-mail"));
    }

    #[test]
    fn the_code_box_lines_up() {
        let b = code_box("ana@m.com", "482917");
        assert!(b.contains("4 8 2 9 1 7") && b.contains("ana@m.com"), "{b}");
        let widths: Vec<usize> = b.lines().map(|l| l.chars().count()).collect();
        assert!(widths.iter().all(|w| *w == widths[0]), "{b}");
    }
}
