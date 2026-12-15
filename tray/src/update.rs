use std::path::PathBuf;
use std::process::{Child, Command};

/// The folder of the running programs, where the installer writes its `version` file.
fn programs_dir() -> PathBuf { std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_default() }

/// The body of `GET <url>`, trimmed, read by a hidden PowerShell so redirects and HTTPS work as in the installer.
/// `Err` says, in Portuguese, what went wrong.
fn http_get(url: &str) -> Result<String, String> {
    if !cfg!(windows) { return Err("A busca de atualização é só no Windows".into()) }
    let mut p = Command::new("powershell");
    p.args(["-NoProfile", "-Command", &format!("(Invoke-WebRequest -UseBasicParsing '{url}').Content")]);
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; p.creation_flags(0x0800_0000); }
    let out = p.output().map_err(|_| "Não consegui abrir o PowerShell".to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(if err.contains("404") { "Ainda não há versão publicada para atualizar".into() } else { "Não consegui consultar a versão mais nova".into() });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Whether the official release the relay points to (`<relay>/version`) is newer than the installed programs
/// (`Ok(true)`); a PC with no `version` file counts as older. `Err` says, in Portuguese, why it could not be asked.
pub fn check() -> Result<bool, String> {
    let relay = local::update::relay_url().ok_or("Não sei qual é o relay deste PC")?;
    let relay = local::update::update_command(&relay).map(|_| relay).ok_or("Endereço do relay inválido")?;
    let theirs = http_get(&format!("{}/version", relay.trim().trim_end_matches('/')))?;
    Ok(local::update::installed_version(&programs_dir()).as_deref() != Some(theirs.as_str()))
}

/// Starts the relay's installer in update mode in a hidden PowerShell: it closes this app, replaces the
/// programs with the official release and opens it again. `Err` says, in Portuguese, why it could not start.
pub fn start() -> Result<Child, String> {
    if !cfg!(windows) { return Err("A atualização pela bandeja é só no Windows".into()) }
    let relay = local::update::relay_url().ok_or("Não sei qual é o relay deste PC")?;
    let cmd = local::update::update_command(&relay).ok_or("Endereço do relay inválido")?;
    let mut p = Command::new("powershell");
    p.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-Command", &cmd]);
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; p.creation_flags(0x0800_0000); }
    p.spawn().map_err(|_| "Não consegui abrir o PowerShell".to_string())
}
