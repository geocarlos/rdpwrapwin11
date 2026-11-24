//! Registry reads/writes for TermService configuration. All under HKLM; the
//! 64-bit view is used (this tool is x64-only).

use std::io;
use winreg::enums::*;
use winreg::RegKey;

const TS_PARAMS: &str = r"SYSTEM\CurrentControlSet\Services\TermService\Parameters";
const TS_SERVICE: &str = r"SYSTEM\CurrentControlSet\Services\TermService";
const TS_CONTROL: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server";
const WINLOGON: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
const LICENSING_CORE: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server\Licensing Core";

fn hklm() -> RegKey {
    RegKey::predef(HKEY_LOCAL_MACHINE)
}

/// Raw `ImagePath` of the TermService (reveals svchost hosting). Read-only.
pub fn termservice_image_path() -> io::Result<String> {
    hklm()
        .open_subkey_with_flags(TS_SERVICE, KEY_READ | KEY_WOW64_64KEY)?
        .get_value("ImagePath")
}

/// Current `ServiceDll` (the wrapper is installed iff this points at rdpwrap.dll).
pub fn service_dll() -> io::Result<String> {
    hklm()
        .open_subkey_with_flags(TS_PARAMS, KEY_READ | KEY_WOW64_64KEY)?
        .get_value("ServiceDll")
}

/// Point `ServiceDll` (REG_EXPAND_SZ) at `path`.
pub fn set_service_dll(path: &str) -> io::Result<()> {
    let key = hklm().open_subkey_with_flags(TS_PARAMS, KEY_SET_VALUE | KEY_WOW64_64KEY)?;
    set_expand_sz(&key, "ServiceDll", path)
}

/// Restore `ServiceDll` to the stock termsrv.dll.
pub fn reset_service_dll() -> io::Result<()> {
    set_service_dll(r"%SystemRoot%\System32\termsrv.dll")
}

/// Apply (enable=true) or revert the Terminal Server policy registry so RDP is
/// allowed and concurrent sessions are permitted.
pub fn configure_terminal_server(enable: bool) -> io::Result<()> {
    // fDenyTSConnections = 0 to allow, 1 to deny.
    let ctrl = hklm().open_subkey_with_flags(TS_CONTROL, KEY_SET_VALUE | KEY_WOW64_64KEY)?;
    ctrl.set_value("fDenyTSConnections", &(if enable { 0u32 } else { 1u32 }))?;

    if enable {
        let (lic, _) = hklm().create_subkey_with_flags(LICENSING_CORE, KEY_SET_VALUE | KEY_WOW64_64KEY)?;
        lic.set_value("EnableConcurrentSessions", &1u32)?;

        let wl = hklm().open_subkey_with_flags(WINLOGON, KEY_SET_VALUE | KEY_WOW64_64KEY)?;
        wl.set_value("AllowMultipleTSSessions", &1u32)?;
    }
    Ok(())
}

/// winreg writes REG_SZ by default; ServiceDll must be REG_EXPAND_SZ so
/// %SystemRoot% expands. Build the value explicitly.
fn set_expand_sz(key: &RegKey, name: &str, value: &str) -> io::Result<()> {
    use winreg::{RegValue};
    let mut bytes: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
    bytes.extend_from_slice(&[0, 0]); // UTF-16 NUL terminator
    key.set_raw_value(
        name,
        &RegValue {
            vtype: REG_EXPAND_SZ,
            bytes,
        },
    )
}
