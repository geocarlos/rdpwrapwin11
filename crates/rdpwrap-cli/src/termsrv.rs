//! Read the installed termsrv.dll's identity: file version and whether an INI
//! section exists for it. Read-only.

use std::path::Path;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    FindResourceW, LoadLibraryExW, LoadResource, LockResource, SizeofResource,
    LOAD_LIBRARY_AS_DATAFILE,
};

/// Four-part file version string (e.g. "10.0.26100.9818"), read from a DLL's
/// version resource without executing it.
pub fn file_version(path: &str) -> Option<String> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let module: HMODULE = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_AS_DATAFILE);
        if module.is_null() {
            return None;
        }
        let v = read_version(module);
        FreeLibrary(module);
        v
    }
}

unsafe fn read_version(module: HMODULE) -> Option<String> {
    let rt_version: *const u16 = std::ptr::without_provenance(16); // RT_VERSION
    let vs_info: *const u16 = std::ptr::without_provenance(1); // VS_VERSION_INFO
    let res = FindResourceW(module, vs_info, rt_version);
    if res.is_null() {
        return None;
    }
    let size = SizeofResource(module, res) as usize;
    let hg = LoadResource(module, res);
    if hg.is_null() || size < 16 {
        return None;
    }
    let ptr = LockResource(hg) as *const u8;
    if ptr.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(ptr, size);
    let sig = 0xFEEF04BDu32.to_le_bytes();
    let pos = bytes.windows(4).position(|w| w == sig)?;
    let ms = u32::from_le_bytes(bytes.get(pos + 8..pos + 12)?.try_into().ok()?);
    let ls = u32::from_le_bytes(bytes.get(pos + 12..pos + 16)?.try_into().ok()?);
    Some(format!(
        "{}.{}.{}.{}",
        ms >> 16,
        ms & 0xFFFF,
        ls >> 16,
        ls & 0xFFFF
    ))
}

/// Does `ini_path` contain a `[version]` section? Cheap textual check; the
/// wrapper does the authoritative parse at load time.
pub fn ini_has_section(ini_path: &Path, version: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(ini_path) else {
        return false;
    };
    let needle = format!("[{version}]");
    text.lines().any(|l| l.trim().eq_ignore_ascii_case(&needle))
}
