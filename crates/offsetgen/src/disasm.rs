//! Read-only x64 disassembly of a function inside termsrv.dll.
//!
//! Used to derive the exact in-function patch site for each target (phase 1
//! step 4). Function bounds come from the image's exception directory
//! (`.pdata` RUNTIME_FUNCTION entries), so we print exactly one function's
//! primary code range. Call/branch targets and RIP-relative operands are
//! annotated with PDB names where available.

use anyhow::{anyhow, Context, Result};
use iced_x86::{
    Decoder, DecoderOptions, Formatter, FormatterOutput, FormatterTextKind, Instruction,
    IntelFormatter, OpKind,
};
use object::read::pe::PeFile64;
use object::LittleEndian as LE;
use std::collections::BTreeMap;

/// Default image base used only to make printed addresses look like a
/// debugger's (RVA + base). Patch offsets we emit are always RVAs.
const FAKE_BASE: u64 = 0x1_8000_0000;

/// Find the RUNTIME_FUNCTION (begin, end) containing `rva`.
pub fn function_bounds(pe: &PeFile64, data: &[u8], rva: u32) -> Result<(u32, u32)> {
    let dir = pe
        .data_directories()
        .get(object::pe::IMAGE_DIRECTORY_ENTRY_EXCEPTION)
        .ok_or_else(|| anyhow!("no exception directory"))?;
    let base = crate::pe::rva_to_offset(pe, dir.virtual_address.get(LE))
        .ok_or_else(|| anyhow!("exception directory unmapped"))?;
    let n = dir.size.get(LE) as usize / 12;
    for i in 0..n {
        let e = base + i * 12;
        let b = u32::from_le_bytes(data[e..e + 4].try_into()?);
        let en = u32::from_le_bytes(data[e + 4..e + 8].try_into()?);
        if rva >= b && rva < en {
            return Ok((b, en));
        }
    }
    Err(anyhow!("RVA {rva:#X} not covered by .pdata"))
}

/// Read `len` bytes at `rva` from the on-disk image.
pub fn bytes_at<'a>(pe: &PeFile64, data: &'a [u8], rva: u32, len: usize) -> Result<&'a [u8]> {
    let off = crate::pe::rva_to_offset(pe, rva).ok_or_else(|| anyhow!("RVA {rva:#X} unmapped"))?;
    data.get(off..off + len)
        .ok_or_else(|| anyhow!("RVA {rva:#X}+{len:#X} past end of file"))
}

struct Out(String);
impl FormatterOutput for Out {
    fn write(&mut self, text: &str, _kind: FormatterTextKind) {
        self.0.push_str(text);
    }
}

/// Disassemble [start, end) and print it with symbol annotations.
pub fn print(
    pe: &PeFile64,
    data: &[u8],
    start: u32,
    end: u32,
    names: &BTreeMap<u32, String>,
) -> Result<()> {
    let code = bytes_at(pe, data, start, (end - start) as usize).context("read code")?;
    let mut dec = Decoder::with_ip(64, code, FAKE_BASE + start as u64, DecoderOptions::NONE);
    let mut fmt = IntelFormatter::new();
    fmt.options_mut().set_rip_relative_addresses(true);
    fmt.options_mut().set_first_operand_char_index(8);
    let mut ins = Instruction::default();
    while dec.can_decode() {
        dec.decode_out(&mut ins);
        let rva = (ins.ip() - FAKE_BASE) as u32;
        let off = (rva - start) as usize;
        let raw = &code[off..off + ins.len()];
        let hex: String = raw.iter().map(|b| format!("{b:02X}")).collect();
        let mut out = Out(String::new());
        fmt.format(&ins, &mut out);

        let mut note = String::new();
        if let Some(t) = target_rva(&ins) {
            match names.get(&t) {
                Some(n) => note = format!("  ; {n}"),
                None => note = format!("  ; rva {t:X}"),
            }
        }
        println!("  {rva:06X} (+{off:03X})  {hex:<24} {}{note}", out.0);
    }
    Ok(())
}

/// Branch/call target or RIP-relative memory operand, as an RVA.
fn target_rva(ins: &Instruction) -> Option<u32> {
    for i in 0..ins.op_count() {
        match ins.op_kind(i) {
            OpKind::NearBranch64 => return Some((ins.near_branch64() - FAKE_BASE) as u32),
            OpKind::Memory if ins.is_ip_rel_memory_operand() => {
                return Some((ins.ip_rel_memory_address() - FAKE_BASE) as u32)
            }
            _ => {}
        }
    }
    None
}
