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
    // under WSL the Windows chats are reached through the Windows claude.exe too
    let mut bins: Vec<std::path::PathBuf> = vec![bin.clone().into()];
    if std::env::var_os("WSL_DISTRO_NAME").is_some() { bins.extend(daemon::courier::windows_profile().and_then(|p| daemon::courier::windows_claude(&p))) }
    daemon::runtime::log_delivery(&store, "-", &format!("chats vistos por: {bins:?}"));
    let ports = Ports { agents: Arc::new(ClaudeAgents { bins: bins.clone() }), courier: Arc::new(ClaudeCourier { bins }) };
    run(store, ports, listener).await
}
