//! rdpwrap — installer / uninstaller / status tool for the Windows 11 RDP
//! Wrapper (Phase 3). x64 only.
//!
//! Subcommands:
//!   status     show TermService + wrapper state (read-only; no admin needed)
//!   diagnose   report edition / HVCI / Smart App Control / tamper protection
//!   install    deploy the wrapper and configure TermService (admin)
//!   uninstall  restore the stock ServiceDll and remove files (admin)
//!
//! Nothing here disables antivirus, HVCI, Smart App Control, or tamper
//! protection; it detects and reports them. `termsrv.dll` is never modified.

mod admin;
mod deploy;
mod diag;
mod firewall;
mod registry;
mod service;
mod termsrv;

use clap::{Parser, Subcommand};
use std::io::Write;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "rdpwrap", about = "RDP Wrapper for Windows 11 — install/uninstall/status", version)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show TermService and wrapper status (read-only).
    Status,
    /// Report the security environment (read-only).
    Diagnose,
    /// Install the wrapper and configure TermService (requires admin).
    Install(InstallArgs),
    /// Restore the stock termsrv.dll ServiceDll and remove files (requires admin).
    Uninstall(UninstallArgs),
}

#[derive(Parser)]
struct InstallArgs {
    /// Source rdpwrap.dll (default: beside this executable).
    #[arg(long)]
    dll: Option<PathBuf>,
    /// Source rdpwrap.ini (default: beside this executable).
    #[arg(long)]
    ini: Option<PathBuf>,
    /// Do not add firewall rules.
    #[arg(long)]
    no_firewall: bool,
    /// Proceed without the interactive confirmation.
    #[arg(long)]
    yes: bool,
    /// Print what would happen and make no changes.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Parser)]
struct UninstallArgs {
    /// Keep the firewall rules.
    #[arg(long)]
    keep_firewall: bool,
    /// Proceed without the interactive confirmation.
    #[arg(long)]
    yes: bool,
    /// Print what would happen and make no changes.
    #[arg(long)]
    dry_run: bool,
}

fn termsrv_path() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\termsrv.dll")
}

fn main() {
    let cli = Cli::parse();
    let code = match cli.cmd.unwrap_or(Cmd::Status) {
        Cmd::Status => cmd_status(),
        Cmd::Diagnose => cmd_diagnose(),
        Cmd::Install(a) => cmd_install(a),
        Cmd::Uninstall(a) => cmd_uninstall(a),
    };
    std::process::exit(code);
}

fn cmd_status() -> i32 {
    println!("RDP Wrapper status");
    println!("==================");

    match registry::termservice_image_path() {
        Ok(p) => {
            let svchosted = p.to_lowercase().contains("svchost");
            println!("  TermService host : {p}");
            println!("  svchost-hosted   : {}", if svchosted { "yes" } else { "NO (unsupported)" });
        }
        Err(e) => println!("  TermService host : <error: {e}>"),
    }

    let dll = registry::service_dll().unwrap_or_default();
    let installed = dll.to_lowercase().contains("rdpwrap.dll");
    println!("  ServiceDll       : {}", if dll.is_empty() { "<unreadable>" } else { &dll });
    println!("  Wrapper installed: {}", if installed { "yes" } else { "no" });

    let (state, pid) = service::termservice_state();
    println!("  Service state    : {} (pid {pid})", service::state_name(state));

    let tpath = termsrv_path();
    match termsrv::file_version(&tpath) {
        Some(ver) => {
            println!("  termsrv.dll ver  : {ver}");
            // Which INI governs this build (the deployed one, if any)?
            let ini = deploy::ini_path();
            if ini.exists() {
                let ok = termsrv::ini_has_section(&ini, &ver);
                println!("  Build supported  : {}", if ok { "yes (INI section present)" } else { "NO — no INI section for this build" });
            } else {
                println!("  Build supported  : unknown (no rdpwrap.ini deployed)");
            }
        }
        None => println!("  termsrv.dll ver  : <unreadable at {tpath}>"),
    }
    0
}

fn cmd_diagnose() -> i32 {
    let note = match termsrv::file_version(&termsrv_path()) {
        Some(v) => {
            let ini = deploy::ini_path();
            if ini.exists() && termsrv::ini_has_section(&ini, &v) {
                format!("termsrv {v} — section present")
            } else {
                format!("termsrv {v} — no INI section deployed for this build")
            }
        }
        None => "termsrv.dll version unreadable".into(),
    };
    diag::report(&note);
    0
}

