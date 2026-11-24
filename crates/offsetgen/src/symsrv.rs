//! Fetch a PDB from Microsoft's public symbol server, or find it in a local
//! symbol cache. This is the same mechanism debuggers and WinDbg use; the URL
//! layout is the documented symsrv convention:
//!
//!   <base>/<pdbName>/<guid+age>/<pdbName>
//!
//! e.g. https://msdl.microsoft.com/download/symbols/termsrv.pdb/<SIG>/termsrv.pdb

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

const DEFAULT_SERVER: &str = "https://msdl.microsoft.com/download/symbols";

/// Locate the PDB for the given name+signature. Checks `cache_dir` first; if not
/// present and `allow_download` is set, downloads it from `server` (or the
/// default Microsoft server) into the cache. Returns the local path.
pub fn obtain_pdb(
    name: &str,
    signature: &str,
    cache_dir: &Path,
    server: Option<&str>,
    allow_download: bool,
) -> Result<PathBuf> {
    let local = cache_dir.join(name).join(signature).join(name);
    if local.is_file() {
        return Ok(local);
    }
    if !allow_download {
        return Err(anyhow!(
            "PDB not in cache at {} and downloads are disabled",
            local.display()
        ));
    }
    let base = server.unwrap_or(DEFAULT_SERVER).trim_end_matches('/');
    let url = format!("{base}/{name}/{signature}/{name}");

    std::fs::create_dir_all(local.parent().unwrap())
        .context("create symbol cache dir")?;

    let client = reqwest::blocking::Client::builder()
        // A generic client name; no user-identifying data is sent.
        .user_agent("Microsoft-Symbol-Server/10.0")
        .build()?;
    let resp = client.get(&url).send().with_context(|| format!("GET {url}"))?;
    if !resp.status().is_success() {
        return Err(anyhow!("symbol server returned {} for {}", resp.status(), url));
    }
    let bytes = resp.bytes().context("read symbol response body")?;
    std::fs::write(&local, &bytes).context("write PDB to cache")?;
    Ok(local)
}
