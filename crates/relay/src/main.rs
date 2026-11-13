//! `relay`: HANDOFF_BIND (127.0.0.1:8787), HANDOFF_DB (./relay.redb), HANDOFF_SMTP_URL (unset = codes printed to stderr).
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use proto::timing::Timings;
use relay::auth::{Auth, DevMailer, Mailer, SmtpMailer};
use relay::hub::Hub;
use relay::net::{AppState, serve};
use relay::store::{RedbStore, Store};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let bind = std::env::var("HANDOFF_BIND").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let db = std::env::var("HANDOFF_DB").unwrap_or_else(|_| "./relay.redb".into());
    let store: Arc<dyn Store> = Arc::new(RedbStore::open(db.as_ref())?);
    let mailer: Arc<dyn Mailer> = match std::env::var("HANDOFF_SMTP_URL") {
        Ok(url) => Arc::new(SmtpMailer::from_url(&url)?),
        Err(_) => { eprintln!("relay: HANDOFF_SMTP_URL unset, login codes go to stderr"); Arc::new(DevMailer) }
    };
    let clock = Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0));
    let state = AppState::new(Hub::new(Timings::default(), store.clone()), Auth::new(store, mailer), clock);
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    eprintln!("relay: listening on {bind}");
    serve(listener, state).await
}
