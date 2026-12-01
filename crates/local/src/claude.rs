use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The `claude` to run: `env` (`HANDOFF_CLAUDE`) when set and not empty; else the user's own install,
/// `<home>/.local/bin/claude.exe` when `windows` or `<home>/.local/bin/claude` otherwise, when that file exists;
/// else `claude`, found through PATH.
pub fn resolve(env: Option<OsString>, home: &Path, windows: bool) -> PathBuf {
    if let Some(e) = env.filter(|e| !e.is_empty()) { return e.into() }
    let own = home.join(".local/bin").join(if windows { "claude.exe" } else { "claude" });
    if own.is_file() { own } else { "claude".into() }
}

/// `resolve` for this process, read on every call: `HANDOFF_CLAUDE`, the user's home (`HOME`, else `USERPROFILE`)
/// and `cfg!(windows)`.
pub fn current() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default();
    resolve(std::env::var_os("HANDOFF_CLAUDE"), Path::new(&home), cfg!(windows))
}

/// Why a `claude` run failed, in at most 500 characters, parts joined by `: ` and empty parts left out:
/// `exit <code>` (`exit ?` without one), the first 200 characters of `stderr`, and from `stdout` the first 200
/// characters of the `result` field of its last `{"type":"result"}` line, or else its last 200 characters.
pub fn failure(code: Option<i32>, stdout: &str, stderr: &str) -> String {
    let tail = |s: &str| { let n = s.chars().count(); s.chars().skip(n.saturating_sub(200)).collect::<String>() };
    let result = stdout.lines().rev()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|v| v["type"] == "result")
        .and_then(|v| v["result"].as_str().map(str::to_string));
    let parts = [
        format!("exit {}", code.map_or("?".into(), |c| c.to_string())),
        stderr.trim().chars().take(200).collect(),
        result.map_or_else(|| tail(stdout.trim()), |r| r.chars().take(200).collect()),
    ];
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(": ").chars().take(500).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn failure_tells_the_login_problem() {
        let out = r#"{"type":"result","subtype":"success","is_error":true,"result":"Invalid API key · Please run /login"}"#;
        let m = failure(Some(1), out, "");
        assert!(m.contains("exit 1") && m.contains("Please run /login"), "{m}");
    }
    #[test] fn failure_keeps_stderr_and_stays_short() {
        let m = failure(Some(2), &"x".repeat(5000), "boom");
        assert!(m.contains("boom") && m.chars().count() <= 500, "{m}");
    }

    #[test] fn env_wins() { let d = tempfile::tempdir().unwrap(); assert_eq!(resolve(Some("C:/x/claude.exe".into()), d.path(), true), PathBuf::from("C:/x/claude.exe")); }
    #[test] fn user_install_before_path() { let d = tempfile::tempdir().unwrap(); let p = d.path().join(".local/bin/claude.exe"); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(&p, b"").unwrap(); assert_eq!(resolve(None, d.path(), true), p); }
    #[test] fn falls_back_to_path() { let d = tempfile::tempdir().unwrap(); assert_eq!(resolve(None, d.path(), true), PathBuf::from("claude")); assert_eq!(resolve(None, d.path(), false), PathBuf::from("claude")); }
    #[test] fn empty_env_is_ignored() { let d = tempfile::tempdir().unwrap(); assert_eq!(resolve(Some("".into()), d.path(), false), PathBuf::from("claude")); }
}
