//! Where the daemon keeps things, and how incoming files land on disk.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use local::PackageBody;

#[derive(Clone, Debug)]
pub struct Paths { pub root: PathBuf }

impl Paths {
    pub fn new(root: PathBuf) -> Paths { Paths { root } }
    /// `HANDOFF_DIR`, else `~/.handoff`. The override lets two daemons share one machine (tests, demos).
    pub fn home() -> Paths { Paths::new(std::env::var_os("HANDOFF_DIR").map(PathBuf::from).unwrap_or_else(|| home_dir().join(".handoff"))) }
    pub fn inbox(&self, pkg: &str) -> PathBuf { self.root.join("inbox").join(safe_file_name(pkg)) }
    pub fn file(&self, name: &str) -> PathBuf { self.root.join(name) }

    /// Creates the state folder and the inbox, both private to the user.
    pub fn ensure(&self) -> io::Result<()> {
        for d in [self.root.clone(), self.root.join("inbox")] { private_dir(&d)?; }
        Ok(())
    }
}

/// The user's home: $HOME on Linux/WSL, %USERPROFILE% on Windows.
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// Creates `d`; on Unix only its owner can enter it. Windows profile folders are already private to the user.
pub fn private_dir(d: &Path) -> io::Result<()> {
    fs::create_dir_all(d)?;
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; fs::set_permissions(d, fs::Permissions::from_mode(0o700))?; }
    Ok(())
}

/// `alice@example.com` + `Telas do FA` → `alice: Telas do FA`.
pub fn sender_name(email: &str, chat: &str) -> String {
    format!("{}: {chat}", email.split('@').next().unwrap_or(email))
}

/// Only the last path component survives, so nothing written can leave the package folder.
pub fn safe_file_name(raw: &str) -> String {
    let last = Path::new(raw).file_name().and_then(|n| n.to_str()).unwrap_or("");
    if last.is_empty() || last == "." || last == ".." { "file".into() } else { last.into() }
}

/// Writes every file of a package into `inbox/<pkg>/`; a repeated name gets " (2)", " (3)"...
pub fn write_package(paths: &Paths, pkg: &str, body: &PackageBody) -> io::Result<Vec<PathBuf>> {
    let dir = paths.inbox(pkg);
    private_dir(&dir)?;
    let mut out = vec![];
    for f in &body.files {
        let name = safe_file_name(&f.name);
        let mut path = dir.join(&name);
        let mut n = 2;
        while out.contains(&path) || path.exists() {
            let p = Path::new(&name);
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
            path = dir.join(match p.extension().and_then(|e| e.to_str()) { Some(ext) => format!("{stem} ({n}).{ext}"), None => format!("{stem} ({n})") });
            n += 1;
        }
        let data = B64.decode(&f.data_b64).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(&path, data)?;
        out.push(path);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use local::{FileBlob, PackageBody};

    use super::*;

    fn blob(name: &str) -> FileBlob { FileBlob { name: name.into(), data_b64: "AAEC".into() } }

    #[test]
    fn sender_name_uses_the_local_part() {
        assert_eq!(sender_name("alice@example.com", "Telas do FA"), "alice: Telas do FA");
    }

    #[test]
    fn dangerous_file_names_are_flattened() {
        assert_eq!(safe_file_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_file_name("/abs/tela.png"), "tela.png");
        assert_eq!(safe_file_name(".."), "file");
        assert_eq!(safe_file_name(""), "file");
    }

    #[test]
    fn each_package_gets_its_own_folder_and_repeated_names_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().join("h"));
        paths.ensure().unwrap();
        let a = write_package(&paths, "p1", &PackageBody { message: String::new(), files: vec![blob("tela.png")] }).unwrap();
        let b = write_package(&paths, "p2", &PackageBody { message: String::new(), files: vec![blob("tela.png"), blob("../tela.png")] }).unwrap();
        assert_eq!(a, vec![paths.inbox("p1").join("tela.png")]);
        assert_eq!(b, vec![paths.inbox("p2").join("tela.png"), paths.inbox("p2").join("tela (2).png")]);
        assert_eq!(std::fs::read(&b[1]).unwrap(), vec![0, 1, 2]);
    }
}
