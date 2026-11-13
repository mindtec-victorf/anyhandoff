//! What the relay keeps across restarts.
use std::collections::HashMap;
use std::sync::Mutex;

use proto::msg::MailItem;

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
}

#[derive(Default)]
pub struct MemStore { tokens: Mutex<HashMap<String, String>>, pubkeys: Mutex<HashMap<String, String>>, mail: Mutex<HashMap<String, Vec<MailItem>>> }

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
}
