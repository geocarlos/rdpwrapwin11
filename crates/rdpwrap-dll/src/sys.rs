//! Thin, read-mostly Win32 helpers used by the hook: module version/path,
//! guarded self-memory writes, and the thread freeze/resume around patching.

use crate::log;
use windows_sys::Win32::Foundation::{CloseHandle, FALSE, HMODULE, MAX_PATH};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::LibraryLoader::{
    FindResourceW, GetModuleFileNameW, GetModuleHandleExW, LoadResource, LockResource,
    SizeofResource, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows_sys::Win32::System::Memory::{
    VirtualProtect, PAGE_EXECUTE_READWRITE, PAGE_PROTECTION_FLAGS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread,
    THREAD_SUSPEND_RESUME,
};

/// A four-part file version, e.g. 10.0.26100.9818.
#[derive(Clone, Copy, Default)]
pub struct FileVersion {
    pub major: u16,
    pub minor: u16,
    pub release: u16,
    pub build: u16,
}

impl FileVersion {
    /// INI section name for this build.
    pub fn section(&self) -> String {
        format!("{}.{}.{}.{}", self.major, self.minor, self.release, self.build)
    }
}

/// Read the four-part FileVersion from a loaded module's version resource by
/// scanning the resource for the VS_FIXEDFILEINFO signature (0xFEEF04BD) and
/// reading dwFileVersionMS/LS. Same data a debugger reads; no file is modified.
pub fn module_file_version(module: HMODULE) -> Option<FileVersion> {
    // MAKEINTRESOURCE: these are resource *ids*, passed where the API accepts
    // either an id (low word) or a string pointer, not dereferenceable pointers.
    let rt_version: *const u16 = std::ptr::without_provenance(16);
    let vs_version_info: *const u16 = std::ptr::without_provenance(1);
    unsafe {
        let res = FindResourceW(module, vs_version_info, rt_version);
        if res.is_null() {
            return None;
        }
        let size = SizeofResource(module, res) as usize;
        let hglobal = LoadResource(module, res);
        if hglobal.is_null() || size < 16 {
            return None;
        }
        let ptr = LockResource(hglobal) as *const u8;
        if ptr.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr, size);
        let sig = 0xFEEF04BDu32.to_le_bytes();
        let pos = bytes.windows(4).position(|w| w == sig)?;
        let ms = u32::from_le_bytes(bytes.get(pos + 8..pos + 12)?.try_into().ok()?);
        let ls = u32::from_le_bytes(bytes.get(pos + 12..pos + 16)?.try_into().ok()?);
        Some(FileVersion {
            major: (ms >> 16) as u16,
            minor: (ms & 0xFFFF) as u16,
            release: (ls >> 16) as u16,
            build: (ls & 0xFFFF) as u16,
        })
    }
}

/// Full path of the module that contains `addr` (used to find our own DLL so we
/// can locate rdpwrap.ini beside it).
pub fn module_path_containing(addr: *const core::ffi::c_void) -> Option<String> {
    unsafe {
        let mut module: HMODULE = std::ptr::null_mut();
        let ok = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            addr as *const u16,
            &mut module,
        );
        if ok == 0 {
            return None;
        }
        let mut buf = [0u16; MAX_PATH as usize];
        let n = GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32);
        if n == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// Image code-section bounds: (base, size_of_code). Base is the load address;
/// size comes from the Optional Header's SizeOfCode. Used for the upper-bound
/// check so a patch can never land outside the module's code.
pub fn code_section(module: HMODULE) -> Option<(usize, usize)> {
    if module.is_null() {
        return None;
    }
    unsafe {
        let base = module as usize;
        let dos = base as *const u8;
        // e_lfanew at offset 0x3C
        let e_lfanew = u32::from_le_bytes(
            std::slice::from_raw_parts(dos.add(0x3C), 4).try_into().ok()?,
        ) as usize;
        // PE sig(4) + FILE_HEADER(20); OPTIONAL_HEADER64 starts at +24.
        // SizeOfCode is at OPTIONAL_HEADER offset 0x04.
        let opt = base + e_lfanew + 24;
        let size_of_code = u32::from_le_bytes(
            std::slice::from_raw_parts((opt + 4) as *const u8, 4).try_into().ok()?,
        ) as usize;
        Some((base, size_of_code))
    }
}

/// Read `len` bytes from our own address space.
pub fn read_bytes(addr: usize, len: usize) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts(addr as *const u8, len).to_vec() }
}

/// Write `bytes` at `addr` in our own process, toggling page protection to
/// writable+executable and restoring it afterwards. Returns false on failure.
pub fn write_bytes(addr: usize, bytes: &[u8]) -> bool {
    unsafe {
        let mut old: PAGE_PROTECTION_FLAGS = 0;
        if VirtualProtect(addr as *mut _, bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
        let mut tmp: PAGE_PROTECTION_FLAGS = 0;
        VirtualProtect(addr as *mut _, bytes.len(), old, &mut tmp);
        true
    }
}

/// Suspend (freeze=true) or resume every other thread in this process while
/// patching, so no worker runs half-patched code. The original used
/// INVALID_HANDLE_VALUE to test OpenThread; OpenThread actually returns NULL on
/// failure, which this checks correctly.
pub fn set_other_threads(freeze: bool) {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap.is_null() || snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            log::line("Warning: thread snapshot failed; patching without freeze");
            return;
        }
        let me_t = GetCurrentThreadId();
        let me_p = GetCurrentProcessId();
        let mut te: THREADENTRY32 = std::mem::zeroed();
        te.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        if Thread32First(snap, &mut te) != 0 {
            loop {
                if te.th32OwnerProcessID == me_p && te.th32ThreadID != me_t {
                    let h = OpenThread(THREAD_SUSPEND_RESUME, FALSE, te.th32ThreadID);
                    if !h.is_null() {
                        if freeze {
                            SuspendThread(h);
                        } else {
                            ResumeThread(h);
                        }
                        CloseHandle(h);
                    }
                }
                te.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
                if Thread32Next(snap, &mut te) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
}
