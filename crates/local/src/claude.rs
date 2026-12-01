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

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn env_wins() { let d = tempfile::tempdir().unwrap(); assert_eq!(resolve(Some("C:/x/claude.exe".into()), d.path(), true), PathBuf::from("C:/x/claude.exe")); }
    #[test] fn user_install_before_path() { let d = tempfile::tempdir().unwrap(); let p = d.path().join(".local/bin/claude.exe"); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(&p, b"").unwrap(); assert_eq!(resolve(None, d.path(), true), p); }
    #[test] fn falls_back_to_path() { let d = tempfile::tempdir().unwrap(); assert_eq!(resolve(None, d.path(), true), PathBuf::from("claude")); assert_eq!(resolve(None, d.path(), false), PathBuf::from("claude")); }
    #[test] fn empty_env_is_ignored() { let d = tempfile::tempdir().unwrap(); assert_eq!(resolve(Some("".into()), d.path(), false), PathBuf::from("claude")); }
}
