//! The daemon's own files: keys, login token, local secret, config and state.
use std::fs;
use std::io::Write;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64URL};
use proto::msg::Conn;
use proto::seal::KeyPair;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::paths::Paths;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Config { pub relay: String, pub email: Option<String> }
impl Default for Config { fn default() -> Self { Config { relay: "http://127.0.0.1:8787".into(), email: None } } }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ConnLink { pub conn: Conn, pub my_chat: String,
    /// The chat's session id: a renamed chat is still found (links from before it have none).
    #[serde(default)] pub my_chat_id: String,
    #[serde(default)] pub peer_key: String,
    #[serde(default)] pub last_at: u64 }

/// A text from `conn` that was filed in this account's mailbox as package `pkg` because its chat was not open.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Parked { pub pkg: String, pub conn: String }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DaemonState { pub conns: Vec<ConnLink>, pub delivered: Vec<String>, #[serde(default)] pub hidden: bool, #[serde(default)] pub paused: bool,
    /// Texts parked in the mailbox, delivered on their own once their chat is open again.
    #[serde(default)] pub parked: Vec<Parked> }

#[derive(Clone)]
pub struct DaemonStore { pub paths: Paths }

impl DaemonStore {
    pub fn new(paths: Paths) -> std::io::Result<DaemonStore> { paths.ensure()?; Ok(DaemonStore { paths }) }

    fn read(&self, name: &str) -> Option<String> { fs::read_to_string(self.paths.file(name)).ok() }

    /// Replaces `name` with `data` all at once: writes `<name>.tmp` (0600 from the first byte), flushes it to disk
    /// and renames it over `name`, so a reader or a crash sees either the whole old file or the whole new one.
    fn write_private(&self, name: &str, data: &str) {
        let p = self.paths.file(name);
        let tmp = self.paths.file(&format!("{name}.tmp"));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); }
        let mut f = opts.open(&tmp).expect("write daemon file");
        f.write_all(data.as_bytes()).expect("write daemon file");
        f.sync_all().expect("write daemon file");
        drop(f);
        #[cfg(unix)]
        { use std::os::unix::fs::PermissionsExt; fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).expect("chmod daemon file"); }
        fs::rename(&tmp, &p).expect("write daemon file");
    }

    pub fn keys(&self) -> KeyPair {
        if let Some(k) = self.read("keys.json").and_then(|s| serde_json::from_str::<String>(&s).ok()).and_then(|s| KeyPair::from_secret_b64(&s).ok()) { return k; }
        let k = KeyPair::generate();
        self.write_private("keys.json", &serde_json::to_string(&k.secret_b64()).unwrap());
        k
    }

    pub fn token(&self) -> Option<String> { self.read("token").filter(|t| !t.is_empty()) }
    pub fn set_token(&self, t: Option<&str>) { self.write_private("token", t.unwrap_or("")); }

    pub fn local_secret(&self) -> String {
        if let Some(s) = self.read("local.secret").filter(|s| !s.is_empty()) { return s; }
        let mut raw = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw);
        let s = B64URL.encode(raw);
        self.write_private("local.secret", &s);
        s
    }

    pub fn config(&self) -> Config { self.read("config.json").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default() }
    pub fn set_config(&self, c: &Config) { self.write_private("config.json", &serde_json::to_string_pretty(c).unwrap()); }
    pub fn state(&self) -> DaemonState { self.read("state.json").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default() }
    pub fn set_state(&self, s: &DaemonState) { self.write_private("state.json", &serde_json::to_string_pretty(s).unwrap()); }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::paths::Paths;

    #[cfg(unix)]
    fn mode(p: &std::path::Path) -> u32 { std::fs::metadata(p).unwrap().permissions().mode() & 0o777 }

    #[cfg(unix)]
    #[test]
    fn secrets_are_private_files() {
        let dir = tempfile::tempdir().unwrap();
        let s = DaemonStore::new(Paths::new(dir.path().join("h"))).unwrap();
        s.keys(); s.set_token(Some("t")); s.local_secret();
        let root = dir.path().join("h");
        assert_eq!(mode(&root), 0o700);
        for f in ["keys.json", "token", "local.secret"] { assert_eq!(mode(&root.join(f)), 0o600, "{f}"); }
    }

    #[cfg(unix)]
    #[test]
    fn a_write_replaces_the_whole_file_at_once() {
        use std::io::Read;
        let dir = tempfile::tempdir().unwrap();
        let s = DaemonStore::new(Paths::new(dir.path().join("h"))).unwrap();
        s.set_config(&Config { relay: "http://um".into(), email: Some("a@m.com".into()) });
        let mut before = std::fs::File::open(dir.path().join("h/config.json")).unwrap();
        s.set_config(&Config { relay: "http://dois".into(), email: None });
        let mut old = String::new();
        before.read_to_string(&mut old).unwrap();
        assert!(old.contains("http://um") && old.contains("a@m.com"), "the earlier reader sees the earlier file whole: {old}");
        assert_eq!(s.config().relay, "http://dois");
        assert!(!dir.path().join("h/config.json.tmp").exists());
    }

    #[test]
    fn a_leftover_temp_file_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let s = DaemonStore::new(Paths::new(dir.path().join("h"))).unwrap();
        let key = s.keys().public_b64();
        std::fs::write(dir.path().join("h/keys.json.tmp"), "{\"cort").unwrap();
        assert_eq!(s.keys().public_b64(), key);
    }

    #[test]
    fn keys_and_secret_are_stable_across_reads() {
        let dir = tempfile::tempdir().unwrap();
        let s = DaemonStore::new(Paths::new(dir.path().join("h"))).unwrap();
        assert_eq!(s.keys().public_b64(), s.keys().public_b64());
        assert_eq!(s.local_secret(), s.local_secret());
        assert_eq!(s.config().relay, "http://127.0.0.1:8787");
    }
}
