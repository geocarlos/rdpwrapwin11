//! The INI-driven interventions, applied to the loaded termsrv.dll image.
//!
//! Two kinds: in-place byte patches (DefPolicy / SingleUser / LocalOnly) and
//! the CSLQuery::Initialize function hook. Every write is bounds-checked
//! (offset must be non-zero and the whole patch must fit inside the module's
//! code section) and, when the INI supplies a `*Orig.x64` value, verified
//! against the bytes actually present before anything is written. A mismatch
//! means the build is not the one these offsets were derived for, so the patch
//! is skipped rather than risk crashing TermService.

use crate::ini::Ini;
use crate::{log, sys};
use std::sync::OnceLock;

/// State captured when the SLInit hook is installed, so the callback can call
/// the original and then re-apply the hook.
struct SlinitHook {
    addr: usize,
    orig: [u8; FARJMP_LEN],
    stub: [u8; FARJMP_LEN],
    /// (absolute address, value) for each licensing global to override.
    globals: Vec<(usize, u32)>,
}

static SLINIT: OnceLock<SlinitHook> = OnceLock::new();

/// x64 absolute jump: `mov rax, imm64; push rax; ret` (12 bytes).
const FARJMP_LEN: usize = 12;
fn farjmp(target: usize) -> [u8; FARJMP_LEN] {
    let mut b = [0u8; FARJMP_LEN];
    b[0] = 0x48; // REX.W
    b[1] = 0xB8; // mov rax, imm64
    b[2..10].copy_from_slice(&(target as u64).to_le_bytes());
    b[10] = 0x50; // push rax
    b[11] = 0xC3; // ret
    b
}

/// Apply every enabled intervention described by the `[section]` INI block.
/// `base` is the termsrv.dll load address; `code_size` bounds valid offsets.
pub fn apply(ini: &Ini, section: &str, base: usize, code_size: usize) {
    byte_patch(ini, section, base, code_size, "CEnforcementCore::GetInstanceOfTSLicense",
        "LocalOnlyPatch.x64", "LocalOnlyOffset.x64", "LocalOnlyCode.x64", "LocalOnlyOrig.x64");
    byte_patch(ini, section, base, code_size, "CSessionArbitrationHelper::IsSingleSessionPerUserEnabled",
        "SingleUserPatch.x64", "SingleUserOffset.x64", "SingleUserCode.x64", "SingleUserOrig.x64");
    byte_patch(ini, section, base, code_size, "CDefPolicy::Query",
        "DefPolicyPatch.x64", "DefPolicyOffset.x64", "DefPolicyCode.x64", "DefPolicyOrig.x64");
    slinit_hook(ini, section, base, code_size);
}

/// True iff `[off, off+len)` lies strictly inside the code section and off != 0.
fn in_code(off: usize, len: usize, code_size: usize) -> bool {
    off != 0 && len != 0 && off.checked_add(len).is_some_and(|end| end <= code_size)
}

#[allow(clippy::too_many_arguments)]
fn byte_patch(
    ini: &Ini, section: &str, base: usize, code_size: usize, human: &str,
    enable_key: &str, offset_key: &str, code_key: &str, orig_key: &str,
) {
    if ini.get_bool(section, enable_key) != Some(true) {
        return;
    }
    let Some(off) = ini.get_hex(section, offset_key).map(|v| v as usize) else {
        log::line(&format!("Patch {human}: missing {offset_key}; skipped"));
        return;
    };
    let Some(code_name) = ini.get_str(section, code_key) else {
        log::line(&format!("Patch {human}: missing {code_key}; skipped"));
        return;
    };
    let Some(patch) = ini.get_bytes("PatchCodes", code_name) else {
        log::line(&format!("Patch {human}: PatchCodes[{code_name}] not found; skipped"));
        return;
    };
    // The region we must verify/guard is at least the patch length, but if an
    // explicit original is given we verify exactly its length.
    let guard = ini.get_bytes(section, orig_key);
    let check_len = guard.as_ref().map_or(patch.len(), |g| g.len().max(patch.len()));
    if !in_code(off, check_len, code_size) {
        log::line(&format!(
            "Patch {human}: offset {off:#X} out of code bounds (size {code_size:#X}); REFUSED"
        ));
        return;
    }
    let addr = base + off;
    match guard {
        Some(expected) => {
            let actual = sys::read_bytes(addr, expected.len());
            if actual != expected {
                log::line(&format!(
                    "Patch {human}: original bytes at {off:#X} do not match INI guard; REFUSED \
                     (expected {}, found {})",
                    hex(&expected), hex(&actual)
                ));
                return;
            }
        }
        None => log::line(&format!(
            "Patch {human}: no {orig_key} guard in INI; applying without original-byte check"
        )),
    }
    if sys::write_bytes(addr, &patch) {
        log::line(&format!("Patch {human}: wrote {} at {off:#X}", hex(&patch)));
    } else {
        log::line(&format!("Patch {human}: VirtualProtect/write failed at {off:#X}"));
    }
}

