//! RDP Wrapper service DLL for Windows 11 (x64).
//!
//! Registered as TermService's `ServiceDll`. svchost calls our exported
//! `ServiceMain` / `SvchostPushServiceGlobals`; on the first such call we load
//! the real `termsrv.dll`, read its file version, look up the matching INI
//! section, apply the policy adjustments it describes, and then forward to the
//! real exports. `termsrv.dll` on disk is never modified.
//!
//! x64 only. The dead Vista/7/8 `slc.dll` SL-policy hooks from the original C++
//! are intentionally not ported — they never execute on Windows 10/11.

mod ini;
mod log;
mod patch;
mod sys;

use core::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Once;
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type ServiceMainFn = extern "system" fn(u32, *mut *mut u16);
type PushGlobalsFn = extern "system" fn(*mut c_void);

static REAL_SERVICE_MAIN: AtomicUsize = AtomicUsize::new(0);
static REAL_PUSH_GLOBALS: AtomicUsize = AtomicUsize::new(0);
static HOOK_ONCE: Once = Once::new();

/// Service entry point. Ensures the hook is installed, then forwards.
#[no_mangle]
pub extern "system" fn ServiceMain(argc: u32, argv: *mut *mut u16) {
    log::line(">>> ServiceMain");
    ensure_hooked();
    let p = REAL_SERVICE_MAIN.load(Ordering::Acquire);
    if p != 0 {
        let f: ServiceMainFn = unsafe { core::mem::transmute(p) };
        f(argc, argv);
    }
    log::line("<<< ServiceMain");
}

/// svchost's globals push. Ensures the hook is installed, then forwards.
#[no_mangle]
pub extern "system" fn SvchostPushServiceGlobals(globals: *mut c_void) {
    log::line(">>> SvchostPushServiceGlobals");
    ensure_hooked();
    let p = REAL_PUSH_GLOBALS.load(Ordering::Acquire);
    if p != 0 {
        let f: PushGlobalsFn = unsafe { core::mem::transmute(p) };
        f(globals);
    }
    log::line("<<< SvchostPushServiceGlobals");
}

fn ensure_hooked() {
    HOOK_ONCE.call_once(hook);
}

/// Load configuration, resolve the real termsrv exports, and apply the patches
/// for the running termsrv.dll build. Runs exactly once.
fn hook() {
    // Locate rdpwrap.ini beside our own DLL.
    let ini_text = match load_config_beside_self() {
        Some((path, text)) => {
            // Configure logging first (opt-in via [Main] LogFile) so the rest
            // of Hook() is logged.
            let ini = ini::Ini::parse(&text);
            log::set_path(ini.get_str("Main", "LogFile"));
            log::line(&format!("Configuration file: {path}"));
            text
        }
        None => {
            // No INI: nothing to do but forward. Logging stays disabled.
            resolve_real_exports();
            return;
        }
    };
    let ini = ini::Ini::parse(&ini_text);

    log::line("Initializing RDP Wrapper...");
    let h_termsrv = resolve_real_exports();
    if h_termsrv.is_null() {
        log::line("Error: failed to load termsrv.dll");
        return;
    }

    let Some(fv) = sys::module_file_version(h_termsrv) else {
        log::line("Error: failed to read termsrv.dll version");
        return;
    };
    let section = fv.section();
    log::line(&format!("termsrv.dll version: {section}"));

    if !ini.section_exists(&section) {
        log::line(&format!(
            "No INI section [{section}] for this build; no patch applied (unsupported build)"
        ));
        return;
    }
    let Some((base, code_size)) = sys::code_section(h_termsrv) else {
        log::line("Error: failed to read termsrv.dll code section");
        return;
    };
    log::line(&format!("termsrv base {base:#X}, code size {code_size:#X}"));

    log::line("Freezing threads...");
    sys::set_other_threads(true);
    patch::apply(&ini, &section, base, code_size);
    sys::set_other_threads(false);
    log::line("Resumed threads. Hook complete.");
}

/// Load the real termsrv.dll and cache its ServiceMain / SvchostPushServiceGlobals
/// addresses. Returns the module handle (null on failure).
fn resolve_real_exports() -> HMODULE {
    let name: Vec<u16> = "termsrv.dll".encode_utf16().chain(std::iter::once(0)).collect();
    let h = unsafe { LoadLibraryW(name.as_ptr()) };
    if h.is_null() {
        return h;
    }
    unsafe {
        if let Some(f) = GetProcAddress(h, c"ServiceMain".as_ptr().cast()) {
            REAL_SERVICE_MAIN.store(f as usize, Ordering::Release);
        }
        if let Some(f) = GetProcAddress(h, c"SvchostPushServiceGlobals".as_ptr().cast()) {
            REAL_PUSH_GLOBALS.store(f as usize, Ordering::Release);
        }
    }
    h
}

/// Read rdpwrap.ini from the directory containing this DLL.
fn load_config_beside_self() -> Option<(String, String)> {
    // Any symbol in this module works as the address to resolve.
    let dll_path = sys::module_path_containing(ServiceMain as *const c_void)?;
    let dir_end = dll_path.rfind(['\\', '/'])?;
    let ini_path = format!("{}\\rdpwrap.ini", &dll_path[..dir_end]);
    let text = std::fs::read_to_string(&ini_path).ok()?;
    Some((ini_path, text))
}
