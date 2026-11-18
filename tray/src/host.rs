//! Hosting the network's relay in the background: `relay.exe` from the app's own folder, no
//! window, its data and login codes in %APPDATA%\Handoff.
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::Duration;

use trayui::host::{PORT, lan_url};

pub fn data_dir() -> PathBuf { PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Handoff") }
pub fn codes_file() -> PathBuf { data_dir().join("codes.log") }

/// This PC's address on the network: the local end of a UDP "connection" (no packet is sent).
pub fn lan() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    match s.local_addr().ok()?.ip() { std::net::IpAddr::V4(ip) => lan_url(&[ip], PORT), _ => None }
}

/// A relay already answers on this PC (one left by an earlier run, or started by hand).
fn already_up() -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], PORT).into(), Duration::from_millis(300)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = s.write_all(b"GET /install HTTP/1.1\r\nHost: 127.0.0.1:8787\r\nConnection: close\r\n\r\n");
    let mut head = [0u8; 12];
    s.read_exact(&mut head).is_ok() && head.starts_with(b"HTTP/1.1 200")
}

/// Starts the relay (or adopts one already up). `Ok(None)`: adopted; `Err`: why it could not start.
pub fn start() -> Result<Option<Child>, String> {
    if already_up() { return Ok(None) }
    let dir = std::env::current_exe().map_err(|e| e.to_string())?.parent().map(PathBuf::from).unwrap_or_default();
    let _ = std::fs::create_dir_all(data_dir());
    let mut cmd = Command::new(dir.join("relay.exe"));
    cmd.env("HANDOFF_BIND", format!("0.0.0.0:{PORT}"))
        // a relay.redb named by hand keeps its accounts; otherwise the app's own
        .env("HANDOFF_DB", std::env::var_os("HANDOFF_DB").map(PathBuf::from).unwrap_or_else(|| data_dir().join("relay.redb")))
        .env("HANDOFF_DIST", &dir)
        .env("HANDOFF_CODES_FILE", codes_file());
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); } // CREATE_NO_WINDOW
    let mut child = cmd.spawn().map_err(|_| "Não achei o relay.exe na pasta do Handoff".to_string())?;
    std::thread::sleep(Duration::from_millis(900));
    match child.try_wait() {
        Ok(Some(_)) => Err(format!("A porta {PORT} já está em uso")),
        _ => { ensure_firewall(); Ok(Some(child)) }
    }
}

/// Stops a relay this app adopted instead of starting (it has no handle to it): by name, as the
/// app hosts the only relay on this PC.
pub fn stop_adopted() {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/IM", "relay.exe", "/F"]);
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
    let _ = cmd.status();
}

/// Friends reach port 8787 (TCP; UDP for "Procurar o Handoff na rede") only with inbound rules, on
/// private networks only (never café Wi-Fi): the missing ones are made at once, Windows asks once.
fn ensure_firewall() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let script = "$c=@(); \
            if (-not (Get-NetFirewallRule -DisplayName 'Handoff relay' -ErrorAction SilentlyContinue)) { $c+='New-NetFirewallRule -DisplayName ''Handoff relay'' -Direction Inbound -Protocol TCP -LocalPort 8787 -Profile Private,Domain -Action Allow' }; \
            if (-not (Get-NetFirewallRule -DisplayName 'Handoff descoberta' -ErrorAction SilentlyContinue)) { $c+='New-NetFirewallRule -DisplayName ''Handoff descoberta'' -Direction Inbound -Protocol UDP -LocalPort 8787 -Profile Private,Domain -Action Allow' }; \
            if ($c) { Start-Process powershell -Verb RunAs -WindowStyle Hidden -ArgumentList '-NoProfile','-Command',($c -join '; ') }";
        let _ = Command::new("powershell").args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script]).creation_flags(0x0800_0000).spawn();
    }
}
