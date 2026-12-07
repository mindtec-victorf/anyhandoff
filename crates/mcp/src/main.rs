//! handoff-mcp: MCP server (stdio, newline-delimited JSON-RPC) exposing Handoff to a Claude Code chat.
//! Register once: `claude mcp add --scope user handoff -- ~/.cargo/bin/handoff-mcp`.
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use local::{LocalEvent, LocalReq};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const MY_CHAT: &str = "Your own session name, exactly as ListAgents shows it in 'This session is …'.";

fn tools() -> Value {
    let s = |d: &str| json!({"type": "string", "description": d});
    json!([
        {"name": "handoff_pair", "description": "Ask a colleague's Claude chat to pair with this chat (they accept on their PC within 2 min; otherwise it waits in their mailbox). Returns at once; the outcome arrives later in this chat as a message from Handoff.",
         "inputSchema": {"type": "object", "required": ["to_email", "summary", "message", "my_chat"], "properties": {
            "to_email": s("The colleague's email."), "summary": s("One short line saying what this is about; shown on their screen."),
            "message": s("The handoff itself."), "my_chat": s(MY_CHAT),
            "files": {"type": "array", "items": {"type": "string"}, "description": "Absolute paths of files to send along (20 MiB in total)."},
            "new": {"type": "boolean", "description": "Open another connection even if this chat already talks to that person (otherwise the open one is used)."}}}},
        {"name": "handoff_say", "description": "Send text to the paired chat on the other side of a connection. Text only, never files.",
         "inputSchema": {"type": "object", "required": ["conn", "text"], "properties": {"conn": s("Connection id (from handoff_conns or the pairing message)."), "text": s("What to say.")}}},
        {"name": "handoff_conns", "description": "List this PC's active connections.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "handoff_take", "description": "Take the most recent package received and not yet delivered to a chat (\"pega o pacote\").",
         "inputSchema": {"type": "object", "required": ["my_chat"], "properties": {"from_email": s("Only from this sender (optional)."), "my_chat": s(MY_CHAT)}}},
        {"name": "handoff_end", "description": "End a connection.", "inputSchema": {"type": "object", "required": ["conn"], "properties": {"conn": s("Connection id.")}}},
        {"name": "handoff_ping", "description": "Whether the other side of a connection is online right now (its PC on and connected to the relay) and whether its chat is open to receive.", "inputSchema": {"type": "object", "required": ["conn"], "properties": {"conn": s("Connection id.")}}},
        {"name": "handoff_mailbox", "description": "List this PC's mailbox: packages and texts that could not reach a chat when they arrived.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "handoff_mail_to", "description": "Deliver a mailbox item into an open chat of this PC (taking it off the mailbox). Waits for the delivery.",
         "inputSchema": {"type": "object", "required": ["pkg", "chat"], "properties": {"pkg": s("Mailbox item id (from handoff_mailbox)."), "chat": s("The chat's name or session id; usually your own.")}}},
        {"name": "handoff_mail_read", "description": "Read a mailbox item in full here (text and saved files), taking it off the mailbox; needs no open chat.", "inputSchema": {"type": "object", "required": ["pkg"], "properties": {"pkg": s("Mailbox item id (from handoff_mailbox).")}}},
        {"name": "handoff_mail_discard", "description": "Delete a mailbox item.", "inputSchema": {"type": "object", "required": ["pkg"], "properties": {"pkg": s("Mailbox item id.")}}},
        {"name": "handoff_rechat", "description": "Move this side of a connection to another open chat (e.g. after a restart or rename); texts parked for it are then delivered there.",
         "inputSchema": {"type": "object", "required": ["conn", "chat"], "properties": {"conn": s("Connection id."), "chat": s("The chat's name or session id.")}}}
    ])
}

fn arg(a: &Value, k: &str) -> Result<String, String> { a.get(k).and_then(|v| v.as_str()).map(String::from).ok_or(format!("missing argument: {k}")) }

pub fn to_req(tool: &str, a: Value) -> Result<LocalReq, String> {
    Ok(match tool {
        "handoff_pair" => LocalReq::Pair {
            to: arg(&a, "to_email")?, summary: arg(&a, "summary")?, message: arg(&a, "message")?, my_chat: arg(&a, "my_chat")?,
            files: a.get("files").and_then(|f| f.as_array()).map(|f| f.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
            new: a.get("new").and_then(|v| v.as_bool()).unwrap_or(false),
        },
        "handoff_say" => LocalReq::Say { conn: arg(&a, "conn")?, text: arg(&a, "text")? },
        "handoff_conns" => LocalReq::Conns,
        "handoff_take" => LocalReq::Take { from: arg(&a, "from_email").ok(), my_chat: arg(&a, "my_chat")? },
        "handoff_end" => LocalReq::End { conn: arg(&a, "conn")? },
        "handoff_ping" => LocalReq::Ping { conn: arg(&a, "conn")? },
        "handoff_mailbox" => LocalReq::FetchMailbox,
        "handoff_mail_to" => LocalReq::MailTo { pkg: arg(&a, "pkg")?, chat: arg(&a, "chat")? },
        "handoff_mail_read" => LocalReq::ReadMail { pkg: arg(&a, "pkg")? },
        "handoff_mail_discard" => LocalReq::DiscardMail { pkg: arg(&a, "pkg")? },
        "handoff_rechat" => LocalReq::Rechat { conn: arg(&a, "conn")?, chat: arg(&a, "chat")? },
        other => return Err(format!("unknown tool: {other}")),
    })
}


pub fn render(tool: &str, ev: &LocalEvent) -> String {
    match ev {
        LocalEvent::Ok if tool == "handoff_pair" => "Request sent. The outcome will arrive in this chat as a message from Handoff.".into(),
        LocalEvent::Ok if tool == "handoff_end" => "Ended.".into(),
        LocalEvent::Ok if tool == "handoff_mail_discard" => "Discarded.".into(),
        LocalEvent::PeerChat { conn, open: true } => format!("The other side of connection {conn} is online and its chat is open: messages arrive."),
        LocalEvent::PeerChat { conn, open: false } => format!("Error: the other side of connection {conn} is online, but its chat is closed or paused: messages wait in its mailbox until the chat is back."),
        LocalEvent::Mailbox { items } if items.is_empty() => "The mailbox is empty.".into(),
        LocalEvent::Mailbox { items } => items.iter().map(|m| format!("{} · from {} ({}) · {}", m.pkg, m.from, m.from_chat, m.summary)).collect::<Vec<_>>().join("
"),
        LocalEvent::Delivered { chat, .. } => format!("Delivered into {chat}."),
        LocalEvent::DeliveryFailed { reason, .. } => format!("Error: the delivery failed: {reason}"),
        LocalEvent::Reused { conn } => format!("You already talk to that person: the message went through connection {conn}. Pass new=true for another one."),
        LocalEvent::Ok => "Sent.".into(),
        LocalEvent::PeerState { conn, online: true } if tool == "handoff_ping" => format!("The other side of connection {conn} is online."),
        LocalEvent::PeerState { conn, online: false } if tool == "handoff_ping" => format!("The other side of connection {conn} is offline (PC off or no network)."),
        LocalEvent::PeerState { online: true, .. } => "Sent.".into(),
        LocalEvent::PeerState { conn, online: false } => format!("Error: not delivered, the other side of connection {conn} is offline. Try again later; handoff_ping tells when it is back."),
        LocalEvent::Error { code } if code == "offline" => "Error: nothing was sent, the relay is down or this PC has no network.".into(),
        LocalEvent::Error { code } => format!("Error: {code}"),
        LocalEvent::State { conns, .. } if conns.is_empty() => "No active connections.".into(),
        LocalEvent::State { conns, .. } => conns.iter().map(|c| format!("{} · {} · {} · my chat: {}{}", c.id, c.peer, c.peer_chat, c.my_chat, if c.code.is_empty() { String::new() } else { format!(" · code {}", c.code) })).collect::<Vec<_>>().join("\n"),
        LocalEvent::Taken { from, summary, message, paths, .. } => {
            let mut t = format!("Package from {from}: {summary}\n\n{message}");
            if !paths.is_empty() { t.push_str("\n\nFiles:\n"); t.push_str(&paths.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")); }
            t
        }
        other => format!("{other:?}"),
    }
}

async fn ask_daemon(req: LocalReq) -> anyhow::Result<LocalEvent> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(std::path::PathBuf::from).unwrap_or_default();
    let secret = std::fs::read_to_string(std::env::var_os("HANDOFF_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".handoff")).join("local.secret"))
        .map_err(|_| anyhow::anyhow!("Handoff is not set up on this PC (no ~/.handoff/local.secret): start handoffd once"))?;
    let url = std::env::var("HANDOFF_LOCAL").unwrap_or_else(|_| "ws://127.0.0.1:8788/local".into());
    let mut r = url.into_client_request()?;
    r.headers_mut().insert("authorization", format!("Bearer {}", secret.trim()).parse()?);
    let (mut ws, _) = tokio_tungstenite::connect_async(r).await?;
    ws.send(Message::Text(serde_json::to_string(&req)?.into())).await?;
    let secs = if matches!(req, LocalReq::MailTo { .. } | LocalReq::ReadMail { .. }) { 90 } else { 10 };
    let answer = tokio::time::timeout(Duration::from_secs(secs), async {
        while let Some(Ok(Message::Text(t))) = ws.next().await {
            if let Ok(ev) = serde_json::from_str::<LocalEvent>(&t) && local::answers(&req, &ev) { return Some(ev); }
        }
        None
    }).await;
    if let (LocalReq::Ping { conn }, Ok(Some(LocalEvent::PeerState { online: true, .. }))) = (&req, &answer) {
        let chat = tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                if let Ok(ev @ LocalEvent::PeerChat { .. }) = serde_json::from_str::<LocalEvent>(&t) { return Some(ev); }
            }
            None
        }).await;
        let _ = ws.close(None).await;
        return Ok(chat.ok().flatten().unwrap_or(LocalEvent::Error { code: format!("the other side of connection {conn} is online, but did not confirm its chat within 15 s (older Handoff there, or a slow delivery)") }));
    }
    let _ = ws.close(None).await;
    match answer { Ok(Some(ev)) => Ok(ev), _ => anyhow::bail!("Handoff did not answer (is handoffd running?)") }
}

/// Requests that need no daemon. `None` for tools/call, which goes to the daemon.
fn rpc_local(m: &Value) -> Option<Value> {
    let id = m.get("id").cloned().unwrap_or(Value::Null);
    match m.get("method")?.as_str()? {
        "initialize" => Some(json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": m["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}}, "serverInfo": {"name": "handoff", "version": env!("CARGO_PKG_VERSION")}}})),
        "tools/list" => Some(json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools()}})),
        "ping" => Some(json!({"jsonrpc": "2.0", "id": id, "result": {}})),
        "tools/call" => None,
        _ if m.get("id").is_none() => Some(Value::Null), // a notification: no reply
        _ => Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}})),
    }
}

