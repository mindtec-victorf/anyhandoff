//! Login by a 6-digit code sent to the email. One device per email: a new login drops the old token.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64URL};
use rand::{Rng, RngCore};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::store::Store;

const CODE_TTL_MS: u64 = 600_000;
const RESEND_MS: u64 = 30_000;
const MAX_ATTEMPTS: u8 = 5;
/// Codes per email per hour: with 5 attempts each, at most 25 guesses an hour against 10^6 codes.
const MAX_CODES_PER_HOUR: usize = 5;
const HOUR_MS: u64 = 3_600_000;

/// Trimmed, lower-cased email, or None when it can't be an address.
pub use proto::email::normalize_email;

pub trait Mailer: Send + Sync {
    fn send_code(&self, email: &str, code: &str) -> anyhow::Result<()>;
}

/// Prints the code to stderr: local development and the end-to-end tests.
pub struct DevMailer;
impl Mailer for DevMailer {
    fn send_code(&self, email: &str, code: &str) -> anyhow::Result<()> { crate::screen::log(crate::screen::Event::Code { email: email.into(), code: code.into() }); Ok(()) }
}

/// Codes go to stderr and to a file too, one "<unix_ms> <email> <code>" line each, so the tray of
/// whoever hosts the relay can show them (no mail server on a home network).
pub struct CodesFile { path: std::path::PathBuf, clock: Arc<dyn Fn() -> u64 + Send + Sync>, lock: Mutex<()> }
impl CodesFile {
    pub fn new(path: std::path::PathBuf, clock: Arc<dyn Fn() -> u64 + Send + Sync>) -> CodesFile { CodesFile { path, clock, lock: Mutex::new(()) } }
}
impl Mailer for CodesFile {
    fn send_code(&self, email: &str, code: &str) -> anyhow::Result<()> {
        use std::io::Write;
        crate::screen::log(crate::screen::Event::Code { email: email.into(), code: code.into() });
        let _one_at_a_time = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        // codes live 10 minutes: past 64 KB the old lines are only clutter, start over
        let full = std::fs::metadata(&self.path).is_ok_and(|m| m.len() > 64 * 1024);
        let mut open = std::fs::OpenOptions::new();
        open.create(true).append(!full).write(true).truncate(full);
        // owner-only on Unix; on Windows the file sits in the user's own %APPDATA%
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; open.mode(0o600); }
        let mut f = open.open(&self.path)?;
        writeln!(f, "{} {email} {code}", (self.clock)())?;
        Ok(())
    }
}

pub struct SmtpMailer { transport: lettre::SmtpTransport, from: lettre::message::Mailbox }
impl SmtpMailer {
    /// `smtps://user:pass@host:465?from=Handoff <no-reply@host>` (the `from` query is required).
    pub fn from_url(url: &str) -> anyhow::Result<SmtpMailer> {
        let (base, query) = url.split_once("?from=").ok_or_else(|| anyhow::anyhow!("HANDOFF_SMTP_URL needs ?from="))?;
        let from = query.replace("%20", " ").parse()?;
        Ok(SmtpMailer { transport: lettre::SmtpTransport::from_url(base)?.build(), from })
    }
}
impl Mailer for SmtpMailer {
    fn send_code(&self, email: &str, code: &str) -> anyhow::Result<()> {
        use lettre::Transport;
        let msg = lettre::Message::builder().from(self.from.clone()).to(email.parse()?)
            .subject(format!("Handoff code: {code}")).body(format!("Your Handoff code is {code}. It expires in 10 minutes."))?;
        self.transport.send(&msg)?;
        Ok(())
    }
}

