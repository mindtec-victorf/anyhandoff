use std::path::{Path, PathBuf};

/// The relay this PC uses: `HANDOFF_RELAY`, else `relay` in the daemon's `config.json`
/// (`HANDOFF_DIR`, else `~/.handoff`). `None` when neither says.
pub fn relay_url() -> Option<String> {
    if let Ok(r) = std::env::var("HANDOFF_RELAY") { return Some(r) }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)?;
    let dir = std::env::var_os("HANDOFF_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".handoff"));
    let cfg = std::fs::read_to_string(dir.join("config.json")).ok()?;
    relay_of_config(&cfg)
}

/// The `"relay"` string of a daemon `config.json` text, without a JSON parser.
fn relay_of_config(cfg: &str) -> Option<String> {
    let rest = &cfg[cfg.find("\"relay\"")? + 7..];
    let rest = &rest[rest.find('"')? + 1..];
    Some(rest[..rest.find('"')?].to_string())
}

/// The version the installer wrote next to the programs in `dir` (its `version` file), trimmed.
pub fn installed_version(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("version")).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// The PowerShell line that runs the relay's installer in update mode (`HANDOFF_UPDATE=1`: the
/// programs come from the official release, and an install already on its version is left as it is).
/// `None` for an address that could break out of the command.
pub fn update_command(relay: &str) -> Option<String> {
    let r = relay.trim().trim_end_matches('/');
    let ok = r.starts_with("http") && r.chars().all(|c| c.is_ascii_alphanumeric() || ":/.-[]".contains(c));
    ok.then(|| format!("$env:HANDOFF_UPDATE='1'; irm {r}/install | iex"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_update_command_only_takes_a_plain_address() {
        assert_eq!(update_command("http://100.85.152.75:8787/").as_deref(), Some("$env:HANDOFF_UPDATE='1'; irm http://100.85.152.75:8787/install | iex"));
        for bad in ["http://x; Remove-Item C:\\", "http://x`id`", "ftp://x", ""] { assert_eq!(update_command(bad), None, "{bad}") }
    }

    #[test]
    fn the_relay_comes_from_the_daemon_config() {
        assert_eq!(relay_of_config("{\n  \"relay\": \"http://127.0.0.1:8787\",\n  \"email\": null\n}").as_deref(), Some("http://127.0.0.1:8787"));
        assert_eq!(relay_of_config("{}"), None);
    }

    #[test]
    fn the_installed_version_is_the_file_next_to_the_programs() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(installed_version(d.path()), None);
        std::fs::write(d.path().join("version"), "abc\n").unwrap();
        assert_eq!(installed_version(d.path()).as_deref(), Some("abc"));
    }
}
