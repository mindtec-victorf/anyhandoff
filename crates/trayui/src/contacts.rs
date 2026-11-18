//! Recent and favourite contacts, kept by the tray app.
use proto::msg::{Person, Status};
use serde::{Deserialize, Serialize};

/// Same rule as the relay's: one `@`, a non-empty local part, a dotted domain, no spaces.
pub use proto::email::valid_email;

/// One line of the contact list: a known address, or an invite to a new one.
#[derive(Clone, Debug, PartialEq)]
pub struct Row { pub email: String, pub fav: bool, pub invite: bool, /// A colleague the relay lists: online, or in "não perturbe".
    pub online: Option<Status> }

/// The list shows at most this many rows, so the box fits its window.
pub const MAX_ROWS: usize = 6;
/// Rows kept for "Da sua empresa" even when the recents could fill the list.
const COMPANY_ROWS: usize = 3;

/// What a row shows as the name: the address before the "@" (Handoff knows emails, not names).
pub fn display_name(email: &str) -> &str { email.split('@').next().unwrap_or(email) }

/// A steady colour per address for the row's little orb (FNV-1a of the email, 0..360).
pub fn hue_of(email: &str) -> f32 {
    (email.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193)) % 360) as f32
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

    /// The prototype's list: "Favoritos" then "Recentes"; while typing, "Contatos" that match.
    /// Then "Da sua empresa" (colleagues online the relay lists, not already above) and, for a
    /// full address nobody has yet, "Novo contato". At most `MAX_ROWS` rows in all.
    pub fn sections(&self, query: &str, people: &[Person]) -> Vec<(&'static str, Vec<Row>)> {
        let q = query.trim().to_lowercase();
        let row = |(email, fav): (String, bool)| Row { email, fav, invite: false, online: None };
        let mut out: Vec<(&'static str, Vec<Row>)> = if q.is_empty() {
            let all = self.suggestions("");
            vec![("Favoritos", all.iter().filter(|x| x.1).cloned().map(row).collect()), ("Recentes", all.into_iter().filter(|x| !x.1).map(row).collect())]
        } else {
            vec![("Contatos", self.suggestions(&q).into_iter().map(row).collect())]
        };
        let known = |e: &str| self.favorites.iter().chain(&self.recent).any(|k| k == e);
        let mut company: Vec<Row> = people.iter().map(|p| p.email.to_lowercase())
            .zip(people.iter().map(|p| p.status))
            .filter(|(e, _)| e.contains(&q) && !known(e))
            .map(|(email, s)| Row { email, fav: false, invite: false, online: Some(s) }).collect();
        let mut left = MAX_ROWS - company.len().min(COMPANY_ROWS);
        for (_, rows) in &mut out { rows.truncate(left); left -= rows.len(); }
        let listed = |e: &str| known(e) || company.iter().any(|r| r.email == e);
        let invite = valid_email(&q) && !listed(&q);
        company.truncate(MAX_ROWS - out.iter().map(|x| x.1.len()).sum::<usize>());
        out.push(("Da sua empresa", company));
        if invite { out.push(("Novo contato", vec![Row { email: q.clone(), fav: false, invite: true, online: None }])) }
        out
    }

    /// The rows in display order, as `ContactPick` and the arrow keys count them.
    pub fn flat(&self, query: &str, people: &[Person]) -> Vec<Row> { self.sections(query, people).into_iter().flat_map(|s| s.1).collect() }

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

    #[test]
    fn sections_follow_the_prototype() {
        let mut c = Contacts::default();
        for e in ["ana@m.com", "bia@m.com", "bob@m.com"] { c.used(e) }
        c.toggle_fav("bia@m.com");
        let s = c.sections("", &[]);
        assert_eq!(s.iter().map(|x| x.0).collect::<Vec<_>>(), ["Favoritos", "Recentes", "Da sua empresa"]);
        assert_eq!(s[0].1.iter().map(|r| r.email.as_str()).collect::<Vec<_>>(), ["bia@m.com"]);
        assert_eq!(s[1].1.iter().map(|r| r.email.as_str()).collect::<Vec<_>>(), ["bob@m.com", "ana@m.com"]);
        // typing filters into "Contatos"; a full unknown address offers an invite
        let s = c.sections("car", &[]);
        assert_eq!((s[0].0, s[0].1.len()), ("Contatos", 1));
        let s = c.sections("novo@m.com", &[]);
        assert_eq!(s.last().map(|x| (x.0, x.1[0].invite)), Some(("Novo contato", true)));
        assert!(c.sections("ninguem", &[]).iter().all(|x| x.1.is_empty()));
    }

    #[test]
    fn a_row_has_a_name_and_a_steady_colour() {
        assert_eq!(display_name("bob.henrique@m.com"), "bob.henrique");
        assert_eq!(hue_of("ana@m.com"), hue_of("ana@m.com"));
        assert!((0.0..360.0).contains(&hue_of("ana@m.com")));
    }
}
