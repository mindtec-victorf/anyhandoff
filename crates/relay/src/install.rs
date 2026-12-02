//! What a new PC downloads from the relay: the one-line installer and the programs it fetches.

const TEMPLATE: &str = include_str!("../../../scripts/install.ps1.tmpl");

/// The only files `/download/` serves.
pub const PROGRAMS: [&str; 5] = ["handoffd.exe", "handoff.exe", "handoff-mcp.exe", "handoff-tray.exe", "relay.exe"];

pub const RELEASES: &str = "https://github.com/mindtec-victorf/anyhandoff/releases/latest/download";

/// Whether `dir` holds all five `PROGRAMS`, so a relay serves its own build of them.
pub fn complete(dir: &std::path::Path) -> bool { PROGRAMS.iter().all(|p| dir.join(p).is_file()) }

/// The installer, pointing at the relay it came from.
pub fn install_script(base_url: &str) -> String { TEMPLATE.replace("{{RELAY}}", base_url.trim_end_matches('/')) }

/// `raw` when it names one of the programs exactly; anything else (paths, other files) is `None`.
pub fn download_name(raw: &str) -> Option<&'static str> { PROGRAMS.iter().copied().find(|p| *p == raw) }

/// The address the installer will call back: the request's `Host`, only if it looks like one.
pub fn base_url(host: Option<&str>) -> Option<String> {
    let h = host?.trim();
    (!h.is_empty() && h.len() <= 255 && h.chars().all(|c| c.is_ascii_alphanumeric() || ".:-[]".contains(c))).then(|| format!("http://{h}"))
}

/// The address the installer points at: `public` (`HANDOFF_PUBLIC_URL`, for a relay behind an HTTPS proxy) when it is
/// an `http://` or `https://` address with only address characters, else `base_url(host)`.
pub fn installer_base(public: Option<&str>, host: Option<&str>) -> Option<String> {
    let public = public.map(|p| p.trim().trim_end_matches('/')).filter(|p| {
        let rest = p.strip_prefix("https://").or_else(|| p.strip_prefix("http://")).unwrap_or_default();
        base_url(Some(rest)).is_some()
    });
    public.map(str::to_string).or_else(|| base_url(host))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn a_relay_behind_https_points_the_installer_at_its_public_address() {
        assert_eq!(installer_base(Some("https://handoff.exemplo.com/"), Some("127.0.0.1:8787")), Some("https://handoff.exemplo.com".into()));
        assert_eq!(installer_base(None, Some("192.168.15.14:8787")), Some("http://192.168.15.14:8787".into()));
        for bad in ["ftp://x", "https://x\"; rm", "https://a b", "https://"] { assert_eq!(installer_base(Some(bad), Some("h:1")), Some("http://h:1".into()), "{bad}") }
    }

    #[test] fn only_the_programs_can_be_downloaded() {
        assert_eq!(download_name("handoff-tray.exe"), Some("handoff-tray.exe"));
        for bad in ["relay.redb", "../relay.exe", "..%2Frelay.exe", "C:\\x.exe", "HANDOFF-TRAY.EXE", ""] { assert_eq!(download_name(bad), None, "{bad}") }
    }
    #[test] fn a_strange_host_is_refused() {
        assert_eq!(base_url(Some("192.168.15.14:8787")), Some("http://192.168.15.14:8787".into()));
        for bad in ["x\"; Remove-Item C:\\ #", "a b", ""] { assert_eq!(base_url(Some(bad)), None, "{bad}") }
        assert_eq!(base_url(None), None);
    }
    #[test] fn reinstalling_stops_every_program_first_and_downloads_fast() {
        let s = install_script("http://192.168.15.14:8787");
        // a running relay (hosting) or handoff-mcp (a Claude session) would lock its file
        let stop = s.lines().find(|l| l.contains("Get-Process handoff")).unwrap_or_default().to_string();
        for p in ["handoff-tray", "handoffd", "handoff-mcp", "relay"] { assert!(stop.contains(p), "{p} in: {stop}") }
        // Windows PowerShell 5.1 crawls while drawing the download progress bar
        assert!(s.contains("$ProgressPreference = \"SilentlyContinue\""));
        // `handoff` works from any new terminal
        assert!(s.contains("SetEnvironmentVariable(\"Path\""));
        // runs in its own scope: nothing leaks into the friend's PowerShell session
        assert!(s.trim_start().lines().find(|l| !l.starts_with('#')).is_some_and(|l| l.starts_with("& {")));
    }
    #[test] fn the_script_points_at_its_relay() {
        let s = install_script("http://192.168.15.14:8787");
        assert!(s.contains("http://192.168.15.14:8787") && !s.contains("{{RELAY}}"));
        for f in ["handoffd.exe", "handoff.exe", "handoff-tray.exe"] { assert!(s.contains(f), "{f}") }
    }

    #[test] fn a_blocked_program_leaves_the_pc_untouched() {
        let s = install_script("http://192.168.15.14:8787");
        // Smart App Control blocks unsigned programs: try one before writing PATH or shortcuts
        let probe = s.find("Start-Process $probe").expect("a test run of handoff.exe");
        for later in ["SetEnvironmentVariable(\"HANDOFF_RELAY\"", "SetEnvironmentVariable(\"Path\"", "CreateShortcut"] {
            assert!(probe < s.find(later).unwrap_or(0), "{later} comes after the test run");
        }
        assert!(s.contains("Controle Inteligente de Aplicativos"), "says why it stopped");
    }

    #[test] fn a_program_that_refuses_to_stop_does_not_abort_the_install() {
        let s = install_script("http://192.168.15.14:8787");
        // one process already exiting (or run as admin) must not end the script with a red error
        let stop = s.lines().find(|l| l.contains("Stop-Process")).unwrap_or_default();
        assert!(stop.split("Stop-Process").nth(1).unwrap_or_default().contains("-ErrorAction SilentlyContinue"), "{stop}");
        // and the files are free before the downloads overwrite them, or the person learns why not
        assert!(s.contains("Feche o Handoff"), "says what to do when a program is still running");
    }

    fn render(relay: &str) -> String { install_script(relay) }

    #[test] fn installer_never_asks() { let s = render("http://r:8787"); for bad in ["Read-Host", "pause", "exit "] { assert!(!s.contains(bad), "{bad}"); } }
    #[test] fn installer_checks_smart_app_control_both_states() { let s = render("http://r:8787"); assert!(s.contains("VerifiedAndReputablePolicyState") && s.contains("-in 1, 2")); }
    #[test] fn installer_reads_the_probe_exit_code() { let s = render("http://r:8787"); assert!(s.contains("-1073741515")); }
    #[test] fn installer_ends_with_a_result_line() { let s = render("http://r:8787"); assert!(s.contains("RESULTADO PRONTO") && s.contains("RESULTADO PENDENTE") && s.contains("doctor")); }
    #[test] fn installer_installs_claude_code_when_missing() { let s = render("http://r:8787"); assert!(s.contains("https://claude.ai/install.ps1") && s.contains("HANDOFF_CLAUDE")); }
}