/// The `with_allow` entries from `raw` (`HANDOFF_ALLOW`: separated by commas or spaces). `None` admits everyone,
/// which only a relay that is not `public` may do: a public relay without entries is an error.
pub fn allow_list(raw: Option<&str>, public: bool) -> anyhow::Result<Option<Vec<String>>> {
    let entries: Vec<String> = raw.unwrap_or_default().split([',', ' ']).filter(|e| !e.is_empty()).map(str::to_string).collect();
    match (entries.is_empty(), public) {
        (false, _) => Ok(Some(entries)),
        (true, false) => Ok(None),
        (true, true) => anyhow::bail!("relay público sem HANDOFF_ALLOW: liste quem pode entrar (e-mails ou @domínio, separados por vírgula)"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum AuthError { BadEmail, NotAllowed, TooSoon, NoCode, Expired, WrongCode, TooManyAttempts }

struct Pending { code: String, sent_at: u64, attempts: u8 }

pub struct Auth { store: Arc<dyn Store>, mailer: Arc<dyn Mailer>, codes: Mutex<HashMap<String, Pending>>, issued: Mutex<HashMap<String, Vec<u64>>>, allow: Option<Vec<String>> }

fn hash(token: &str) -> String { B64URL.encode(Sha256::digest(token.as_bytes())) }

impl Auth {
    pub fn new(store: Arc<dyn Store>, mailer: Arc<dyn Mailer>) -> Auth { Auth { store, mailer, codes: Mutex::default(), issued: Mutex::default(), allow: None } }

    /// Lets only these in: an entry `@domain` admits every address of exactly that domain, any other entry that
    /// one address; case and surrounding spaces are ignored. Without a list every address is admitted.
    pub fn with_allow(mut self, entries: &[String]) -> Auth {
        self.allow = Some(entries.iter().map(|e| e.trim().to_lowercase()).filter(|e| !e.is_empty()).collect());
        self
    }

    /// Whether the normalized `email` is admitted by the list given to `with_allow`.
    fn allowed(&self, email: &str) -> bool {
        let domain = email.rsplit_once('@').map(|(_, d)| d).unwrap_or_default();
        self.allow.as_ref().is_none_or(|l| l.iter().any(|e| e.strip_prefix('@').map_or(e == email, |d| d == domain)))
    }

    /// Sends a fresh code to an admitted `email`. Errors: `BadEmail`, `NotAllowed` (no email is sent), `TooSoon`
    /// (30 s between codes, 5 an hour), `NoCode` when the mailer fails.
    pub fn request_code(&self, now_ms: u64, email: &str) -> Result<(), AuthError> {
        let email = normalize_email(email).ok_or(AuthError::BadEmail)?;
        if !self.allowed(&email) { return Err(AuthError::NotAllowed); }
        let mut codes = self.codes.lock().unwrap();
        if codes.get(&email).is_some_and(|p| now_ms < p.sent_at + RESEND_MS) { return Err(AuthError::TooSoon); }
        let mut issued = self.issued.lock().unwrap();
        let recent = issued.entry(email.clone()).or_default();
        recent.retain(|t| now_ms < t + HOUR_MS);
        if recent.len() >= MAX_CODES_PER_HOUR { return Err(AuthError::TooSoon); }
        recent.push(now_ms);
        let code = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000));
        self.mailer.send_code(&email, &code).map_err(|_| AuthError::NoCode)?;
        codes.insert(email, Pending { code, sent_at: now_ms, attempts: 0 });
        Ok(())
    }

    pub fn verify(&self, now_ms: u64, email: &str, code: &str) -> Result<String, AuthError> {
        let email = normalize_email(email).ok_or(AuthError::BadEmail)?;
        let mut codes = self.codes.lock().unwrap();
        let p = codes.get_mut(&email).ok_or(AuthError::NoCode)?;
        if now_ms > p.sent_at + CODE_TTL_MS { return Err(AuthError::Expired); }
        if p.attempts >= MAX_ATTEMPTS { return Err(AuthError::TooManyAttempts); }
        if !bool::from(p.code.as_bytes().ct_eq(code.trim().as_bytes())) { p.attempts += 1; return Err(AuthError::WrongCode); }
        codes.remove(&email);
        let mut raw = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw);
        let token = B64URL.encode(raw);
        self.store.drop_tokens_of(&email);
        self.store.put_token(&hash(&token), &email);
        Ok(token)
    }

    /// The email a token belongs to, while that email is still admitted.
    pub fn email_for(&self, token: &str) -> Option<String> { self.store.email_for_token(&hash(token)).filter(|e| self.allowed(e)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemStore;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct CaptureMailer(Mutex<String>);
    impl Mailer for CaptureMailer {
        fn send_code(&self, _email: &str, code: &str) -> anyhow::Result<()> { *self.0.lock().unwrap() = code.into(); Ok(()) }
    }
    impl CaptureMailer { fn last(&self) -> String { self.0.lock().unwrap().clone() } }

    fn auth_with_capture() -> (Auth, Arc<CaptureMailer>) {
        let mail = Arc::new(CaptureMailer::default());
        (Auth::new(Arc::new(MemStore::default()), mail.clone()), mail)
    }

    #[test]
    fn normalizes_and_rejects_emails() {
        assert_eq!(normalize_email("  Alice@Example.com ").as_deref(), Some("alice@example.com"));
        for bad in ["", "a", "a@b", "@x.com", "a@@x.com", "a b@x.com"] { assert_eq!(normalize_email(bad), None, "{bad}"); }
    }

    #[test]
    fn right_code_gives_a_token_that_maps_back_to_the_email() {
        let (auth, mail) = auth_with_capture();
        auth.request_code(0, "bob@example.com").unwrap();
        let token = auth.verify(1_000, "bob@example.com", &mail.last()).unwrap();
        assert_eq!(auth.email_for(&token).as_deref(), Some("bob@example.com"));
    }

    #[test]
    fn code_expires_after_ten_minutes() {
        let (auth, mail) = auth_with_capture();
        auth.request_code(0, "c@x.com").unwrap();
        assert!(matches!(auth.verify(600_001, "c@x.com", &mail.last()), Err(AuthError::Expired)));
    }

    #[test]
    fn five_wrong_codes_lock_the_code() {
        let (auth, mail) = auth_with_capture();
        auth.request_code(0, "c@x.com").unwrap();
        for _ in 0..5 { assert!(matches!(auth.verify(1, "c@x.com", "000000x"), Err(AuthError::WrongCode))); }
        assert!(matches!(auth.verify(1, "c@x.com", &mail.last()), Err(AuthError::TooManyAttempts)));
    }

    #[test]
    fn second_request_within_30s_is_too_soon() {
        let (auth, _) = auth_with_capture();
        auth.request_code(0, "c@x.com").unwrap();
        assert!(matches!(auth.request_code(29_999, "c@x.com"), Err(AuthError::TooSoon)));
        assert!(auth.request_code(30_000, "c@x.com").is_ok());
    }

    #[test]
    fn new_login_invalidates_the_previous_token() {
        let (auth, mail) = auth_with_capture();
        auth.request_code(0, "c@x.com").unwrap();
        let t1 = auth.verify(1, "c@x.com", &mail.last()).unwrap();
        auth.request_code(40_000, "c@x.com").unwrap();
        let t2 = auth.verify(40_001, "c@x.com", &mail.last()).unwrap();
        assert_eq!(auth.email_for(&t1), None);
        assert!(auth.email_for(&t2).is_some());
    }
    #[test]
    fn only_listed_emails_and_domains_get_a_code() {
        let mail = Arc::new(CaptureMailer::default());
        let auth = Auth::new(Arc::new(MemStore::default()), mail.clone()).with_allow(&["Bob@Example.com".into(), "@amigos.dev".into()]);
        assert!(matches!(auth.request_code(0, "estranho@example.com"), Err(AuthError::NotAllowed)));
        assert_eq!(mail.last(), "", "no email goes to an address off the list");
        assert!(matches!(auth.request_code(0, "x@sub.amigos.dev"), Err(AuthError::NotAllowed)), "a domain entry is that domain only");
        assert!(auth.request_code(0, "bob@example.com").is_ok());
        assert!(auth.request_code(0, " Ana@Amigos.dev ").is_ok());
    }

    #[test]
    fn a_token_stops_working_when_its_email_leaves_the_list() {
        let store: Arc<dyn Store> = Arc::new(MemStore::default());
        let mail = Arc::new(CaptureMailer::default());
        let open = Auth::new(store.clone(), mail.clone());
        open.request_code(0, "c@x.com").unwrap();
        let t = open.verify(1, "c@x.com", &mail.last()).unwrap();
        assert!(open.email_for(&t).is_some(), "no list: everyone");
        assert_eq!(Auth::new(store, mail).with_allow(&["@y.com".into()]).email_for(&t), None);
    }

    #[test]
    fn a_public_relay_needs_a_list() {
        assert!(allow_list(None, true).is_err() && allow_list(Some(" , "), true).is_err());
        assert_eq!(allow_list(Some("a@x.com, @amigos.dev  b@y.com"), true).unwrap(), Some(vec!["a@x.com".into(), "@amigos.dev".into(), "b@y.com".into()]));
        assert_eq!(allow_list(None, false).unwrap(), None);
    }

    #[test]
    fn at_most_five_codes_per_hour() {
        let (auth, _) = auth_with_capture();
        for i in 0..5 { assert!(auth.request_code(i * 30_000, "c@x.com").is_ok(), "code {i}"); }
        assert!(matches!(auth.request_code(150_000, "c@x.com"), Err(AuthError::TooSoon)));
        assert!(auth.request_code(3_600_001, "c@x.com").is_ok());
    }
}

#[cfg(test)]
mod codes_file_tests {
    use super::*;

    #[test]
    fn codes_file_appends_a_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("codes.log");
        let m = CodesFile::new(path.clone(), Arc::new(|| 1234));
        m.send_code("a@m.com", "111111").unwrap();
        m.send_code("b@m.com", "222222").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "1234 a@m.com 111111\n1234 b@m.com 222222\n");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_reads_the_codes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("codes.log");
        CodesFile::new(path.clone(), Arc::new(|| 1)).send_code("a@m.com", "111111").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn an_old_codes_file_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("codes.log");
        std::fs::write(&path, "x".repeat(70 * 1024)).unwrap();
        CodesFile::new(path.clone(), Arc::new(|| 5)).send_code("a@m.com", "111111").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "5 a@m.com 111111\n");
    }
}
