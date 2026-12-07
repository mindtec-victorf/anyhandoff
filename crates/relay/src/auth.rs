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
const MAX_CODES_PER_DAY: usize = 10;
const DAY_MS: u64 = 86_400_000;
pub const DEFAULT_MAX_CODES_PER_DAY: usize = 300;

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
    /// Sends `code` to `email` as `code_email` writes it: the subject, a plain-text body, and as its alternative the
    /// HTML body with the turning Handoff orb (`ORB_GIF`) attached inline as `cid:orb`.
    fn send_code(&self, email: &str, code: &str) -> anyhow::Result<()> {
        use lettre::Transport;
        use lettre::message::{Attachment, MultiPart, SinglePart};
        let (subject, text, html) = code_email(code);
        let orb = Attachment::new_inline("orb".into()).body(ORB_GIF.to_vec(), "image/gif".parse()?);
        let body = MultiPart::alternative().singlepart(SinglePart::plain(text))
            .multipart(MultiPart::related().singlepart(SinglePart::html(html)).singlepart(orb));
        let msg = lettre::Message::builder().from(self.from.clone()).to(email.parse()?).subject(subject).multipart(body)?;
        self.transport.send(&msg)?;
        Ok(())
    }
}

pub const ORB_PNG: &[u8] = include_bytes!("../assets/orb-email.png");
pub const ORB_GIF: &[u8] = include_bytes!("../assets/orb-email.gif");

