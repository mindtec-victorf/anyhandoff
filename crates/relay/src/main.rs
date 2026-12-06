//! `relay`: HANDOFF_BIND (127.0.0.1:8787), HANDOFF_DB (./relay.redb), HANDOFF_SMTP_URL (unset = codes printed to stderr),
//! HANDOFF_CODES_FILE (codes also appended there), HANDOFF_DIST (folder `/download/` serves the programs from),
//! HANDOFF_ADMINS (e-mails, comma-separated, that sign in to `/admin` to change who may log in),
//! HANDOFF_CLOUD_EVENTS (Cloud address the usage events go to; unset = none sent), HANDOFF_CLOUD_TOKEN (its Bearer).
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use proto::timing::Timings;
use relay::auth::{Auth, CodesFile, DevMailer, Mailer, SmtpMailer};
use relay::hub::Hub;
use relay::net::{AppState, serve};
use relay::store::{RedbStore, Store};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let bind = std::env::var("HANDOFF_BIND").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let db = std::env::var("HANDOFF_DB").unwrap_or_else(|_| "./relay.redb".into());
    let store: Arc<dyn Store> = Arc::new(RedbStore::open_waiting(db.as_ref(), std::time::Duration::from_secs(120))?);
    let clock: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0));
    let mailer: Arc<dyn Mailer> = match (std::env::var("HANDOFF_SMTP_URL"), std::env::var_os("HANDOFF_CODES_FILE")) {
        (Ok(url), _) => Arc::new(SmtpMailer::from_url(&url)?),
        (Err(_), Some(file)) => Arc::new(CodesFile::new(file.into(), clock.clone())),
        _ => Arc::new(DevMailer),
    };
    let public = std::env::var("HANDOFF_PUBLIC_URL").ok();
    let cap = std::env::var("HANDOFF_MAX_CODES_DAY").ok().and_then(|v| v.parse().ok()).unwrap_or(relay::auth::DEFAULT_MAX_CODES_PER_DAY);
    let mut auth = Auth::new(store.clone(), mailer).with_daily_cap(cap);
    let allow = relay::auth::allow_list(std::env::var("HANDOFF_ALLOW").ok().as_deref(), public.is_some())?;
    if let Some(list) = &allow { auth = auth.with_allow(list) }
    let admins: Vec<String> = std::env::var("HANDOFF_ADMINS").unwrap_or_default().split([',', ' ']).filter(|e| !e.is_empty()).map(str::to_string).collect();
    auth = auth.with_admins(&admins);
    let login = if std::env::var("HANDOFF_SMTP_URL").is_ok() { proto::msg::LoginBy::Email } else { proto::msg::LoginBy::Host };
    let mut state = AppState::new(Hub::new(Timings::default(), store), auth, clock).with_login(login, allow.is_some());
    let dist = std::env::var_os("HANDOFF_DIST").map(std::path::PathBuf::from);
    if let Some(dir) = dist.clone() { state = state.with_dist(dir) }
    if let Ok(url) = std::env::var("HANDOFF_RELEASES") { state = state.with_releases(url) }
    if let Some(url) = public.clone() { state = state.with_public(url) }
    if let Ok(url) = std::env::var("HANDOFF_CLOUD_EVENTS") { state = state.with_events(url, std::env::var("HANDOFF_CLOUD_TOKEN").ok()) }
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    // the same address on UDP answers trays looking for a relay on the network
    if public.is_none() {
        match tokio::net::UdpSocket::bind(&bind).await {
            Ok(sock) => { tokio::spawn(relay::net::answer_discovery(sock)); }
            Err(e) => eprintln!("relay: sem descoberta na rede ({e})"),
        }
    }
    let address = public.clone().unwrap_or_else(|| local_address(&bind));
    let local_only = public.is_none() && (bind.starts_with("127.") || bind.starts_with("localhost") || bind.starts_with("[::1]"));
    let facts = relay::screen::Facts { address, allow: allow.as_deref(), by_email: login == proto::msg::LoginBy::Email, dist: dist.as_deref(), local_only };
    let header = relay::screen::header(&facts, relay::screen::color());
    if !relay::screen::animated() { eprint!("{header}"); return serve(listener, state).await }
    relay::screen::live(&header);
    let r = tokio::select! { r = serve(listener, state) => r, _ = tokio::signal::ctrl_c() => Ok(()) };
    relay::screen::restore();
    r
}

/// The address friends reach this relay at: for a relay listening on every interface, this PC's network address
/// (the one its default route leaves from) with the port; otherwise `bind` itself.
fn local_address(bind: &str) -> String {
    let port = bind.rsplit(':').next().unwrap_or("8787");
    let open_to_all = bind.starts_with("0.0.0.0") || bind.starts_with("[::]");
    let lan = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| { s.connect("8.8.8.8:53")?; s.local_addr() }).ok().map(|a| a.ip());
    match (open_to_all, lan) {
        (true, Some(ip)) => format!("http://{ip}:{port}"),
        _ => format!("http://{bind}"),
    }
}
