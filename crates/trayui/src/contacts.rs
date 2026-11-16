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

const MAX_RECENT: usize = 8;

impl Contacts {
    /// Sending to `email` moves it to the top of the recents; the oldest beyond eight drop off.
    pub fn used(&mut self, email: &str) {
        let e = email.trim().to_lowercase();
        self.recent.retain(|r| r != &e);
        self.recent.insert(0, e);
        self.recent.truncate(MAX_RECENT);
    }

    pub fn toggle_fav(&mut self, email: &str) {
        let e = email.trim().to_lowercase();
        if self.favorites.contains(&e) { self.favorites.retain(|f| f != &e) } else { self.favorites.push(e) }
    }

    /// Favourites first, then recents, both filtered by `query`; the flag says "favourite".
    pub fn suggestions(&self, query: &str) -> Vec<(String, bool)> {
        let q = query.trim().to_lowercase();
        let hit = |e: &String| e.contains(&q);
        let favs = self.favorites.iter().filter(|e| hit(e)).map(|e| (e.clone(), true));
        let recent = self.recent.iter().filter(|e| hit(e) && !self.favorites.contains(e)).map(|e| (e.clone(), false));
        favs.chain(recent).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recents_keep_eight_newest_without_repeats() {
        let mut c = Contacts::default();
        for i in 0..10 { c.used(&format!("p{i}@m.com")); }
        c.used("p5@m.com");
        assert_eq!(c.recent.len(), 8);
        assert_eq!(c.recent[0], "p5@m.com");
        assert_eq!(c.recent.iter().filter(|e| *e == "p5@m.com").count(), 1);
        assert!(!c.recent.contains(&"p0@m.com".to_string()));
    }

    #[test]
    fn favorites_come_first_and_never_drop() {
        let mut c = Contacts::default();
        c.used("ana@m.com"); c.used("bob@m.com");
        c.toggle_fav("ana@m.com");
        for i in 0..10 { c.used(&format!("p{i}@m.com")); }
        let s = c.suggestions("");
        assert_eq!(s[0], ("ana@m.com".to_string(), true));
        assert_eq!(c.suggestions("car"), vec![]);
        c.toggle_fav("ana@m.com");
        assert!(c.favorites.is_empty());
    }

    #[test]
    fn emails_are_checked_like_the_relay_does() {
        assert!(valid_email(" Alice@Example.com "));
        for bad in ["", "a", "a@b", "@x.com", "a@@x.com", "a b@x.com"] { assert!(!valid_email(bad), "{bad}"); }
    }
}
