//! Windows service control, limited to what WireGuard tunnels need.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_MORE_DATA, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE, HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, CloseServiceHandle, ControlService, CreateServiceW, DeleteService, ENUM_SERVICE_STATUS_PROCESSW,
    EnumServicesStatusExW, OpenSCManagerW, OpenServiceW, QueryServiceObjectSecurity, QueryServiceStatusEx, SC_ENUM_PROCESS_INFO,
    SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SC_MANAGER_ENUMERATE_SERVICE, SC_STATUS_PROCESS_INFO,
    SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_SERVICE_SID_INFO, SERVICE_CONTROL_STOP, SERVICE_DEMAND_START, SERVICE_ERROR_NORMAL,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_SID_INFO, SERVICE_SID_TYPE_UNRESTRICTED, SERVICE_START, SERVICE_STATE_ALL,
    SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOPPED, SERVICE_WIN32,
    SERVICE_WIN32_OWN_PROCESS, SetServiceObjectSecurity, StartServiceW,
};
use windows::core::{Error, HSTRING, PCWSTR, PWSTR};

use super::{Res, text};

const DELETE: u32 = 0x0001_0000;
const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Stopped,
    Running,
    Changing,
}

impl Status {
    fn from_raw(state: SERVICE_STATUS_CURRENT_STATE) -> Self {
        match state {
            SERVICE_STOPPED => Self::Stopped,
            SERVICE_RUNNING => Self::Running,
            _ => Self::Changing,
        }
    }
}

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager(access: u32) -> windows::core::Result<Handle> {
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access) }.map(Handle)
}

fn open(name: &str, access: u32) -> windows::core::Result<Handle> {
    let scm = manager(SC_MANAGER_CONNECT)?;
    unsafe { OpenServiceW(scm.0, &HSTRING::from(name), access) }.map(Handle)
}

fn is(e: &Error, code: windows::Win32::Foundation::WIN32_ERROR) -> bool {
    e.code() == code.to_hresult()
}

/// Services whose name starts with `prefix`, with the prefix removed.
pub fn list(prefix: &str) -> Res<Vec<(String, Status)>> {
    let scm = manager(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE).map_err(text)?;
    // u64 keeps the buffer aligned for the structs Windows writes into it.
    let mut buf: Vec<u64> = vec![0; 8 * 1024];
    let mut resume = 0;
    let mut out = Vec::new();
    loop {
        let (mut needed, mut count) = (0, 0);
        let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8) };
        let read = unsafe {
            EnumServicesStatusExW(
                scm.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut needed,
                &mut count,
                Some(&mut resume),
                PCWSTR::null(),
            )
        };
        if let Err(e) = &read
            && !is(e, ERROR_MORE_DATA)
        {
            return Err(e.message());
        }
        let entries = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize) };
        for entry in entries {
            let name = unsafe { entry.lpServiceName.to_string() }.unwrap_or_default();
            if let Some(rest) = name.strip_prefix(prefix) {
                out.push((rest.to_owned(), Status::from_raw(entry.ServiceStatusProcess.dwCurrentState)));
            }
        }
        if read.is_ok() {
            return Ok(out);
        }
        if count == 0 {
            buf.resize(buf.len() + needed as usize / 8 + 1, 0);
        }
    }
}

pub fn exists(name: &str) -> bool {
    open(name, SERVICE_QUERY_STATUS).is_ok()
}

pub fn status(name: &str) -> Option<Status> {
    let svc = open(name, SERVICE_QUERY_STATUS).ok()?;
    let mut raw = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0;
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut raw).cast::<u8>(), size_of::<SERVICE_STATUS_PROCESS>()) };
    unsafe { QueryServiceStatusEx(svc.0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed) }.ok()?;
    Some(Status::from_raw(raw.dwCurrentState))
}

/// Whether this process may start and stop the service.
pub fn can_control(name: &str) -> bool {
    open(name, SERVICE_START | SERVICE_STOP).is_ok()
}

pub fn start(name: &str) -> Res<()> {
    let svc = open(name, SERVICE_START).map_err(text)?;
    match unsafe { StartServiceW(svc.0, None) } {
        Err(e) if !is(&e, ERROR_SERVICE_ALREADY_RUNNING) => Err(e.message()),
        _ => Ok(()),
    }
}

