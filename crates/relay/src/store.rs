//! What the relay keeps across restarts.
use std::collections::HashMap;
use std::sync::Mutex;

use proto::msg::{Conn, MailItem};
use redb::ReadableTable;

pub trait Store: Send + Sync {
    fn put_token(&self, token_hash: &str, email: &str);
    fn email_for_token(&self, token_hash: &str) -> Option<String>;
    fn drop_tokens_of(&self, email: &str);
    fn put_pubkey(&self, email: &str, pubkey: &str);
    fn pubkey(&self, email: &str) -> Option<String>;
    fn push_mail(&self, to: &str, item: MailItem);
    /// Newest first.
    fn mailbox(&self, email: &str) -> Vec<MailItem>;
    fn take_mail(&self, email: &str, pkg: &str) -> Option<MailItem>;
    fn put_conn(&self, c: &Conn);
    fn conns_of(&self, email: &str) -> Vec<Conn>;
    fn drop_conn(&self, id: &str) -> Option<Conn>;
    /// The addresses and `@domain`s the admin page let in, on top of `HANDOFF_ALLOW`; empty until set.
    fn extra_allow(&self) -> Vec<String>;
    /// Replaces the list `extra_allow` returns.
    fn set_extra_allow(&self, entries: &[String]);
}

#[derive(Default)]
pub struct MemStore { tokens: Mutex<HashMap<String, String>>, pubkeys: Mutex<HashMap<String, String>>, mail: Mutex<HashMap<String, Vec<MailItem>>>, conns: Mutex<Vec<Conn>>, allow: Mutex<Vec<String>> }

impl Store for MemStore {
    fn put_token(&self, token_hash: &str, email: &str) { self.tokens.lock().unwrap().insert(token_hash.into(), email.into()); }
    fn email_for_token(&self, token_hash: &str) -> Option<String> { self.tokens.lock().unwrap().get(token_hash).cloned() }
    fn drop_tokens_of(&self, email: &str) { self.tokens.lock().unwrap().retain(|_, e| e != email); }
    fn put_pubkey(&self, email: &str, pubkey: &str) { self.pubkeys.lock().unwrap().insert(email.into(), pubkey.into()); }
    fn pubkey(&self, email: &str) -> Option<String> { self.pubkeys.lock().unwrap().get(email).cloned() }
    fn push_mail(&self, to: &str, item: MailItem) { self.mail.lock().unwrap().entry(to.into()).or_default().insert(0, item); }
    fn mailbox(&self, email: &str) -> Vec<MailItem> { self.mail.lock().unwrap().get(email).cloned().unwrap_or_default() }
    fn take_mail(&self, email: &str, pkg: &str) -> Option<MailItem> {
        let mut mail = self.mail.lock().unwrap();
        let items = mail.get_mut(email)?;
        let i = items.iter().position(|m| m.pkg == pkg)?;
        Some(items.remove(i))
    }
    fn put_conn(&self, c: &Conn) { self.conns.lock().unwrap().push(c.clone()); }
    fn conns_of(&self, email: &str) -> Vec<Conn> { self.conns.lock().unwrap().iter().filter(|c| c.a == email || c.b == email).cloned().collect() }
    fn drop_conn(&self, id: &str) -> Option<Conn> {
        let mut conns = self.conns.lock().unwrap();
        let i = conns.iter().position(|c| c.id == id)?;
        Some(conns.remove(i))
    }
    fn extra_allow(&self) -> Vec<String> { self.allow.lock().unwrap().clone() }
    fn set_extra_allow(&self, entries: &[String]) { *self.allow.lock().unwrap() = entries.to_vec(); }
}

/// On-disk store: one redb table per kind, values as JSON (mailboxes as one list per email).
pub struct RedbStore { db: redb::Database }

const TOKENS: redb::TableDefinition<&str, &str> = redb::TableDefinition::new("tokens");
const PUBKEYS: redb::TableDefinition<&str, &str> = redb::TableDefinition::new("pubkeys");
const MAIL: redb::TableDefinition<&str, &str> = redb::TableDefinition::new("mail");
const CONNS: redb::TableDefinition<&str, &str> = redb::TableDefinition::new("conns");
const SETTINGS: redb::TableDefinition<&str, &str> = redb::TableDefinition::new("settings");

impl RedbStore {
    pub fn open(path: &std::path::Path) -> anyhow::Result<RedbStore> {
        let db = redb::Database::create(path)?;
        let w = db.begin_write()?;
        for t in [TOKENS, PUBKEYS, MAIL, CONNS, SETTINGS] { w.open_table(t)?; }
        w.commit()?;
        Ok(RedbStore { db })
    }

