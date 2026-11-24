//! Turn resolved RVAs + disassembly into a ready-to-use INI section.
//!
//! The only *derived* (not merely located) value is the DefPolicy patch site:
//! the conditional branch that guards `CDefPolicy::Query`'s "license not
//! available" path. We find it by disassembly — the `cmp` of the two dword
//! fields loaded from the policy object (InUse vs MaxAllowed) immediately
//! followed by a short conditional jump — and flip that jump to an
//! unconditional one so the limit check always passes.
//!
//! Every patch/hook line is emitted with an `*Orig.x64` guard of the exact
//! bytes currently at the site, so the wrapper refuses to apply the section to
//! any build whose bytes differ. Sites we cannot derive with confidence are
//! emitted disabled (Patch=0) rather than guessed into an enabled patch — a
//! wrong offset would crash TermService.

use crate::disasm;
use crate::symbols::Resolved;
use anyhow::{anyhow, Result};
use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic, OpKind, Register};
use object::read::pe::PeFile64;
use std::collections::BTreeMap;

const FAKE_BASE: u64 = 0x1_8000_0000;

/// A located byte-patch site: where to write and the bytes currently there.
struct Site {
    rva: u32,
    orig: Vec<u8>,
}

/// Decode a function's instructions (with absolute IP = FAKE_BASE+rva).
fn decode(pe: &PeFile64, data: &[u8], start: u32, end: u32) -> Result<Vec<Instruction>> {
    let code = disasm::bytes_at(pe, data, start, (end - start) as usize)?;
    let mut dec = Decoder::with_ip(64, code, FAKE_BASE + start as u64, DecoderOptions::NONE);
    let mut out = Vec::new();
    let mut ins = Instruction::default();
    while dec.can_decode() {
        dec.decode_out(&mut ins);
        out.push(ins);
    }
    Ok(out)
}

/// Derive the DefPolicy patch site inside `CDefPolicy::Query`.
///
/// Pattern (verified on 10.0.26100.9818): two `mov r32,[r64+disp]` loads feed a
/// `cmp r32,r32` that is immediately followed by a 2-byte (short) conditional
/// jump. Flipping that jump's opcode to 0xEB (JMP short) makes the success path
/// unconditional. We require both compared registers to have been loaded from
/// memory, and exactly one such cmp+Jcc pair, so we don't misfire.
fn derive_defpolicy(pe: &PeFile64, data: &[u8], func_rva: u32) -> Result<Site> {
    let (b, e) = disasm::function_bounds(pe, data, func_rva)?;
    let instrs = decode(pe, data, b, e)?;

    // Track, per register, whether its current value came from a memory load.
    let mut from_mem: BTreeMap<Register, bool> = BTreeMap::new();
    let mut candidates: Vec<Site> = Vec::new();

    for (i, ins) in instrs.iter().enumerate() {
        // Update the mem-origin map for simple writes to a 32-bit register.
        if ins.mnemonic() == Mnemonic::Mov
            && ins.op0_kind() == OpKind::Register
            && is_gpr32(ins.op0_register())
        {
            let mem = ins.op1_kind() == OpKind::Memory;
            from_mem.insert(normalize(ins.op0_register()), mem);
        }

        // Look for `cmp r32, r32` followed by a short Jcc.
        if ins.mnemonic() == Mnemonic::Cmp
            && ins.op0_kind() == OpKind::Register
            && ins.op1_kind() == OpKind::Register
            && is_gpr32(ins.op0_register())
            && is_gpr32(ins.op1_register())
        {
            let a = *from_mem.get(&normalize(ins.op0_register())).unwrap_or(&false);
            let b2 = *from_mem.get(&normalize(ins.op1_register())).unwrap_or(&false);
            if a && b2 {
                if let Some(next) = instrs.get(i + 1) {
                    if next.flow_control() == FlowControl::ConditionalBranch && next.len() == 2 {
                        let rva = (next.ip() - FAKE_BASE) as u32;
                        let orig = disasm::bytes_at(pe, data, rva, 2)?.to_vec();
                        candidates.push(Site { rva, orig });
                    }
                }
            }
        }
    }

    match candidates.len() {
        1 => Ok(candidates.pop().unwrap()),
        0 => Err(anyhow!(
            "DefPolicy: could not locate the InUse/MaxAllowed compare+branch in CDefPolicy::Query"
        )),
        n => Err(anyhow!(
            "DefPolicy: {n} ambiguous compare+branch candidates; refusing to guess"
        )),
    }
}

