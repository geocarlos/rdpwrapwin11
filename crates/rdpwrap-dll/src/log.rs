//! Opt-in append log, controlled by `[Main] LogFile` in rdpwrap.ini.
//!
//! Unlike the original (whose default `\rdpwrap.txt` wrote to the root of the
//! system drive), logging is OFF unless a path is configured. The log path is
//! set once, during Hook(), before any worker threads are resumed.

use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, SetFilePointer, WriteFile, FILE_APPEND_DATA, FILE_ATTRIBUTE_NORMAL,
    FILE_END, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_ALWAYS,
};

static LOG_PATH: OnceLock<Option<Vec<u16>>> = OnceLock::new();

/// Record the configured log file (UTF-16, NUL-terminated) or `None` to disable.
pub fn set_path(path: Option<&str>) {
    let wide = path.map(|p| p.encode_utf16().chain(std::iter::once(0)).collect());
    let _ = LOG_PATH.set(wide);
}

/// Append one line. No-op when logging is disabled or not yet configured.
pub fn write(text: &str) {
    let Some(Some(path)) = LOG_PATH.get() else {
        return;
    };
    unsafe {
        let h = CreateFileW(
            path.as_ptr(),
            FILE_APPEND_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return;
        }
        SetFilePointer(h, 0, std::ptr::null_mut(), FILE_END);
        let bytes = text.as_bytes();
        let mut written = 0u32;
        WriteFile(h, bytes.as_ptr(), bytes.len() as u32, &mut written, std::ptr::null_mut());
        CloseHandle(h);
    }
}

/// Append a line with a trailing CRLF.
pub fn line(text: &str) {
    let mut s = String::with_capacity(text.len() + 2);
    s.push_str(text);
    s.push_str("\r\n");
    write(&s);
}
