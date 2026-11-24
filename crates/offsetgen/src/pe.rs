//! Read identifying information from a termsrv.dll image:
//!   - the four-part file version (used as the INI section name), and
//!   - the CodeView entry in the debug directory, which names the matching PDB
//!     and its GUID+age (used to fetch symbols from the symbol server).
//!
//! This is ordinary read-only inspection of a PE file, the same data a
//! debugger reads to locate symbols.

use anyhow::{anyhow, Context, Result};
use object::read::pe::PeFile64;
use object::LittleEndian as LE;

/// Identity of a termsrv.dll image.
#[derive(Debug, Clone)]
pub struct ImageId {
    /// e.g. "10.0.26100.9818" - the INI section name.
    pub file_version: String,
    pub machine_is_x64: bool,
    /// CodeView reference, if the image carries one (it normally does).
    pub pdb: Option<PdbRef>,
}

/// The CodeView (RSDS) reference that ties an image to its PDB on the
/// symbol server.
#[derive(Debug, Clone)]
pub struct PdbRef {
    /// PDB file name, e.g. "termsrv.pdb".
    pub name: String,
    /// GUID + age, formatted as the symbol server expects, e.g.
    /// "7768F6CC2D688C3A1381D512BCF278301".
    pub signature: String,
}

/// Parse a termsrv.dll on disk and extract its identity.
pub fn read_image(bytes: &[u8]) -> Result<ImageId> {
    let pe = PeFile64::parse(bytes).context("not a 64-bit PE image")?;

    let file_version = read_file_version(&pe, bytes)
        .context("could not read file version from the version resource")?;

    let pdb = read_codeview(&pe, bytes)?;

    Ok(ImageId {
        file_version,
        machine_is_x64: true, // PeFile64 parse succeeded
        pdb,
    })
}

/// Read the four-part FileVersion from the VS_FIXEDFILEINFO in the version
/// resource. The dwFileVersionMS/LS words give Major.Minor.Release.Build.
fn read_file_version(pe: &PeFile64, data: &[u8]) -> Result<String> {
    // VS_FIXEDFILEINFO begins with the signature 0xFEEF04BD. We scan the
    // resource directory's data for it rather than walking the full version
    // resource tree, which is enough for a single well-formed system DLL.
    let sig = 0xFEEF04BDu32.to_le_bytes();
    let rsrc = pe
        .section_table()
        .iter()
        .find(|s| &s.name == b".rsrc\0\0\0")
        .ok_or_else(|| anyhow!("no .rsrc section"))?;
    let off = rsrc.pointer_to_raw_data.get(LE) as usize;
    let size = rsrc.size_of_raw_data.get(LE) as usize;
    let end = off.checked_add(size).ok_or_else(|| anyhow!("bad .rsrc bounds"))?;
    let blob = data.get(off..end).ok_or_else(|| anyhow!(".rsrc out of range"))?;

    let pos = find(blob, &sig).ok_or_else(|| anyhow!("VS_FIXEDFILEINFO not found"))?;
    // Layout after the signature: dwStrucVersion(4), dwFileVersionMS(4),
    // dwFileVersionLS(4).
    let ms = read_u32(blob, pos + 8)?;
    let ls = read_u32(blob, pos + 12)?;
    let major = ms >> 16;
    let minor = ms & 0xFFFF;
    let release = ls >> 16;
    let build = ls & 0xFFFF;
    Ok(format!("{major}.{minor}.{release}.{build}"))
}

/// Read the CodeView (RSDS) record from the debug directory.
fn read_codeview(pe: &PeFile64, data: &[u8]) -> Result<Option<PdbRef>> {
    let dir = match pe
        .data_directories()
        .get(object::pe::IMAGE_DIRECTORY_ENTRY_DEBUG)
    {
        Some(d) => d,
        None => return Ok(None),
    };
    // Each IMAGE_DEBUG_DIRECTORY is 28 bytes. Find the CODEVIEW (type 2) one.
    let rva = dir.virtual_address.get(LE);
    let size = dir.size.get(LE) as usize;
    let base = rva_to_offset(pe, rva).ok_or_else(|| anyhow!("debug dir RVA unmapped"))?;
    let count = size / 28;
    for i in 0..count {
        let e = base + i * 28;
        let typ = read_u32(data, e + 12)?;
        if typ != 2 {
            continue; // not CODEVIEW
        }
        let cv_off = read_u32(data, e + 24)? as usize; // PointerToRawData
        return Ok(parse_rsds(data, cv_off));
    }
    Ok(None)
}

/// Parse an RSDS CodeView record: "RSDS" + GUID(16) + age(4) + name(utf8,0).
fn parse_rsds(data: &[u8], off: usize) -> Option<PdbRef> {
    let rec = data.get(off..)?;
    if rec.get(0..4)? != b"RSDS" {
        return None;
    }
    let guid = rec.get(4..20)?;
    let age = u32::from_le_bytes(rec.get(20..24)?.try_into().ok()?);
    let name_bytes = &rec[24..];
    let nul = name_bytes.iter().position(|&b| b == 0)?;
    let name = String::from_utf8_lossy(&name_bytes[..nul]).into_owned();

    // GUID on the symbol server is printed with Data1..3 byte-swapped to
    // big-endian, Data4 as-is, then the age appended in hex (uppercase).
    let d1 = u32::from_le_bytes(guid[0..4].try_into().ok()?);
    let d2 = u16::from_le_bytes(guid[4..6].try_into().ok()?);
    let d3 = u16::from_le_bytes(guid[6..8].try_into().ok()?);
    let mut sig = format!("{d1:08X}{d2:04X}{d3:04X}");
    for b in &guid[8..16] {
        sig.push_str(&format!("{b:02X}"));
    }
    sig.push_str(&format!("{age:X}"));
    Some(PdbRef { name, signature: sig })
}

// --- small helpers ---------------------------------------------------------

pub fn rva_to_offset(pe: &PeFile64, rva: u32) -> Option<usize> {
    for s in pe.section_table().iter() {
        let va = s.virtual_address.get(LE);
        let vsz = s.virtual_size.get(LE);
        if rva >= va && rva < va + vsz {
            let delta = rva - va;
            return Some((s.pointer_to_raw_data.get(LE) + delta) as usize);
        }
    }
    None
}

fn read_u32(data: &[u8], off: usize) -> Result<u32> {
    let b = data.get(off..off + 4).ok_or_else(|| anyhow!("read past end"))?;
    Ok(u32::from_le_bytes(b.try_into().unwrap()))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
