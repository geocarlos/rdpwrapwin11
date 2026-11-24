//! Service Control Manager operations for TermService: query state, restart
//! (stopping and restarting active dependents too). No process is ever killed;
//! if a graceful restart fails, the caller tells the user to reboot.

use std::thread::sleep;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_MORE_DATA};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, EnumDependentServicesW,
    OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, StartServiceW, ENUM_SERVICE_STATUSW,
    SC_HANDLE, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_ACTIVE, SERVICE_CONTROL_STOP,
    SERVICE_NO_CHANGE, SERVICE_QUERY_STATUS, SERVICE_START, SERVICE_STATUS, SERVICE_STATUS_PROCESS,
    SERVICE_STOP, SERVICE_CHANGE_CONFIG, SERVICE_ENUMERATE_DEPENDENTS, SERVICE_AUTO_START,
};

const TERM_SERVICE: &str = "TermService";

pub const STOPPED: u32 = 1;
pub const RUNNING: u32 = 4;

struct Scm(SC_HANDLE);
impl Drop for Scm {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}
struct Svc(SC_HANDLE);
impl Drop for Svc {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_scm() -> Result<Scm, String> {
    let h = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
    if h.is_null() {
        return Err(format!("OpenSCManager failed (error {})", unsafe { GetLastError() }));
    }
    Ok(Scm(h))
}

fn open_service(scm: &Scm, name: &str, access: u32) -> Result<Svc, String> {
    let h = unsafe { OpenServiceW(scm.0, wide(name).as_ptr(), access) };
    if h.is_null() {
        return Err(format!("OpenService({name}) failed (error {})", unsafe { GetLastError() }));
    }
    Ok(Svc(h))
}

fn query(svc: &Svc) -> Result<SERVICE_STATUS_PROCESS, String> {
    unsafe {
        let mut st: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut needed = 0u32;
        let ok = QueryServiceStatusEx(
            svc.0,
            SC_STATUS_PROCESS_INFO,
            &mut st as *mut _ as *mut u8,
            std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        );
        if ok == 0 {
            return Err(format!("QueryServiceStatusEx failed (error {})", GetLastError()));
        }
        Ok(st)
    }
}

/// (current state, pid) for TermService; state is 0 if it cannot be opened.
pub fn termservice_state() -> (u32, u32) {
    let Ok(scm) = open_scm() else { return (0, 0) };
    let Ok(svc) = open_service(&scm, TERM_SERVICE, SERVICE_QUERY_STATUS) else {
        return (0, 0);
    };
    match query(&svc) {
        Ok(st) => (st.dwCurrentState, st.dwProcessId),
        Err(_) => (0, 0),
    }
}

pub fn state_name(state: u32) -> &'static str {
    match state {
        1 => "stopped",
        2 => "start-pending",
        3 => "stop-pending",
        4 => "running",
        5 => "continue-pending",
        6 => "pause-pending",
        7 => "paused",
        _ => "unknown",
    }
}

fn wait_for(svc: &Svc, target: u32, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        match query(svc) {
            Ok(st) if st.dwCurrentState == target => return true,
            _ => {}
        }
        if start.elapsed() > timeout {
            return false;
        }
        sleep(Duration::from_millis(300));
    }
}

/// Names of active services that depend on TermService.
fn active_dependents(svc: &Svc) -> Vec<String> {
    unsafe {
        let mut needed = 0u32;
        let mut count = 0u32;
        // First call to size the buffer.
        EnumDependentServicesW(svc.0, SERVICE_ACTIVE, std::ptr::null_mut(), 0, &mut needed, &mut count);
        if needed == 0 || GetLastError() != ERROR_MORE_DATA {
            return Vec::new();
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = EnumDependentServicesW(
            svc.0,
            SERVICE_ACTIVE,
            buf.as_mut_ptr() as *mut ENUM_SERVICE_STATUSW,
            needed,
            &mut needed,
            &mut count,
        );
        if ok == 0 {
            return Vec::new();
        }
        let entries = buf.as_ptr() as *const ENUM_SERVICE_STATUSW;
        let mut names = Vec::new();
        for i in 0..count as isize {
            let e = &*entries.offset(i);
            if !e.lpServiceName.is_null() {
                names.push(wstr_to_string(e.lpServiceName));
            }
        }
        names
    }
}

unsafe fn wstr_to_string(p: *const u16) -> String {
    let mut len = 0;
    while *p.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

fn stop_one(scm: &Scm, name: &str) -> Result<(), String> {
    let svc = open_service(scm, name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    if query(&svc)?.dwCurrentState == STOPPED {
        return Ok(());
    }
    let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) } == 0 {
        return Err(format!("stop {name} failed (error {})", unsafe { GetLastError() }));
    }
    if !wait_for(&svc, STOPPED, Duration::from_secs(30)) {
        return Err(format!("{name} did not stop in time"));
    }
    Ok(())
}

fn start_one(scm: &Scm, name: &str) -> Result<(), String> {
    let svc = open_service(scm, name, SERVICE_START | SERVICE_QUERY_STATUS)?;
    if query(&svc)?.dwCurrentState == RUNNING {
        return Ok(());
    }
    if unsafe { StartServiceW(svc.0, 0, std::ptr::null()) } == 0 {
        return Err(format!("start {name} failed (error {})", unsafe { GetLastError() }));
    }
    if !wait_for(&svc, RUNNING, Duration::from_secs(30)) {
        return Err(format!("{name} did not start in time"));
    }
    Ok(())
}

/// Ensure TermService is set to auto-start.
pub fn set_autostart() -> Result<(), String> {
    let scm = open_scm()?;
    let svc = open_service(&scm, TERM_SERVICE, SERVICE_CHANGE_CONFIG)?;
    let ok = unsafe {
        ChangeServiceConfigW(
            svc.0,
            SERVICE_NO_CHANGE,
            SERVICE_AUTO_START,
            SERVICE_NO_CHANGE,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        return Err(format!("ChangeServiceConfig failed (error {})", unsafe { GetLastError() }));
    }
    Ok(())
}

/// Gracefully restart TermService: stop its active dependents, stop it, start
/// it, then restart those dependents. Returns Ok only if TermService is running
/// again at the end.
pub fn restart_termservice() -> Result<(), String> {
    let scm = open_scm()?;
    let svc = open_service(
        &scm,
        TERM_SERVICE,
        SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS | SERVICE_ENUMERATE_DEPENDENTS,
    )?;

    let deps = active_dependents(&svc);
    for d in &deps {
        stop_one(&scm, d)?;
    }
    // Stop TermService itself (now that dependents are down).
    if query(&svc)?.dwCurrentState != STOPPED {
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        if unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) } == 0 {
            return Err(format!("stop TermService failed (error {})", unsafe { GetLastError() }));
        }
        if !wait_for(&svc, STOPPED, Duration::from_secs(30)) {
            return Err("TermService did not stop in time".into());
        }
    }
    // Start it back up.
    start_one(&scm, TERM_SERVICE)?;
    // Restart the dependents we stopped.
    for d in &deps {
        let _ = start_one(&scm, d);
    }
    Ok(())
}
