//! The real ports: `claude agents --json` lists the chats; a short, clean `claude -p` posts a message.
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use local::LocalChat;
use serde::Deserialize;

use crate::ports::{Agents, Courier};

pub const PORTEIRO_PROMPT: &str = "You are a delivery bridge. Your only job: call SendMessage once, to the session named in the user message, \
with the exact text given between <text> and </text>, unchanged. Load SendMessage with ToolSearch first if needed. Then stop. Never do anything else.";

const DELIVERY_TIMEOUT: Duration = Duration::from_secs(60);

pub fn delivery_prompt(chat: &str, text: &str) -> String { format!("Deliver to session \"{chat}\":\n<text>\n{text}\n</text>") }

#[derive(Deserialize)]
struct Agent { kind: Option<String>, #[serde(rename = "sessionId")] session_id: Option<String>, name: Option<String>, status: Option<String> }

/// Interactive, named sessions only: Handoff's own `claude -p` deliveries and background sessions never show up as targets.
pub fn parse_agents(json: &str) -> Vec<LocalChat> {
    serde_json::from_str::<Vec<Agent>>(json).unwrap_or_default().into_iter()
        .filter(|a| a.kind.as_deref() == Some("interactive"))
        .filter_map(|a| Some(LocalChat { name: a.name.filter(|n| !n.is_empty())?, session_id: a.session_id.unwrap_or_default(), busy: a.status.as_deref() == Some("busy") }))
        .collect()
}

fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())) }

pub struct ClaudeAgents { pub bin: PathBuf }
impl Agents for ClaudeAgents {
    fn list(&self) -> Vec<LocalChat> {
        match Command::new(&self.bin).args(["agents", "--json"]).stdin(Stdio::null()).output() {
            Ok(o) if o.status.success() => parse_agents(&String::from_utf8_lossy(&o.stdout)),
            _ => vec![],
        }
    }
}

pub struct ClaudeCourier { pub bin: PathBuf }
impl Courier for ClaudeCourier {
    fn deliver(&self, sender: &str, chat: &str, text: &str) -> Result<(), String> {
        let mut child = Command::new(&self.bin)
            .args(["-p", "-n", sender, "--model", "haiku", "--setting-sources", "", "--system-prompt", PORTEIRO_PROMPT,
                   // `=` form: the flag is variadic and would swallow the prompt that follows
                   "--allowedTools=SendMessage,ToolSearch", &delivery_prompt(chat, text)])
            .current_dir(home()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped())
            .spawn().map_err(|e| format!("spawn: {e}"))?;
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(st)) if st.success() => return Ok(()),
                Ok(Some(st)) => {
                    let mut err = String::new();
                    if let Some(mut e) = child.stderr.take() { use std::io::Read; let _ = e.read_to_string(&mut err); }
                    return Err(format!("exit {st}: {}", err.chars().take(200).collect::<String>()));
                }
                Ok(None) if start.elapsed() > DELIVERY_TIMEOUT => { let _ = child.kill(); return Err("timeout".into()); }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(format!("wait: {e}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_json_becomes_local_chats() {
        let json = r#"[
          {"pid":1,"kind":"interactive","sessionId":"a","name":"Docs FA","status":"idle"},
          {"pid":2,"kind":"interactive","sessionId":"b","name":"Telas do FA","status":"busy"},
          {"pid":3,"kind":"background","sessionId":"c","name":"v: X","status":"idle"},
          {"pid":4,"kind":"interactive","sessionId":"d","status":"idle"}
        ]"#;
        let chats = parse_agents(json);
        assert_eq!(chats.len(), 2);
        assert_eq!((chats[1].name.as_str(), chats[1].session_id.as_str(), chats[1].busy), ("Telas do FA", "b", true));
    }

    #[test]
    fn delivery_prompt_carries_the_text_unchanged() {
        let p = delivery_prompt("Docs FA", "linha 1\nlinha 2");
        assert!(p.contains("\"Docs FA\"") && p.contains("<text>\nlinha 1\nlinha 2\n</text>"));
    }
}