fn slinit_hook(ini: &Ini, section: &str, base: usize, code_size: usize) {
    if ini.get_bool(section, "SLInitHook.x64") != Some(true) {
        return;
    }
    // We only provide one replacement function; honour the INI's declared name
    // but fall back to ours (the C++ had the same single implementation).
    if let Some(name) = ini.get_str(section, "SLInitFunc.x64") {
        if name != "New_CSLQuery_Initialize" {
            log::line(&format!(
                "SLInit: unknown SLInitFunc '{name}', using New_CSLQuery_Initialize"
            ));
        }
    }
    let Some(off) = ini.get_hex(section, "SLInitOffset.x64").map(|v| v as usize) else {
        log::line("SLInit: missing SLInitOffset.x64; skipped");
        return;
    };
    if !in_code(off, FARJMP_LEN, code_size) {
        log::line(&format!("SLInit: offset {off:#X} out of code bounds; REFUSED"));
        return;
    }
    let addr = base + off;

    // Precompute the licensing globals to override from [<section>-SLInit] RVAs
    // and the [SLInit] default values.
    let slinit_sect = format!("{section}-SLInit");
    let defaults: &[(&str, u32)] = &[
        ("bServerSku", 1), ("bRemoteConnAllowed", 1), ("bFUSEnabled", 1),
        ("bAppServerAllowed", 1), ("bMultimonAllowed", 1), ("lMaxUserSessions", 0),
        ("ulMaxDebugSessions", 0), ("bInitialized", 1),
    ];
    // Licensing globals live in .data, past the code section, so code_size is
    // not a valid bound for them; just reject a zero/absent RVA.
    let mut globals = Vec::new();
    for (name, default) in defaults {
        if let Some(rva) = ini.get_hex(&slinit_sect, &format!("{name}.x64")).map(|v| v as usize) {
            if rva == 0 {
                continue;
            }
            let val = ini.get_hex("SLInit", name).unwrap_or(*default);
            globals.push((base + rva, val));
        }
    }

    let orig: [u8; FARJMP_LEN] = match sys::read_bytes(addr, FARJMP_LEN).try_into() {
        Ok(a) => a,
        Err(_) => {
            log::line("SLInit: could not read original prologue; skipped");
            return;
        }
    };
    // Optional prologue guard: refuse to hook if the bytes don't match the
    // build these offsets were derived for.
    if let Some(expected) = ini.get_bytes(section, "SLInitOrig.x64") {
        let n = expected.len().min(FARJMP_LEN);
        if orig[..n] != expected[..n] {
            log::line(&format!(
                "SLInit: prologue at {off:#X} does not match INI guard; REFUSED \
                 (expected {}, found {})",
                hex(&expected), hex(&orig[..n])
            ));
            return;
        }
    } else {
        log::line("SLInit: no SLInitOrig.x64 guard in INI; hooking without prologue check");
    }
    let stub = farjmp(new_cslquery_initialize as *const () as usize);
    if SLINIT.set(SlinitHook { addr, orig, stub, globals }).is_err() {
        log::line("SLInit: already installed");
        return;
    }
    if sys::write_bytes(addr, &stub) {
        log::line(&format!("SLInit: hooked CSLQuery::Initialize at {off:#X}"));
    } else {
        log::line(&format!("SLInit: failed to write hook at {off:#X}"));
    }
}

/// Replacement for termsrv!CSLQuery::Initialize. Calls the real initializer
/// (un-hook, call, re-hook) so the genuine licensing logic still runs, then
/// overrides the configured globals. This is the call-original-then-override
/// behaviour; the original wrapper replaced the function wholesale.
unsafe extern "system" fn new_cslquery_initialize() -> i32 {
    let Some(hook) = SLINIT.get() else {
        return 0; // S_OK
    };
    log::line(">>> CSLQuery::Initialize");

    // Temporarily restore the original prologue and call through.
    sys::write_bytes(hook.addr, &hook.orig);
    let real: extern "system" fn() -> i32 = core::mem::transmute(hook.addr);
    let result = real();
    // Re-install the hook for any subsequent calls.
    sys::write_bytes(hook.addr, &hook.stub);

    // Override the licensing-state globals the real initializer just computed.
    for (ptr, val) in &hook.globals {
        sys::write_bytes(*ptr, &val.to_le_bytes());
        log::line(&format!("SLInit [{ptr:#X}] = {val}"));
    }
    log::line("<<< CSLQuery::Initialize");
    result
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}
