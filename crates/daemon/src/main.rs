//! handoffd. HANDOFF_LOCAL_BIND (127.0.0.1:8788), HANDOFF_RELAY (overrides config), HANDOFF_CLAUDE (claude).
use std::sync::Arc;

use daemon::courier::{ClaudeAgents, ClaudeCourier};
use daemon::paths::Paths;
use daemon::runtime::{Ports, run};
use daemon::store::DaemonStore;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let store = DaemonStore::new(Paths::home())?;
    if let Ok(relay) = std::env::var("HANDOFF_RELAY") { let mut c = store.config(); c.relay = relay; store.set_config(&c); }
    let bin = std::env::var("HANDOFF_CLAUDE").unwrap_or_else(|_| "claude".into());
    let bind = std::env::var("HANDOFF_LOCAL_BIND").unwrap_or_else(|_| "127.0.0.1:8788".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    eprintln!("handoffd: local api on {bind}, relay {}", store.config().relay);
    daemon::runtime::log_delivery(&store, "-", &format!("handoffd iniciou: claude = {bin}, relay = {}", store.config().relay));
    let ports = Ports { agents: Arc::new(ClaudeAgents { bin: bin.clone().into() }), courier: Arc::new(ClaudeCourier { bin: bin.into() }) };
    run(store, ports, listener).await
}
