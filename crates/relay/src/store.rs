//! What the relay keeps across restarts.
use std::collections::HashMap;
use std::sync::Mutex;

pub trait Store: Send + Sync {
    fn put_token(&self, token_hash: &str, email: &str);
    fn email_for_token(&self, token_hash: &str) -> Option<String>;
    fn drop_tokens_of(&self, email: &str);
    fn put_pubkey(&self, email: &str, pubkey: &str);
    fn pubkey(&self, email: &str) -> Option<String>;
}

#[derive(Default)]
pub struct MemStore { tokens: Mutex<HashMap<String, String>>, pubkeys: Mutex<HashMap<String, String>> }

impl Store for MemStore {
    fn put_token(&self, token_hash: &str, email: &str) { self.tokens.lock().unwrap().insert(token_hash.into(), email.into()); }
    fn email_for_token(&self, token_hash: &str) -> Option<String> { self.tokens.lock().unwrap().get(token_hash).cloned() }
    fn drop_tokens_of(&self, email: &str) { self.tokens.lock().unwrap().retain(|_, e| e != email); }
    fn put_pubkey(&self, email: &str, pubkey: &str) { self.pubkeys.lock().unwrap().insert(email.into(), pubkey.into()); }
    fn pubkey(&self, email: &str) -> Option<String> { self.pubkeys.lock().unwrap().get(email).cloned() }
}
