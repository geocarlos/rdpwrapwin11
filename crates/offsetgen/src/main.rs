//! offsetgen - locate the Terminal Services policy functions in the installed
//! termsrv.dll by name, using Microsoft's public symbols.
//!
//! Phase 1 of the RDP Wrapper for Windows 11 project (see IMPLEMENTATION_PLAN.md).
//! This tool is read-only: it inspects a DLL and its public PDB and prints where
//! the relevant functions and licensing globals live. It does not modify any
//! file, service, or running process. Producing the final INI patch section and
//! installing anything are later, separate steps.

mod disasm;
mod emit;
mod pe;
mod symbols;
mod symsrv;

use anyhow::{Context, Result};
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "offsetgen",
    about = "Resolve termsrv.dll policy-function offsets from public symbols (read-only)"
)]
struct Args {
    /// Path to termsrv.dll to inspect. Defaults to the system copy.
    #[arg(long, default_value = r"C:\Windows\System32\termsrv.dll")]
    dll: PathBuf,

    /// Local symbol cache directory.
    #[arg(long, default_value = r".\symcache")]
    symcache: PathBuf,

    /// Do not contact the symbol server; use only a PDB already in the cache.
    #[arg(long)]
    offline: bool,

    /// Override the symbol server base URL.
    #[arg(long)]
    symbol_server: Option<String>,

    /// Debug: dump every symbol whose name contains this text, then exit.
    #[arg(long)]
    grep: Option<String>,

    /// Debug: disassemble a target function (INI purpose such as `DefPolicy`,
    /// or a hex RVA such as `0xA9730`) using its .pdata bounds, then exit.
    #[arg(long)]
    disasm: Option<String>,

    /// Emit a ready-to-use INI section for this build (derives the DefPolicy
    /// patch site + original-byte guards), then exit. Writes to --out or stdout.
    #[arg(long)]
    emit_ini: bool,

    /// Destination file for --emit-ini (default: stdout).
    #[arg(long)]
    out: Option<PathBuf>,
}

fn main() -> Result<()> {
    let args = Args::parse();

    let bytes = std::fs::read(&args.dll)
        .with_context(|| format!("read {}", args.dll.display()))?;
    let id = pe::read_image(&bytes)?;

    println!("# termsrv.dll inspection");
    println!("file          : {}", args.dll.display());
    println!("file version  : {}", id.file_version);
    println!("architecture  : {}", if id.machine_is_x64 { "x64" } else { "other" });

    let pdbref = match &id.pdb {
        Some(p) => {
            println!("pdb           : {}", p.name);
            println!("pdb signature : {}", p.signature);
            p
        }
        None => {
            eprintln!("\n[!] No CodeView/PDB reference in this image; cannot resolve by symbol.");
            eprintln!("    Fall back to signature scanning (not implemented in phase 1).");
            std::process::exit(2);
        }
    };

    let pdb_path = symsrv::obtain_pdb(
        &pdbref.name,
        &pdbref.signature,
        &args.symcache,
        args.symbol_server.as_deref(),
        !args.offline,
    )
    .context("obtain PDB")?;
    println!("pdb file      : {}", pdb_path.display());

    if let Some(needle) = &args.grep {
        println!("\n# symbols matching \"{needle}\"");
        symbols::dump_matching(&pdb_path, needle)?;
        return Ok(());
    }

    let resolved = symbols::resolve(&pdb_path)?;

    if let Some(what) = &args.disasm {
        let rva = match resolved.functions.get(what.as_str()) {
            Some(r) => *r,
            None => u32::from_str_radix(what.trim_start_matches("0x").trim_start_matches("0X"), 16)
                .with_context(|| format!("{what} is neither a known purpose nor a hex RVA"))?,
        };
        let pe = object::read::pe::PeFile64::parse(&*bytes)?;
        let (b, e) = disasm::function_bounds(&pe, &bytes, rva)?;
        let names = symbols::all_names(&pdb_path)?;
        let label = names.get(&b).map(String::as_str).unwrap_or("?");
        println!("\n# disassembly {b:X}..{e:X} ({} bytes)  {label}", e - b);
        disasm::print(&pe, &bytes, b, e, &names)?;
        return Ok(());
    }

    if args.emit_ini {
        let pe = object::read::pe::PeFile64::parse(&*bytes)?;
        let section = emit::build_section(&id.file_version, &resolved, &pe, &bytes)?;
        match &args.out {
            Some(path) => {
                std::fs::write(path, &section)
                    .with_context(|| format!("write {}", path.display()))?;
                eprintln!("[+] wrote INI section for {} -> {}", id.file_version, path.display());
            }
            None => print!("{section}"),
        }
        return Ok(());
    }

    println!("\n# resolved functions (RVA)");
    for (purpose, rva) in &resolved.functions {
        println!("  {purpose:<12} {:>8X}", rva);
    }
    println!("\n# resolved licensing globals (RVA)");
    for (name, rva) in &resolved.globals {
        println!("  {name:<22} {:>8X}", rva);
    }

    let missing_fns: Vec<_> = symbols::Targets::FUNCTIONS
        .iter()
        .filter(|(p, _, _)| !resolved.functions.contains_key(*p))
        .map(|(p, _, _)| *p)
        .collect();
    if !missing_fns.is_empty() {
        println!("\n[!] not resolved: {}", missing_fns.join(", "));
    }

    println!(
        "\nNext: map each function's RVA to the exact in-memory edit for INI section \
         [{}] (phase 1 step 4). Do this before writing any INI or installing.",
        id.file_version
    );
    Ok(())
}