fn confirm(prompt: &str) -> bool {
    print!("{prompt} [y/N]: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim(), "y" | "Y" | "yes" | "YES")
}

fn require_admin() -> Result<(), i32> {
    if admin::is_elevated() {
        Ok(())
    } else {
        eprintln!("[-] This command needs an elevated prompt. Run as Administrator.");
        Err(1)
    }
}

fn cmd_install(a: InstallArgs) -> i32 {
    if !a.dry_run {
        if let Err(c) = require_admin() {
            return c;
        }
    }

    // Resolve source files (beside the exe unless overridden).
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let src_dll = a.dll.clone().or_else(|| exe_dir.as_ref().map(|d| d.join("rdpwrap.dll")));
    let src_ini = a.ini.clone().or_else(|| exe_dir.as_ref().map(|d| d.join("rdpwrap.ini")));
    let (Some(src_dll), Some(src_ini)) = (src_dll, src_ini) else {
        eprintln!("[-] Could not locate source rdpwrap.dll / rdpwrap.ini. Use --dll / --ini.");
        return 1;
    };
    if !src_dll.exists() || !src_ini.exists() {
        eprintln!("[-] Missing source files:");
        if !src_dll.exists() { eprintln!("    {}", src_dll.display()); }
        if !src_ini.exists() { eprintln!("    {}", src_ini.display()); }
        return 1;
    }

    // Preflight: svchost hosting and no foreign ServiceDll.
    match registry::termservice_image_path() {
        Ok(p) if p.to_lowercase().contains("svchost") => {}
        Ok(p) => {
            eprintln!("[-] TermService is not svchost-hosted (ImagePath: {p}). Unsupported.");
            return 1;
        }
        Err(e) => {
            eprintln!("[-] Cannot read TermService ImagePath: {e}");
            return 1;
        }
    }
    let cur_dll = registry::service_dll().unwrap_or_default().to_lowercase();
    if !cur_dll.is_empty() && !cur_dll.contains("termsrv.dll") && !cur_dll.contains("rdpwrap.dll") {
        eprintln!("[-] A third-party TermService ServiceDll is present: {cur_dll}");
        eprintln!("    Refusing to overwrite it.");
        return 1;
    }

    // Build support check (warn, don't block — the wrapper safely no-ops).
    let ver = termsrv::file_version(&termsrv_path());
    match &ver {
        Some(v) if termsrv::ini_has_section(&src_ini, v) => {
            println!("[+] termsrv.dll {v}: INI section present.");
        }
        Some(v) => {
            println!("[!] termsrv.dll {v}: NO INI section in the source INI.");
            println!("    The wrapper will load but apply no patch until an offset section exists.");
        }
        None => println!("[!] Could not read termsrv.dll version."),
    }

    diag::report(ver.as_deref().unwrap_or("unknown"));

    let dest_dll = deploy::dll_path();
    if a.dry_run {
        println!("\n-- dry run: would perform --");
        println!("  create {} and grant S-1-5-18, S-1-5-6", deploy::install_dir().display());
        println!("  copy {} -> {}", src_dll.display(), dest_dll.display());
        println!("  copy {} -> {}", src_ini.display(), deploy::ini_path().display());
        println!("  set HKLM ServiceDll (REG_EXPAND_SZ) = {}", dest_dll.display());
        println!("  set fDenyTSConnections=0, EnableConcurrentSessions=1, AllowMultipleTSSessions=1");
        if !a.no_firewall { println!("  {}", firewall::describe()); }
        println!("  set TermService auto-start and restart it");
        return 0;
    }

    if !a.yes && !confirm("Proceed with install?") {
        println!("Aborted.");
        return 1;
    }

    // Apply.
    if let Err(e) = deploy::create_dir_and_grant() { return fail("create/grant dir", e); }
    println!("[+] Install directory ready: {}", deploy::install_dir().display());
    if let Err(e) = deploy::copy_files(&src_dll, &src_ini) { return fail("copy files", e); }
    println!("[+] Copied rdpwrap.dll and rdpwrap.ini");

    // If the deployed INI has no section for this build, try to generate one
    // with offsetgen (needs public symbols) and append it. The wrapper's
    // original-byte guards keep a wrong section from being applied.
    if let Some(ver) = &ver {
        if !termsrv::ini_has_section(&deploy::ini_path(), ver) {
            match generate_section_into(&deploy::ini_path()) {
                Ok(true) => println!("[+] Generated INI section for {ver} via offsetgen"),
                Ok(false) => println!(
                    "[!] No INI section for {ver} and offsetgen not found beside the exe.\n\
                     \x20   The wrapper will load but apply no patch until a section is added."
                ),
                Err(e) => println!("[!] Could not generate a section for {ver}: {e}"),
            }
        }
    }

    if let Err(e) = registry::set_service_dll(&dest_dll.to_string_lossy()) { return fail("set ServiceDll", e); }
    println!("[+] ServiceDll -> {}", dest_dll.display());
    if let Err(e) = registry::configure_terminal_server(true) { return fail("configure Terminal Server", e); }
    println!("[+] Terminal Server registry configured (RDP enabled, concurrent sessions)");
    if !a.no_firewall {
        match firewall::add() {
            Ok(()) => println!("[+] Firewall: 3389 TCP/UDP allowed (Private profile, local subnet)"),
            Err(e) => println!("[!] Firewall rule not added: {e}"),
        }
    }
    let _ = service::set_autostart();
    match service::restart_termservice() {
        Ok(()) => println!("[+] TermService restarted"),
        Err(e) => println!("[!] Could not restart TermService automatically ({e}).\n    Reboot to apply."),
    }
    println!("\n[+] Install complete.");
    cmd_status();
    0
}

fn cmd_uninstall(a: UninstallArgs) -> i32 {
    if !a.dry_run {
        if let Err(c) = require_admin() {
            return c;
        }
    }
    if a.dry_run {
        println!("-- dry run: would perform --");
        println!("  set HKLM ServiceDll = %SystemRoot%\\System32\\termsrv.dll");
        println!("  restart TermService");
        println!("  remove {} and {}", deploy::dll_path().display(), deploy::ini_path().display());
        if !a.keep_firewall { println!("  netsh advfirewall firewall delete rule name=\"RDP Wrapper (LAN)\""); }
        println!("  (fDenyTSConnections / concurrent-session settings are left as-is)");
        return 0;
    }
    if !a.yes && !confirm("Restore stock termsrv.dll ServiceDll and remove the wrapper?") {
        println!("Aborted.");
        return 1;
    }

    if let Err(e) = registry::reset_service_dll() { return fail("reset ServiceDll", e); }
    println!("[+] ServiceDll restored to stock termsrv.dll");
    match service::restart_termservice() {
        Ok(()) => println!("[+] TermService restarted"),
        Err(e) => println!("[!] Could not restart TermService ({e}). Reboot to finish."),
    }
    match deploy::remove_files() {
        Ok(()) => println!("[+] Removed wrapper files"),
        Err(e) => println!("[!] Some files could not be removed: {e}"),
    }
    if !a.keep_firewall {
        match firewall::remove() {
            Ok(()) => println!("[+] Firewall rules removed"),
            Err(e) => println!("[!] Firewall rule not removed: {e}"),
        }
    }
    println!("\n[+] Uninstall complete. RDP itself remains enabled; adjust Remote Desktop settings if you want it off.");
    0
}

fn fail(what: &str, err: impl std::fmt::Display) -> i32 {
    eprintln!("[-] {what}: {err}");
    1
}

/// Run `offsetgen --emit-ini` (if found beside this exe) and append the section
/// to `ini_path`. Returns Ok(false) if offsetgen is not present.
fn generate_section_into(ini_path: &std::path::Path) -> Result<bool, String> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .ok_or("cannot resolve executable directory")?;
    let offsetgen = exe_dir.join("offsetgen.exe");
    if !offsetgen.exists() {
        return Ok(false);
    }
    let tmp = std::env::temp_dir().join("rdpwrap-section.ini");
    let status = std::process::Command::new(&offsetgen)
        .arg("--dll")
        .arg(termsrv_path())
        .arg("--emit-ini")
        .arg("--out")
        .arg(&tmp)
        .status()
        .map_err(|e| format!("run offsetgen: {e}"))?;
    if !status.success() {
        return Err(format!("offsetgen exited with {status}"));
    }
    let section = std::fs::read_to_string(&tmp).map_err(|e| format!("read generated section: {e}"))?;
    let _ = std::fs::remove_file(&tmp);

    let mut existing = std::fs::read_to_string(ini_path).unwrap_or_default();
    if !existing.ends_with('\n') {
        existing.push('\n');
    }
    existing.push('\n');
    existing.push_str(&section);
    std::fs::write(ini_path, existing).map_err(|e| format!("append section: {e}"))?;
    Ok(true)
}
