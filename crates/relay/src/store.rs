//! What the relay keeps across restarts.
use std::collections::HashMap;
use std::sync::Mutex;

pub trait Store: Send + Sync {
    fn put_token(&self, token_hash: &str, email: &str);
    fn email_for_token(&self, token_hash: &str) -> Option<String>;
    fn drop_tokens_of(&self, email: &str);
}

#[derive(Default)]
pub struct MemStore { tokens: Mutex<HashMap<String, String>> }

impl Store for MemStore {
    fn put_token(&self, token_hash: &str, email: &str) { self.tokens.lock().unwrap().insert(token_hash.into(), email.into()); }
    fn email_for_token(&self, token_hash: &str) -> Option<String> { self.tokens.lock().unwrap().get(token_hash).cloned() }
    fn drop_tokens_of(&self, email: &str) { self.tokens.lock().unwrap().retain(|_, e| e != email); }
}