async fn call(m: &Value) -> Value {
    let id = m.get("id").cloned().unwrap_or(Value::Null);
    let tool = m["params"]["name"].as_str().unwrap_or("");
    let text = match to_req(tool, m["params"]["arguments"].clone()) {
        Err(e) => format!("Error: {e}"),
        Ok(req) => match ask_daemon(req).await { Ok(ev) => render(tool, &ev), Err(e) => format!("Error: {e}") },
    };
    let is_error = text.starts_with("Error:");
    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": text}], "isError": is_error}})
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        let Ok(m) = serde_json::from_str::<Value>(&line) else { continue };
        let reply = match rpc_local(&m) { Some(Value::Null) => continue, Some(r) => r, None => call(&m).await };
        out.write_all(format!("{reply}\n").as_bytes()).await?;
        out.flush().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use local::{LocalEvent, LocalReq};
    use serde_json::json;

    use super::*;

    #[test]
    fn pair_args_become_a_pair_request() {
        let r = to_req("handoff_pair", json!({"to_email":"c@m.com","summary":"s","message":"m","my_chat":"Docs FA"})).unwrap();
        assert_eq!(r, LocalReq::Pair { to: "c@m.com".into(), summary: "s".into(), message: "m".into(), files: vec![], my_chat: "Docs FA".into(), new: false });
        let r = to_req("handoff_pair", json!({"to_email":"c@m.com","summary":"s","message":"m","my_chat":"x","files":["/a.png"]})).unwrap();
        assert!(matches!(r, LocalReq::Pair { files, .. } if files == vec!["/a.png".to_string()]));
    }

    #[test]
    fn missing_conn_is_a_readable_error() {
        assert_eq!(to_req("handoff_say", json!({"text":"oi"})), Err("missing argument: conn".into()));
    }

    #[test]
    fn taken_renders_paths_one_per_line() {
        let ev = LocalEvent::Taken { pkg: "p".into(), from: "c@m.com".into(), summary: "s".into(), message: "m".into(), paths: vec!["/x/a".into(), "/x/b".into()] };
        assert!(render("handoff_take", &ev).contains("- /x/a\n- /x/b"));
    }

    #[test]
    fn tools_list_has_the_eleven_tools() {
        let out = rpc_local(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
        let names: Vec<&str> = out["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["handoff_pair", "handoff_say", "handoff_conns", "handoff_take", "handoff_end", "handoff_ping", "handoff_mailbox", "handoff_mail_to", "handoff_mail_read", "handoff_mail_discard", "handoff_rechat"]);
    }

    #[test]
    fn say_and_ping_report_whether_the_other_side_is_there() {
        assert_eq!(to_req("handoff_ping", json!({"conn":"k1"})), Ok(LocalReq::Ping { conn: "k1".into() }));
        let say = LocalReq::Say { conn: "k1".into(), text: "oi".into() };
        let (up, down) = (LocalEvent::PeerState { conn: "k1".into(), online: true }, LocalEvent::PeerState { conn: "k1".into(), online: false });
        assert!(local::answers(&say, &up) && !local::answers(&say, &LocalEvent::Ok));
        assert!(local::answers(&LocalReq::Conns, &LocalEvent::State { email: None, dnd: false, conns: vec![], mailbox: 0, visible: true, paused: false }));
        assert_eq!(render("handoff_say", &up), "Sent.");
        assert!(render("handoff_say", &down).starts_with("Error:") && render("handoff_say", &down).contains("offline"));
        assert!(render("handoff_ping", &up).contains("online") && !render("handoff_ping", &up).starts_with("Error:"));
        assert!(render("handoff_ping", &down).contains("offline"));
        assert!(render("handoff_say", &LocalEvent::Error { code: "offline".into() }).contains("relay"));
    }
}
