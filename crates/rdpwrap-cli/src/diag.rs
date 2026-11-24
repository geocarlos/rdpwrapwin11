//! Read-only environment diagnostics. These features can block or flag an
//! unsigned service DLL; this tool REPORTS them and never changes them. The
//! user decides what to do (e.g. add an AV exclusion).

use winreg::enums::*;
use winreg::RegKey;

fn hklm() -> RegKey {
    RegKey::predef(HKEY_LOCAL_MACHINE)
}

fn dword(path: &str, name: &str) -> Option<u32> {
    hklm()
        .open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
        .ok()?
        .get_value(name)
        .ok()
}

fn string(path: &str, name: &str) -> Option<String> {
    hklm()
        .open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
        .ok()?
        .get_value(name)
        .ok()
}

/// Windows edition, e.g. "Windows 11 Pro". `ProductName` still reads
/// "Windows 10 ..." on Windows 11 (Microsoft never updated it), so the OS name
/// is corrected from the build number (>= 22000 is Windows 11).
pub fn windows_edition() -> String {
    let base = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let product = string(base, "ProductName").unwrap_or_else(|| "Windows".into());
    let build: u32 = string(base, "CurrentBuildNumber")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if build >= 22000 && product.contains("Windows 10") {
        product.replacen("Windows 10", "Windows 11", 1)
    } else {
        product
    }
}

pub fn edition_id() -> String {
    string(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "EditionID")
        .unwrap_or_else(|| "unknown".into())
}

/// Memory integrity (HVCI) enabled?
pub fn hvci_enabled() -> bool {
    dword(
        r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity",
        "Enabled",
    ) == Some(1)
}

/// Smart App Control state: 0 = off, 1 = enforced, 2 = evaluation, None = n/a.
pub fn smart_app_control() -> Option<u32> {
    dword(r"SYSTEM\CurrentControlSet\Control\CI\Policy", "VerifiedAndReputablePolicyState")
}

/// Defender tamper protection on? (value 5 = enabled).
pub fn tamper_protection() -> bool {
    dword(r"SOFTWARE\Microsoft\Windows Defender\Features", "TamperProtection") == Some(5)
}

/// Print a human-readable report. `supported_note` describes build support.
pub fn report(supported_note: &str) {
    println!("Environment diagnostics (read-only):");
    println!("  Windows edition      : {} ({})", windows_edition(), edition_id());
    println!("  Build support        : {supported_note}");
    println!(
        "  Memory integrity/HVCI: {}",
        if hvci_enabled() { "on (kernel-mode; does not gate this user-mode DLL)" } else { "off" }
    );
    match smart_app_control() {
        Some(1) => println!("  Smart App Control    : ENFORCED — blocks the unsigned DLL (sign it or disable SAC)"),
        Some(2) => println!("  Smart App Control    : evaluation mode — may block the unsigned DLL"),
        Some(0) => println!("  Smart App Control    : off"),
        _ => println!("  Smart App Control    : not present"),
    }
    println!(
        "  Defender tamper prot.: {}",
        if tamper_protection() { "on" } else { "off/unknown" }
    );
    println!(
        "  Note: the main obstacle is antivirus. Defender flags rdpwrap.dll as RDPWrap by\n\
         \x20       content, so add an exclusion for the install directory yourself before\n\
         \x20       installing. HVCI is kernel-mode and does not block a user-mode service DLL;\n\
         \x20       it is reported only for awareness. This tool never disables any of these."
    );
}
