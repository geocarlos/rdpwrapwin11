//! Firewall rules via netsh. Unlike the original installer (which opened 3389 on
//! ALL profiles), these rules are scoped to the Private profile and the local
//! subnet only — appropriate for a home LAN and nothing wider.

use std::process::Command;

const RULE_NAME: &str = "RDP Wrapper (LAN)";

fn netsh(args: &[&str]) -> Result<(), String> {
    let out = Command::new("netsh")
        .args(args)
        .output()
        .map_err(|e| format!("failed to run netsh: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "netsh exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stdout).trim()
        ))
    }
}

/// Add inbound allow rules for 3389 TCP+UDP, Private profile, local subnet only.
pub fn add() -> Result<(), String> {
    for proto in ["TCP", "UDP"] {
        netsh(&[
            "advfirewall", "firewall", "add", "rule",
            &format!("name={RULE_NAME}"),
            "dir=in", "action=allow",
            &format!("protocol={proto}"),
            "localport=3389",
            "profile=private",
            "remoteip=localsubnet",
        ])?;
    }
    Ok(())
}

/// Remove the rules we added (by name). Leaves Windows' built-in "Remote
/// Desktop" rules untouched.
pub fn remove() -> Result<(), String> {
    netsh(&[
        "advfirewall", "firewall", "delete", "rule",
        &format!("name={RULE_NAME}"),
    ])
}

/// The commands `add` would run, for --dry-run output.
pub fn describe() -> String {
    format!(
        "netsh advfirewall firewall add rule name=\"{RULE_NAME}\" dir=in action=allow \
         protocol=TCP/UDP localport=3389 profile=private remoteip=localsubnet"
    )
}
