//! Recent and favourite contacts, kept by the tray app.
use serde::{Deserialize, Serialize};

/// Same rule as the relay's: one `@`, a non-empty local part, a dotted domain, no spaces.
pub fn valid_email(s: &str) -> bool {
    let e = s.trim();
    let Some((local, domain)) = e.split_once('@') else { return false };
    !local.is_empty() && !domain.contains('@') && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !e.contains(char::is_whitespace)
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Contacts { pub recent: Vec<String>, pub favorites: Vec<String> }