/// Stops the service and waits until it is down.
pub fn stop(name: &str, timeout: Duration) -> Res<()> {
    let svc = open(name, SERVICE_STOP).map_err(text)?;
    let mut raw = SERVICE_STATUS::default();
    if let Err(e) = unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut raw) }
        && !is(&e, ERROR_SERVICE_NOT_ACTIVE)
    {
        return Err(e.message());
    }
    let deadline = Instant::now() + timeout;
    while status(name).is_some_and(|s| s != Status::Stopped) {
        if Instant::now() >= deadline {
            return Err("The service did not stop".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Registers a stopped, manually started service with the properties WireGuard's own installer
/// gives a tunnel (`manager/install.go`).
pub fn create_tunnel(name: &str, display: &str, command: &str) -> Res<()> {
    let scm = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE).map_err(text)?;
    let depends: Vec<u16> = "Nsi\0TcpIp\0\0".encode_utf16().collect();
    let svc = unsafe {
        CreateServiceW(
            scm.0,
            &HSTRING::from(name),
            &HSTRING::from(display),
            SERVICE_CHANGE_CONFIG,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_DEMAND_START,
            SERVICE_ERROR_NORMAL,
            &HSTRING::from(command),
            PCWSTR::null(),
            None,
            PCWSTR(depends.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }
    .map(Handle)
    .map_err(text)?;
    let sid = SERVICE_SID_INFO { dwServiceSidType: SERVICE_SID_TYPE_UNRESTRICTED };
    unsafe { ChangeServiceConfig2W(svc.0, SERVICE_CONFIG_SERVICE_SID_INFO, Some((&raw const sid).cast())) }.map_err(text)
}

pub fn delete(name: &str) -> Res<()> {
    match open(name, DELETE) {
        Err(e) if is(&e, ERROR_SERVICE_DOES_NOT_EXIST) => Ok(()),
        Err(e) => Err(e.message()),
        Ok(svc) => unsafe { DeleteService(svc.0) }.map_err(text),
    }
}

/// The access entry that lets one account start and stop a service. It grants neither changing
/// the service's command line nor reading its configuration.
fn control_ace(sid: &str) -> String {
    format!("(A;;RPWP;;;{sid})")
}

/// Adds `ace` to the DACL of `sddl`, ahead of any audit section.
fn add_ace(sddl: &str, ace: &str) -> Option<String> {
    if sddl.contains(ace) {
        return None;
    }
    let end = sddl.find("S:").unwrap_or(sddl.len());
    Some(format!("{}{ace}{}", &sddl[..end], &sddl[end..]))
}

fn remove_ace(sddl: &str, ace: &str) -> Option<String> {
    sddl.contains(ace).then(|| sddl.replace(ace, ""))
}

/// Rewrites the service's access list through `change`; `None` leaves it as it is.
fn edit_dacl(name: &str, change: impl FnOnce(&str) -> Option<String>) -> Res<()> {
    let svc = open(name, READ_CONTROL | WRITE_DAC).map_err(text)?;
    unsafe {
        let mut buf = [0u64; 1024];
        let mut needed = 0;
        let current = PSECURITY_DESCRIPTOR(buf.as_mut_ptr().cast());
        QueryServiceObjectSecurity(svc.0, DACL_SECURITY_INFORMATION.0, Some(current), size_of_val(&buf) as u32, &mut needed)
            .map_err(text)?;
        let mut sddl = PWSTR::null();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(current, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut sddl, None)
            .map_err(text)?;
        let before = sddl.to_string().unwrap_or_default();
        LocalFree(Some(HLOCAL(sddl.0.cast())));

        let Some(after) = change(&before) else { return Ok(()) };
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(after), SDDL_REVISION_1, &mut descriptor, None)
            .map_err(text)?;
        let set = SetServiceObjectSecurity(svc.0, DACL_SECURITY_INFORMATION, descriptor);
        LocalFree(Some(HLOCAL(descriptor.0)));
        set.map_err(text)
    }
}

/// Lets the account `sid` start and stop the service without elevation.
pub fn grant_control(name: &str, sid: &str) -> Res<()> {
    edit_dacl(name, |sddl| add_ace(sddl, &control_ace(sid)))
}

/// Takes back what [`grant_control`] gave.
pub fn revoke_control(name: &str, sid: &str) -> Res<()> {
    edit_dacl(name, |sddl| remove_ace(sddl, &control_ace(sid)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "S-1-5-21-1-2-3-1001";

    #[test]
    fn grant_adds_start_and_stop_once_and_revoke_removes_it() {
        let before = "D:(A;;CCLCSWLOCRRC;;;IU)";
        let after = add_ace(before, &control_ace(SID)).unwrap();
        assert_eq!(after, "D:(A;;CCLCSWLOCRRC;;;IU)(A;;RPWP;;;S-1-5-21-1-2-3-1001)");
        assert_eq!(add_ace(&after, &control_ace(SID)), None);
        assert_eq!(remove_ace(&after, &control_ace(SID)).as_deref(), Some(before));
        assert_eq!(remove_ace(before, &control_ace(SID)), None);
    }

    #[test]
    fn grant_stays_inside_the_dacl() {
        let after = add_ace("D:(A;;RC;;;SY)S:(AU;FA;RC;;;WD)", "(X)").unwrap();
        assert_eq!(after, "D:(A;;RC;;;SY)(X)S:(AU;FA;RC;;;WD)");
    }

    #[test]
    fn listing_finds_a_service_every_windows_has() {
        let found = list("Dhc").unwrap();
        assert!(found.iter().any(|(rest, _)| rest == "p"), "{found:?}");
    }
}