/// The login e-mail for `code`, in Portuguese: the subject (with the code, so it shows in the inbox list), a
/// plain-text body, and a dark HTML body with the Handoff mark (the turning particle orb, `cid:orb`), the six digits large and spaced, how long they last,
/// where to type them, and that nobody gets in without them.
pub fn code_email(code: &str) -> (String, String, String) {
    let subject = format!("{code} é o seu código do Handoff");
    let text = format!("Seu código para entrar no Handoff: {code}\n\nVale por 10 minutos. Digite na bandeja do Handoff, onde você pediu o código.\n\nNão foi você? Pode ignorar este e-mail: ninguém entra sem este código.");
    let digits: String = code.chars().map(|c| format!("<td style=\"width:44px;height:56px;text-align:center;font:600 28px/56px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;color:#f5f6f8;background:#16181f;border:1px solid #2a2d36;border-radius:12px\">{c}</td><td style=\"width:8px\"></td>")).collect();
    let html = format!(r#"<!doctype html><html lang="pt-BR"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta name="color-scheme" content="dark"><meta name="supported-color-schemes" content="dark"><title>{subject}</title></head>
<body style="margin:0;padding:0;background:#000000">
<div style="display:none;max-height:0;overflow:hidden">Vale por 10 minutos. Digite na bandeja do Handoff.</div>
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:#000000;padding:40px 12px"><tr><td align="center">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="max-width:460px;font-family:-apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#f5f6f8">
<tr><td style="padding:0 4px 28px">
<table role="presentation" cellpadding="0" cellspacing="0"><tr>
<td style="width:56px;height:56px"><img src="cid:orb" width="56" height="56" alt="" style="display:block;width:56px;height:56px;border:0"></td>
<td style="padding-left:12px;font-size:18px;font-weight:600;color:#f5f6f8;letter-spacing:-.01em">Handoff</td></tr></table>
</td></tr>
<tr><td style="background:#0d0e12;border:1px solid #1d1f26;border-radius:20px;padding:32px">
<p style="margin:0 0 8px;font-size:22px;font-weight:600;letter-spacing:-.01em;color:#f5f6f8">Seu código para entrar</p>
<p style="margin:0 0 24px;font-size:15px;line-height:1.5;color:#8b8f99">Digite na bandeja do Handoff, onde você pediu o código.</p>
<table role="presentation" cellpadding="0" cellspacing="0"><tr>{digits}</tr></table>
<p style="margin:20px 0 0;font-size:14px;color:#8b8f99">Vale por <b style="color:#f5f6f8;font-weight:600">10 minutos</b>.</p>
<p style="margin:24px 0 0;padding-top:20px;border-top:1px solid #1d1f26;font-size:13px;line-height:1.5;color:#6b6f79">Não foi você? Pode ignorar este e-mail: ninguém entra sem este código.</p>
</td></tr>
<tr><td style="padding:20px 4px 0;font-size:12px;line-height:1.5;color:#5b5f69">Handoff · os seus chats do Claude conversando com os dos seus colegas</td></tr>
</table>
</td></tr></table></body></html>"#);
    (subject, text, html)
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
pub enum AuthError { BadEmail, NotAllowed, TooSoon, DailyLimit, NoCode, Expired, WrongCode, TooManyAttempts }

struct Pending { code: String, sent_at: u64, attempts: u8 }

pub struct Auth { store: Arc<dyn Store>, mailer: Arc<dyn Mailer>, codes: Mutex<HashMap<String, Pending>>, issued: Mutex<HashMap<String, Vec<u64>>>, sent: Mutex<Vec<u64>>, daily_cap: usize, allow: Option<Vec<String>>, admins: Vec<String> }

fn hash(token: &str) -> String { B64URL.encode(Sha256::digest(token.as_bytes())) }

impl Auth {
    pub fn new(store: Arc<dyn Store>, mailer: Arc<dyn Mailer>) -> Auth { Auth { store, mailer, codes: Mutex::default(), issued: Mutex::default(), sent: Mutex::default(), daily_cap: DEFAULT_MAX_CODES_PER_DAY, allow: None, admins: Vec::new() } }

    /// Sends at most `cap` codes in any 24 hours across every address; past it `request_code` answers `DailyLimit`.
    pub fn with_daily_cap(mut self, cap: usize) -> Auth { self.daily_cap = cap; self }

    /// Lets only these in: an entry `@domain` admits every address of exactly that domain, any other entry that
    /// one address; case and surrounding spaces are ignored. Without a list every address is admitted.
    pub fn with_allow(mut self, entries: &[String]) -> Auth {
        self.allow = Some(entries.iter().map(|e| e.trim().to_lowercase()).filter(|e| !e.is_empty()).collect());
        self
    }

    /// The addresses that may open the admin page (`HANDOFF_ADMINS`); they are always admitted to log in too.
    pub fn with_admins(mut self, emails: &[String]) -> Auth {
        self.admins = emails.iter().filter_map(|e| normalize_email(e)).collect();
        self
    }

    /// Whether the normalized `email` is admitted: always when it is an admin; otherwise every address when there is
    /// no `with_allow` list, else the addresses matching an entry of that list or of the store's `extra_allow`.
    pub fn allowed(&self, email: &str) -> bool {
        let domain = email.rsplit_once('@').map(|(_, d)| d).unwrap_or_default();
        let admits = |e: &String| e.strip_prefix('@').map_or(e == email, |d| d == domain);
        self.is_admin(email) || self.allow.as_ref().is_none_or(|l| l.iter().any(admits) || self.store.extra_allow().iter().any(admits))
    }

    /// The `with_admins` addresses, normalized.
    pub fn admins(&self) -> Vec<String> { self.admins.clone() }

    /// Whether `email` (normalized or not) is one of the `with_admins` addresses.
    pub fn is_admin(&self, email: &str) -> bool { normalize_email(email).is_some_and(|e| self.admins.contains(&e)) }

    /// The `with_allow` entries, which only the relay's configuration changes; empty when every address is admitted.
    pub fn fixed_allow(&self) -> Vec<String> { self.allow.clone().unwrap_or_default() }

    /// The entries the admin page added, in the order they were added.
    pub fn extra_allow(&self) -> Vec<String> { self.store.extra_allow() }

    /// Adds `raw` to the admin page's entries: an address (normalized) or `@domain` (lower-cased, with a dot and only
    /// letters, digits, `-` and `.`). An entry already there is left as it is. `BadEmail` for anything else.
    pub fn add_allow(&self, raw: &str) -> Result<String, AuthError> {
        let raw = raw.trim().to_lowercase();
        let entry = match raw.strip_prefix('@') {
            Some(d) if d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && d.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') => raw.clone(),
            Some(_) => return Err(AuthError::BadEmail),
            None => normalize_email(&raw).ok_or(AuthError::BadEmail)?,
        };
        let mut list = self.store.extra_allow();
        if !list.contains(&entry) { list.push(entry.clone()); self.store.set_extra_allow(&list) }
        Ok(entry)
    }

    /// Takes `entry` out of the admin page's entries; whether it was there.
    pub fn remove_allow(&self, entry: &str) -> bool {
        let entry = entry.trim().to_lowercase();
        let mut list = self.store.extra_allow();
        let before = list.len();
        list.retain(|e| *e != entry);
        if list.len() != before { self.store.set_extra_allow(&list) }
        list.len() != before
    }

    /// Sends a fresh code to an admitted `email`. Errors: `BadEmail`, `NotAllowed` (no email is sent), `TooSoon`
    /// (30 s between codes, 5 an hour, 10 in 24 hours for one address), `DailyLimit` (the relay's `with_daily_cap`
    /// reached in the last 24 hours), `NoCode` when the mailer fails. Only a code that was sent counts.
    pub fn request_code(&self, now_ms: u64, email: &str) -> Result<(), AuthError> {
        let email = normalize_email(email).ok_or(AuthError::BadEmail)?;
        if !self.allowed(&email) { return Err(AuthError::NotAllowed); }
        let mut codes = self.codes.lock().unwrap();
        if codes.get(&email).is_some_and(|p| now_ms < p.sent_at + RESEND_MS) { return Err(AuthError::TooSoon); }
        let mut issued = self.issued.lock().unwrap();
        let recent = issued.entry(email.clone()).or_default();
        recent.retain(|t| now_ms < t + DAY_MS);
        let last_hour = recent.iter().filter(|t| now_ms < *t + HOUR_MS).count();
        if last_hour >= MAX_CODES_PER_HOUR || recent.len() >= MAX_CODES_PER_DAY { return Err(AuthError::TooSoon); }
        let mut sent = self.sent.lock().unwrap();
        sent.retain(|t| now_ms < t + DAY_MS);
        if sent.len() >= self.daily_cap { return Err(AuthError::DailyLimit); }
        let code = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000));
        self.mailer.send_code(&email, &code).map_err(|_| AuthError::NoCode)?;
        recent.push(now_ms);
        sent.push(now_ms);
        codes.insert(email, Pending { code, sent_at: now_ms, attempts: 0 });
        Ok(())
    }

    /// Uses up the pending code of `email` when `code` matches it, returning the normalized address. Errors:
    /// `BadEmail`, `NoCode` (none pending), `Expired` (older than 10 minutes), `TooManyAttempts` (5 wrong tries
    /// already), `WrongCode` (counted as a try).
    pub fn check_code(&self, now_ms: u64, email: &str, code: &str) -> Result<String, AuthError> {
        let email = normalize_email(email).ok_or(AuthError::BadEmail)?;
        let mut codes = self.codes.lock().unwrap();
        let p = codes.get_mut(&email).ok_or(AuthError::NoCode)?;
        if now_ms > p.sent_at + CODE_TTL_MS { return Err(AuthError::Expired); }
        if p.attempts >= MAX_ATTEMPTS { return Err(AuthError::TooManyAttempts); }
        if !bool::from(p.code.as_bytes().ct_eq(code.trim().as_bytes())) { p.attempts += 1; return Err(AuthError::WrongCode); }
        codes.remove(&email);
        Ok(email)
    }

    /// `check_code`, then a new login token for the address, which replaces every older token of it.
    pub fn verify(&self, now_ms: u64, email: &str, code: &str) -> Result<String, AuthError> {
        let email = self.check_code(now_ms, email, code)?;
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
    fn the_admin_page_lets_more_in_and_admins_are_always_in() {
        let (auth, mail) = auth_with_capture();
        let auth = auth.with_allow(&["@ifsolucoes.com".into()]).with_admins(&["Chefe@Outro.com".into()]);
        assert!(auth.is_admin(" chefe@outro.com") && !auth.is_admin("a@ifsolucoes.com"));
        assert!(auth.request_code(0, "chefe@outro.com").is_ok(), "an admin off the list still gets a code");
        assert!(matches!(auth.request_code(0, "amigo@x.com"), Err(AuthError::NotAllowed)));
        assert_eq!(auth.add_allow(" Amigo@X.com ").unwrap(), "amigo@x.com");
        assert_eq!(auth.add_allow("amigo@x.com").unwrap(), "amigo@x.com");
        assert_eq!(auth.add_allow("@Turma.dev").unwrap(), "@turma.dev");
        for bad in ["@", "@x", "@.x.com", "@a b.com", "ninguem", ""] { assert!(auth.add_allow(bad).is_err(), "{bad}") }
        assert_eq!(auth.extra_allow(), vec!["amigo@x.com".to_string(), "@turma.dev".into()]);
        auth.request_code(0, "amigo@x.com").unwrap();
        let t = auth.verify(1, "amigo@x.com", &mail.last()).unwrap();
        assert!(auth.request_code(0, "b@turma.dev").is_ok());
        assert!(auth.remove_allow("AMIGO@x.com") && !auth.remove_allow("amigo@x.com"));
        assert_eq!(auth.email_for(&t), None, "out of the list, out of the relay");
        assert_eq!(auth.fixed_allow(), vec!["@ifsolucoes.com".to_string()]);
    }

    #[test]
    fn checking_a_code_uses_it_up_without_a_token() {
        let (auth, mail) = auth_with_capture();
        auth.request_code(0, "c@x.com").unwrap();
        let code = mail.last();
        assert_eq!(auth.check_code(1, " C@x.com", &code).unwrap(), "c@x.com");
        assert!(matches!(auth.verify(2, "c@x.com", &code), Err(AuthError::NoCode)));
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

    #[test]
    fn at_most_ten_codes_per_day_for_one_address() {
        let (auth, _) = auth_with_capture();
        let hour = 3_600_001;
        let mut t = 0;
        for i in 0..10 { assert!(auth.request_code(t, "c@x.com").is_ok(), "code {i}"); t += if i % 5 == 4 { hour } else { 30_000 } }
        assert!(matches!(auth.request_code(t + hour, "c@x.com"), Err(AuthError::TooSoon)), "the 11th in 24 h");
        assert!(auth.request_code(86_400_001 + 30_000, "c@x.com").is_ok(), "a day later");
    }

    #[test]
    fn the_relay_stops_at_its_daily_cap_for_everyone() {
        let mail = Arc::new(CaptureMailer::default());
        let auth = Auth::new(Arc::new(MemStore::default()), mail).with_daily_cap(3);
        for e in ["a@x.com", "b@x.com", "c@x.com"] { assert!(auth.request_code(0, e).is_ok()) }
        assert!(matches!(auth.request_code(0, "d@x.com"), Err(AuthError::DailyLimit)));
        assert!(auth.request_code(86_400_001, "d@x.com").is_ok());
    }

    #[test]
    fn a_code_the_mailer_failed_to_send_does_not_count() {
        struct Down;
        impl Mailer for Down { fn send_code(&self, _: &str, _: &str) -> anyhow::Result<()> { anyhow::bail!("smtp down") } }
        let auth = Auth::new(Arc::new(MemStore::default()), Arc::new(Down)).with_daily_cap(1);
        for t in 0..3 { assert!(matches!(auth.request_code(t * 30_000, "a@x.com"), Err(AuthError::NoCode))) }
        assert!(matches!(auth.request_code(0, "b@x.com"), Err(AuthError::NoCode)), "still under the cap");
    }

    #[test]
    fn the_email_carries_the_code_in_every_part() {
        let (subject, text, html) = code_email("482917");
        assert!(subject.starts_with("482917"));
        assert!(text.contains("482917") && text.contains("10 minutos"));
        assert!(html.contains(">4</td>") && html.contains(">7</td>") && html.contains("10 minutos") && html.contains("lang=\"pt-BR\""));
        assert!(html.contains("src=\"cid:orb\"") && ORB_PNG.starts_with(b"\x89PNG"));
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
