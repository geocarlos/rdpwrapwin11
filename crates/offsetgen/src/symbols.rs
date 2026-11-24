//! Resolve the Terminal Services policy functions and the licensing-state
//! globals from termsrv.pdb.
//!
//! The wrapper identifies where it needs to act by *function name* (e.g.
//! `CDefPolicy::Query`). Microsoft ships public symbols for termsrv.dll, so we
//! can look these names up directly instead of scanning bytes. The result is a
//! set of RVAs (relative virtual addresses) keyed by the INI field they feed.
//!
//! This module only *locates* things. Turning a located function into the exact
//! in-memory edit the wrapper applies is a separate, build-specific step (see
//! the plan, phase 1 step 4) and is intentionally not done here.

use anyhow::{anyhow, Context, Result};
use pdb::{FallibleIterator, SymbolData, PDB};
use std::collections::BTreeMap;
use std::fs::File;

/// Decorated/undecorated names we look for. Public PDBs expose these as the
/// mangled public symbols; we match on a readable substring that is stable
/// across builds.
pub struct Targets;

impl Targets {
    /// Functions whose location the wrapper needs.
    ///
    /// Public PDBs store member functions in MSVC-mangled form:
    /// `Class::Method` becomes `?Method@Class@@...`. We match on the mangled
    /// prefix (ending in `@@`) so, e.g., `GetInstanceOfTSLicense` does not also
    /// catch `GetInstanceOfTSLicenseInternal`, and `CSessionArbitrationHelper`
    /// is not confused with `...HelperMgr` / `CDefaultSessionArbitrationHelper`.
    pub const FUNCTIONS: &'static [(&'static str, &'static str, &'static str)] = &[
        // (INI purpose, human name, mangled prefix to match)
        ("DefPolicy", "CDefPolicy::Query", "?Query@CDefPolicy@@"),
        (
            "SingleUser",
            "CSessionArbitrationHelper::IsSingleSessionPerUserEnabled",
            "?IsSingleSessionPerUserEnabled@CSessionArbitrationHelper@@",
        ),
        (
            "LocalOnly",
            "CEnforcementCore::GetInstanceOfTSLicense",
            "?GetInstanceOfTSLicense@CEnforcementCore@@",
        ),
        ("SLInit", "CSLQuery::Initialize", "?Initialize@CSLQuery@@"),
    ];

    /// Licensing-state globals written by the CSLQuery::Initialize hook. These
    /// appear as public data symbols in the PDB.
    pub const GLOBALS: &'static [&'static str] = &[
        "bInitialized",
        "bServerSku",
        "lMaxUserSessions",
        "bAppServerAllowed",
        "bRemoteConnAllowed",
        "bMultimonAllowed",
        "ulMaxDebugSessions",
        "bFUSEnabled",
    ];
}

/// RVAs resolved from the PDB, grouped the way the INI wants them.
#[derive(Debug, Default)]
pub struct Resolved {
    /// INI purpose -> function RVA (hex-ready u32).
    pub functions: BTreeMap<String, u32>,
    /// global name -> RVA.
    pub globals: BTreeMap<String, u32>,
}

/// Debug helper: print every public/data/procedure symbol whose name contains
/// `needle` (case-insensitive), with its RVA. Used to discover the real
/// (mangled) spelling of the targets in a given PDB.
pub fn dump_matching(pdb_path: &std::path::Path, needle: &str) -> Result<()> {
    let file = File::open(pdb_path)?;
    let mut pdb = PDB::open(file)?;
    let address_map = pdb.address_map()?;
    let symbol_table = pdb.global_symbols()?;
    let mut symbols = symbol_table.iter();
    let needle_lc = needle.to_lowercase();
    let mut n = 0u32;
    while let Some(symbol) = symbols.next()? {
        let data = match symbol.parse() {
            Ok(d) => d,
            Err(_) => continue,
        };
        let (name, offset) = match data {
            SymbolData::Public(p) => (p.name.to_string(), p.offset),
            SymbolData::Data(d) => (d.name.to_string(), d.offset),
            SymbolData::Procedure(p) => (p.name.to_string(), p.offset),
            _ => continue,
        };
        if name.to_lowercase().contains(&needle_lc) {
            let rva = offset.to_rva(&address_map).map(|r| r.0).unwrap_or(0);
            println!("  {:>8X}  {}", rva, name);
            n += 1;
        }
    }
    println!("# {n} symbol(s) matched \"{needle}\"");
    Ok(())
}

/// Map of RVA -> symbol name for every public/data/procedure symbol. Used to
/// annotate disassembly. When several names share an RVA the first wins.
pub fn all_names(pdb_path: &std::path::Path) -> Result<BTreeMap<u32, String>> {
    let file = File::open(pdb_path)?;
    let mut pdb = PDB::open(file)?;
    let address_map = pdb.address_map()?;
    let symbol_table = pdb.global_symbols()?;
    let mut symbols = symbol_table.iter();
    let mut out = BTreeMap::new();
    while let Some(symbol) = symbols.next()? {
        let (name, offset) = match symbol.parse() {
            Ok(SymbolData::Public(p)) => (p.name.to_string(), p.offset),
            Ok(SymbolData::Data(d)) => (d.name.to_string(), d.offset),
            Ok(SymbolData::Procedure(p)) => (p.name.to_string(), p.offset),
            _ => continue,
        };
        if let Some(r) = offset.to_rva(&address_map) {
            out.entry(r.0).or_insert_with(|| name.into_owned());
        }
    }
    Ok(out)
}

/// Open a PDB file and resolve all known targets. `image_base_rva` resolution
/// is done via the PDB's own address map so the values are true RVAs.
pub fn resolve(pdb_path: &std::path::Path) -> Result<Resolved> {
    let file = File::open(pdb_path)
        .with_context(|| format!("open PDB {}", pdb_path.display()))?;
    let mut pdb = PDB::open(file).context("parse PDB")?;

    let address_map = pdb.address_map().context("PDB address map")?;
    let symbol_table = pdb.global_symbols().context("PDB global symbols")?;

    let mut out = Resolved::default();
    let mut symbols = symbol_table.iter();

    while let Some(symbol) = symbols.next().context("iterate symbols")? {
        let data = match symbol.parse() {
            Ok(d) => d,
            Err(_) => continue,
        };
        let (name, offset) = match data {
            SymbolData::Public(p) => (p.name.to_string(), p.offset),
            SymbolData::Data(d) => (d.name.to_string(), d.offset),
            SymbolData::Procedure(p) => (p.name.to_string(), p.offset),
            _ => continue,
        };
        let rva = match offset.to_rva(&address_map) {
            Some(r) => r.0,
            None => continue,
        };
        let name = name.as_ref();

        for (purpose, _human, frag) in Targets::FUNCTIONS {
            if name.contains(frag) && !out.functions.contains_key(*purpose) {
                out.functions.insert((*purpose).to_string(), rva);
            }
        }
        for g in Targets::GLOBALS {
            // Static members mangle as `?name@CSLQuery@@0...`; the class-scoped
            // prefix avoids collisions with unrelated symbols.
            let frag = format!("?{g}@CSLQuery@@0");
            if name.contains(&frag) && !out.globals.contains_key(*g) {
                out.globals.insert((*g).to_string(), rva);
            }
        }
    }

    if out.functions.is_empty() {
        return Err(anyhow!(
            "no target functions resolved - are these public symbols for termsrv.pdb?"
        ));
    }
    Ok(out)
}