    /// `open`, trying again every 250 ms for up to `wait` while another process still holds the database; any other
    /// error, or the database still held after `wait`, is returned.
    pub fn open_waiting(path: &std::path::Path, wait: std::time::Duration) -> anyhow::Result<RedbStore> {
        let until = std::time::Instant::now() + wait;
        loop {
            match Self::open(path) {
                Err(e) if matches!(e.downcast_ref::<redb::DatabaseError>(), Some(redb::DatabaseError::DatabaseAlreadyOpen)) && std::time::Instant::now() < until => {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                r => return r,
            }
        }
    }

    fn get(&self, t: redb::TableDefinition<&str, &str>, k: &str) -> Option<String> {
        let r = self.db.begin_read().ok()?;
        r.open_table(t).ok()?.get(k).ok()?.map(|v| v.value().to_string())
    }

    /// Runs `f` on one table inside a write transaction. A storage failure here is fatal for the relay.
    fn write(&self, t: redb::TableDefinition<&str, &str>, f: impl FnOnce(&mut redb::Table<&str, &str>)) {
        let w = self.db.begin_write().expect("redb write");
        { let mut table = w.open_table(t).expect("redb table"); f(&mut table); }
        w.commit().expect("redb commit");
    }

    fn all(&self, t: redb::TableDefinition<&str, &str>) -> Vec<(String, String)> {
        let Ok(r) = self.db.begin_read() else { return vec![] };
        let Ok(table) = r.open_table(t) else { return vec![] };
        let Ok(iter) = table.iter() else { return vec![] };
        iter.filter_map(|e| e.ok()).map(|(k, v)| (k.value().to_string(), v.value().to_string())).collect()
    }

    fn set_mail(&self, email: &str, items: &[MailItem]) {
        let json = serde_json::to_string(items).expect("mail json");
        self.write(MAIL, |t| { t.insert(email, json.as_str()).expect("redb insert"); });
    }
}

impl Store for RedbStore {
    fn put_token(&self, token_hash: &str, email: &str) { self.write(TOKENS, |t| { t.insert(token_hash, email).expect("redb insert"); }); }
    fn email_for_token(&self, token_hash: &str) -> Option<String> { self.get(TOKENS, token_hash) }
    fn drop_tokens_of(&self, email: &str) {
        let stale: Vec<String> = self.all(TOKENS).into_iter().filter(|(_, e)| e == email).map(|(k, _)| k).collect();
        self.write(TOKENS, |t| for k in &stale { t.remove(k.as_str()).expect("redb remove"); });
    }
    fn put_pubkey(&self, email: &str, pubkey: &str) { self.write(PUBKEYS, |t| { t.insert(email, pubkey).expect("redb insert"); }); }
    fn pubkey(&self, email: &str) -> Option<String> { self.get(PUBKEYS, email) }
    fn push_mail(&self, to: &str, item: MailItem) { let mut items = self.mailbox(to); items.insert(0, item); self.set_mail(to, &items); }
    fn mailbox(&self, email: &str) -> Vec<MailItem> {
        self.get(MAIL, email).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }
    fn take_mail(&self, email: &str, pkg: &str) -> Option<MailItem> {
        let mut items = self.mailbox(email);
        let i = items.iter().position(|m| m.pkg == pkg)?;
        let item = items.remove(i);
        self.set_mail(email, &items);
        Some(item)
    }
    fn put_conn(&self, c: &Conn) {
        let json = serde_json::to_string(c).expect("conn json");
        self.write(CONNS, |t| { t.insert(c.id.as_str(), json.as_str()).expect("redb insert"); });
    }
    fn conns_of(&self, email: &str) -> Vec<Conn> {
        self.all(CONNS).into_iter().filter_map(|(_, j)| serde_json::from_str::<Conn>(&j).ok()).filter(|c| c.a == email || c.b == email).collect()
    }
    fn drop_conn(&self, id: &str) -> Option<Conn> {
        let c: Conn = serde_json::from_str(&self.get(CONNS, id)?).ok()?;
        self.write(CONNS, |t| { t.remove(id).expect("redb remove"); });
        Some(c)
    }
    fn extra_allow(&self) -> Vec<String> { self.get(SETTINGS, "allow").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default() }
    fn set_extra_allow(&self, entries: &[String]) {
        let json = serde_json::to_string(entries).expect("allow json");
        self.write(SETTINGS, |t| { t.insert("allow", json.as_str()).expect("redb insert"); });
    }
}

#[cfg(test)]
mod tests {
    use proto::msg::{Conn, Kind, MailItem};
    use proto::seal::Sealed;

    use super::*;

    fn mail(pkg: &str) -> MailItem { MailItem { pkg: pkg.into(), from: "v@m.com".into(), from_chat: "x".into(), kind: Kind::Loose, summary: Sealed("s".into()), body: Sealed("b".into()), at_ms: 1 } }
    fn conn(id: &str, a: &str, b: &str) -> Conn { Conn { id: id.into(), a: a.into(), a_chat: "x".into(), b: b.into(), b_chat: "y".into() } }

    #[test]
    fn everything_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("relay.redb");
        {
            let s = RedbStore::open(&p).unwrap();
            s.put_token("h1", "v@m.com");
            s.put_pubkey("v@m.com", "PK");
            s.push_mail("c@m.com", mail("p1"));
            s.put_conn(&conn("k1", "v@m.com", "c@m.com"));
            s.set_extra_allow(&["amigo@x.com".into()]);
        }
        let s = RedbStore::open(&p).unwrap();
        assert_eq!(s.email_for_token("h1").as_deref(), Some("v@m.com"));
        assert_eq!(s.pubkey("v@m.com").as_deref(), Some("PK"));
        assert_eq!(s.mailbox("c@m.com").len(), 1);
        assert_eq!(s.conns_of("c@m.com").len(), 1);
        assert_eq!(s.extra_allow(), vec!["amigo@x.com".to_string()]);
    }

    #[test]
    fn a_new_relay_waits_for_the_old_one_to_let_go_of_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("relay.redb");
        let old = RedbStore::open(&p).unwrap();
        old.put_conn(&conn("k1", "v@m.com", "c@m.com"));
        assert!(RedbStore::open_waiting(&p, std::time::Duration::from_millis(300)).is_err(), "still held: gives up");
        let t = std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(400)); drop(old) });
        let new = RedbStore::open_waiting(&p, std::time::Duration::from_secs(5)).unwrap();
        t.join().unwrap();
        assert_eq!(new.conns_of("c@m.com").len(), 1);
    }
}
