//! `relay`: HANDOFF_BIND (127.0.0.1:8787), HANDOFF_DB (./relay.redb), HANDOFF_SMTP_URL (unset = codes printed to stderr),
//! HANDOFF_CODES_FILE (codes also appended there), HANDOFF_DIST (folder `/download/` serves the programs from).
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
        _ => { eprintln!("relay: HANDOFF_SMTP_URL unset, login codes go to stderr"); Arc::new(DevMailer) }
    };
    let public = std::env::var("HANDOFF_PUBLIC_URL").ok();
    let mut auth = Auth::new(store.clone(), mailer);
    if let Some(list) = relay::auth::allow_list(std::env::var("HANDOFF_ALLOW").ok().as_deref(), public.is_some())? {
        eprintln!("relay: só entram {}", list.join(", "));
        auth = auth.with_allow(&list);
    }
    let mut state = AppState::new(Hub::new(Timings::default(), store), auth, clock);
    if let Some(dist) = std::env::var_os("HANDOFF_DIST") { state = state.with_dist(dist.into()) }
    if let Some(url) = public.clone() { state = state.with_public(url) }
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    // the same address on UDP answers trays looking for a relay on the network
    if public.is_none() {
        match tokio::net::UdpSocket::bind(&bind).await {
            Ok(sock) => { tokio::spawn(relay::net::answer_discovery(sock)); }
            Err(e) => eprintln!("relay: no network discovery ({e})"),
        }
    }
    eprintln!("relay: listening on {bind}");
    serve(listener, state).await
}
