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
    #[serde(default)] pub my_chat_id: String }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DaemonState { pub conns: Vec<ConnLink>, pub delivered: Vec<String>, #[serde(default)] pub hidden: bool }

#[derive(Clone)]
pub struct DaemonStore { pub paths: Paths }

impl DaemonStore {
    pub fn new(paths: Paths) -> std::io::Result<DaemonStore> { paths.ensure()?; Ok(DaemonStore { paths }) }

    fn read(&self, name: &str) -> Option<String> { fs::read_to_string(self.paths.file(name)).ok() }

    /// Secrets are written 0600 from the first byte.
    fn write_private(&self, name: &str, data: &str) {
        let p = self.paths.file(name);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); }
        let mut f = opts.open(&p).expect("write daemon file");
        f.write_all(data.as_bytes()).expect("write daemon file");
        #[cfg(unix)]
        { use std::os::unix::fs::PermissionsExt; fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).expect("chmod daemon file"); }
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

    #[test]
    fn keys_and_secret_are_stable_across_reads() {
        let dir = tempfile::tempdir().unwrap();
        let s = DaemonStore::new(Paths::new(dir.path().join("h"))).unwrap();
        assert_eq!(s.keys().public_b64(), s.keys().public_b64());
        assert_eq!(s.local_secret(), s.local_secret());
        assert_eq!(s.config().relay, "http://127.0.0.1:8787");
    }
}
