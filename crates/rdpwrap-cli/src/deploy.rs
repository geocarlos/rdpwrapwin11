//! File deployment: create the install directory, grant the service accounts
//! access, copy the wrapper DLL and INI in, and remove them on uninstall.

use std::path::{Path, PathBuf};
use std::process::Command;

/// `%ProgramFiles%\RDP Wrapper`.
pub fn install_dir() -> PathBuf {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    Path::new(&pf).join("RDP Wrapper")
}

pub fn dll_path() -> PathBuf {
    install_dir().join("rdpwrap.dll")
}
pub fn ini_path() -> PathBuf {
    install_dir().join("rdpwrap.ini")
}

/// Create the directory and grant LocalSystem (S-1-5-18) and the SERVICE group
/// (S-1-5-6) full control, inherited by the files inside.
pub fn create_dir_and_grant() -> Result<(), String> {
    let dir = install_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    for sid in ["*S-1-5-18", "*S-1-5-6"] {
        let out = Command::new("icacls")
            .arg(&dir)
            .arg("/grant")
            .arg(format!("{sid}:(OI)(CI)F"))
            .output()
            .map_err(|e| format!("failed to run icacls: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "icacls grant {sid} failed: {}",
                String::from_utf8_lossy(&out.stdout).trim()
            ));
        }
    }
    Ok(())
}

/// Copy the wrapper DLL and INI into the install directory.
pub fn copy_files(src_dll: &Path, src_ini: &Path) -> Result<(), String> {
    std::fs::copy(src_dll, dll_path())
        .map_err(|e| format!("copy DLL {}: {e}", src_dll.display()))?;
    std::fs::copy(src_ini, ini_path())
        .map_err(|e| format!("copy INI {}: {e}", src_ini.display()))?;
    Ok(())
}

/// Remove the deployed files and the directory (best-effort on the directory).
pub fn remove_files() -> Result<(), String> {
    let mut errs = Vec::new();
    for p in [ini_path(), dll_path()] {
        if p.exists() {
            if let Err(e) = std::fs::remove_file(&p) {
                errs.push(format!("remove {}: {e}", p.display()));
            }
        }
    }
    let dir = install_dir();
    if dir.exists() {
        // Only removes if empty; leave it if something else is there.
        let _ = std::fs::remove_dir(&dir);
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}