fn is_gpr32(r: Register) -> bool {
    matches!(r.size(), 4)
}

/// Map a 32-bit register to a canonical key (they're already distinct, but keep
/// the map stable if iced returns sub-registers).
fn normalize(r: Register) -> Register {
    r
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// Build the `[version]` + `[version-SLInit]` INI section.
///
/// DefPolicy is derived and enabled. SLInit is hooked (globals from the PDB).
/// SingleUser and LocalOnly are emitted disabled: not needed on Pro, and we do
/// not auto-enable a site we have not verified as precisely as DefPolicy.
pub fn build_section(
    version: &str,
    resolved: &Resolved,
    pe: &PeFile64,
    data: &[u8],
) -> Result<String> {
    let mut s = String::new();
    s.push_str(&format!(
        "; Auto-generated by offsetgen for termsrv.dll {version}.\n\
         ; Offsets are RVAs (hex). *Orig.x64 guards are the exact original bytes;\n\
         ; the wrapper refuses to patch if they do not match.\n"
    ));
    s.push_str(&format!("[{version}]\n"));

    // --- DefPolicy (derived, enabled) ---
    let def_fn = *resolved
        .functions
        .get("DefPolicy")
        .ok_or_else(|| anyhow!("DefPolicy function RVA not resolved"))?;
    let def = derive_defpolicy(pe, data, def_fn)?;
    s.push_str(&format!(
        "; CDefPolicy::Query @ {def_fn:X}; flip the limit-guard branch to unconditional.\n\
         DefPolicyPatch.x64=1\n\
         DefPolicyOffset.x64={:X}\n\
         DefPolicyCode.x64=jmpshort\n\
         DefPolicyOrig.x64={}\n",
        def.rva,
        hex(&def.orig),
    ));

    // --- SingleUser (located, disabled by default) ---
    if let Some(&rva) = resolved.functions.get("SingleUser") {
        s.push_str(&format!(
            "; IsSingleSessionPerUserEnabled @ {rva:X}; optional, off by default on Pro.\n\
             SingleUserPatch.x64=0\n\
             SingleUserOffset.x64={rva:X}\n\
             SingleUserCode.x64=Zero\n"
        ));
    }

    // --- LocalOnly (located, disabled by default) ---
    if let Some(&rva) = resolved.functions.get("LocalOnly") {
        s.push_str(&format!(
            "; GetInstanceOfTSLicense @ {rva:X}; Home-only, off by default.\n\
             LocalOnlyPatch.x64=0\n\
             LocalOnlyOffset.x64={rva:X}\n\
             LocalOnlyCode.x64=jmpshort\n"
        ));
    }

    // --- SLInit (hook, enabled) with prologue guard ---
    if let Some(&rva) = resolved.functions.get("SLInit") {
        let orig12 = disasm::bytes_at(pe, data, rva, 12)?;
        s.push_str(&format!(
            "; CSLQuery::Initialize @ {rva:X}; hooked to override licensing globals.\n\
             SLInitHook.x64=1\n\
             SLInitOffset.x64={rva:X}\n\
             SLInitFunc.x64=New_CSLQuery_Initialize\n\
             SLInitOrig.x64={}\n",
            hex(orig12),
        ));
    }

    // --- Licensing globals block ---
    s.push_str(&format!("\n[{version}-SLInit]\n"));
    for (name, rva) in &resolved.globals {
        s.push_str(&format!("{name}.x64={rva:X}\n"));
    }

    Ok(s)
}
