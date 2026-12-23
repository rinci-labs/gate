//! Install to Program Files, and uninstall. Gate starts a copy of itself as administrator now
//! and then, so its exe has to live where only administrators can replace it.

use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, HWND, LPARAM, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY,
    RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, MB_ICONERROR, MB_ICONINFORMATION, MB_SETFOREGROUND, MB_TOPMOST, MESSAGEBOX_RESULT,
    MESSAGEBOX_STYLE, MessageBoxW, PostMessageW, RegisterWindowMessageW,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, Result, w};

use super::elevated::{self, Op};
use super::settings;
use crate::system::{self, Res, from_buf, text};
use crate::vpn::wireguard;

pub const NAME: &str = "Rinci Gate";
pub const TITLE: PCWSTR = w!("Rinci Gate");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const WINDOW_CLASS: PCWSTR = w!("RinciGateWindow");
/// Registered messages a second copy sends to the running one.
pub const QUIT_MESSAGE: PCWSTR = w!("RinciGate.Exit");
pub const SHOW_MESSAGE: PCWSTR = w!("RinciGate.Show");

const UNINSTALL_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Rinci Gate");
/// Where Windows keeps what it starts when this account signs in.
const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE: PCWSTR = w!("Rinci Gate");
const APPROVED_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
/// How Windows starts Gate at sign-in: straight to the tray, if Gate is set to stay there.
pub const STARTUP_FLAG: &str = "--startup";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn dir() -> PathBuf {
    system::program_files().join(NAME)
}

pub fn exe() -> PathBuf {
    dir().join("gate.exe")
}

fn shortcut_path() -> PathBuf {
    system::common_programs().join("Rinci Gate.lnk")
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// Whether this process runs from the install folder.
pub fn is_installed_copy() -> bool {
    std::env::current_exe().is_ok_and(|current| same_path(&current, &exe()))
}

pub fn ask(question: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(None, &HSTRING::from(question), TITLE, style | MB_TOPMOST | MB_SETFOREGROUND) }
}

// --- starting with Windows -----------------------------------------------------------------

fn startup_command() -> String {
    format!("\"{}\" {STARTUP_FLAG}", exe().display())
}

/// Whether Task Manager or Settings switched the entry off. They leave the `Run` value where it
/// is and note their verdict here, as a value of the same name whose first byte is odd.
fn switched_off_in_windows() -> bool {
    let mut verdict = [0u8; 16];
    let mut bytes = verdict.len() as u32;
    // SAFETY: the buffer is a local and `bytes` holds its size.
    let read = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, APPROVED_KEY, RUN_VALUE, RRF_RT_REG_BINARY, None, Some(verdict.as_mut_ptr().cast()), Some(&mut bytes))
    };
    read.is_ok() && bytes > 0 && verdict[0] & 1 == 1
}

/// Whether Windows starts the installed Gate when this account signs in. Read from Windows each
/// time, since Task Manager and Settings can turn the entry off behind Gate's back.
pub fn autostart() -> bool {
    let mut command = [0u16; 600];
    let mut bytes = (command.len() * 2) as u32;
    // SAFETY: the buffer is a local and `bytes` holds its size.
    let read =
        unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, Some(command.as_mut_ptr().cast()), Some(&mut bytes)) };
    read.is_ok() && from_buf(&command).eq_ignore_ascii_case(&startup_command()) && !switched_off_in_windows()
}

/// Adds or removes Gate from what Windows starts at sign-in. Only ever the installed copy: one
/// in Downloads is a file any program could replace, and Windows would start that instead.
pub fn set_autostart(on: bool) -> Res<()> {
    if on && !is_installed_copy() {
        return Err("Install Rinci Gate first, so that what Windows starts is a copy other programs cannot replace".into());
    }
    let command: Vec<u16> = startup_command().encode_utf16().chain([0]).collect();
    // SAFETY: the data pointer and its length describe `command`, which outlives the call.
    let changed = unsafe {
        match on {
            true => RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, REG_SZ.0, Some(command.as_ptr().cast()), (command.len() * 2) as u32),
            false => RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE),
        }
    };
    // Either way Windows' own note about the entry goes: turned on here, it must not stay
    // switched off there, and turned off, nothing of it is left behind.
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED_KEY, RUN_VALUE) };
    // Turning off what was never on is not a failure.
    if changed.is_ok() || (!on && changed == ERROR_FILE_NOT_FOUND) { Ok(()) } else { changed.ok().map_err(text) }
}

// --- the running copy ----------------------------------------------------------------------

fn running() -> Option<(HWND, u32)> {
    unsafe {
        let hwnd = FindWindowW(WINDOW_CLASS, PCWSTR::null()).ok()?;
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (pid != 0 && pid != std::process::id()).then_some((hwnd, pid))
    }
}

/// The window of the copy that is already running, if there is one.
pub fn running_window() -> Option<HWND> {
    running().map(|(hwnd, _)| hwnd)
}

/// Brings the window of the copy that is already running to the front.
pub fn show_running() {
    if let Some((hwnd, _)) = running() {
        let _ = unsafe { PostMessageW(Some(hwnd), RegisterWindowMessageW(SHOW_MESSAGE), WPARAM(0), LPARAM(0)) };
    }
}

/// Whether the copy that is already running is the installed one.
pub fn running_is_installed() -> bool {
    let Some((_, pid)) = running() else { return false };
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        read.is_ok() && same_path(Path::new(&from_buf(&path)), &exe())
    }
}

/// Asks the running Gate to exit and waits for it. One that does not answer is ended.
pub fn stop_running() {
    let Some((hwnd, pid)) = running() else { return };
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) else { return };
        let _ = PostMessageW(Some(hwnd), RegisterWindowMessageW(QUIT_MESSAGE), WPARAM(0), LPARAM(0));
        if WaitForSingleObject(process, 3_000) == WAIT_TIMEOUT {
            let _ = TerminateProcess(process, 1);
            WaitForSingleObject(process, 3_000);
        }
        let _ = CloseHandle(process);
    }
}

// --- administrator side --------------------------------------------------------------------

/// A file just released by another process can stay locked for a moment.
fn retry(mut action: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let mut last = Ok(());
    for _ in 0..15 {
        last = action();
        if last.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    last
}

/// The bytes of the exe this process is running, and of no file put in its place. A program
/// running as the user may rename a running exe and drop another at its path, so the file is
/// held open against renaming first, and only then asked whether it is still the running one.
fn own_image() -> std::io::Result<Vec<u8>> {
    /// Others may read the file while it is open here, but not write, rename, or delete it.
    const FILE_SHARE_READ: u32 = 1;
    let path = std::env::current_exe()?;
    let mut file = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path)?;
    if !system::image_path().is_some_and(|running| same_path(&running, &path)) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Copies this exe into Program Files and registers it. Runs elevated.
pub fn install() -> Res<()> {
    let (dir, target) = (dir(), exe());
    let copied = std::fs::create_dir_all(&dir).and_then(|()| {
        // Only the contents are copied (not CopyFile), so the "downloaded from the internet"
        // mark is not carried over.
        let bytes = own_image()?;
        let temp = dir.join("gate.exe.new");
        let _ = std::fs::remove_file(&temp);
        std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?.write_all(&bytes)?;
        retry(|| std::fs::rename(&temp, &target))
    });
    copied.map_err(|e| format!("Could not copy Rinci Gate into Program Files: {e}"))?;
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    shortcut(&target).map_err(text)?;
    write_entry(&target).map_err(text)
}

/// The shared Start menu folder, once it is known to be Windows' own and not one that an
/// account's settings pointed somewhere else.
fn start_menu() -> Option<PathBuf> {
    let link = shortcut_path();
    link.parent().is_some_and(system::admin_owned_dir).then_some(link)
}

/// The "Rinci Gate" shortcut in the Start menu.
fn shortcut(exe: &Path) -> Result<()> {
    let Some(place) = start_menu() else { return Err(windows::core::Error::from(windows::Win32::Foundation::E_ACCESSDENIED)) };
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe.as_os_str()))?;
        if let Some(dir) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
        }
        link.SetDescription(w!("One door for every VPN"))?;
        link.SetIconLocation(&HSTRING::from(exe.as_os_str()), 0)?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(place.as_os_str()), true)
    }
}

/// Entry in Settings > Apps, including the uninstall command.
fn write_entry(exe: &Path) -> Result<()> {
    let dir = exe.parent().unwrap_or(exe);
    let size_kb = std::fs::metadata(exe).map_or(0, |m| m.len() / 1024) as u32;
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(HKEY_LOCAL_MACHINE, UNINSTALL_KEY, None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None)
            .ok()?;
        let text = |name: PCWSTR, value: &str| {
            let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
            RegSetValueExW(key, name, None, REG_SZ, Some(std::slice::from_raw_parts(wide.as_ptr().cast(), wide.len() * 2)))
        };
        let number = |name: PCWSTR, value: u32| RegSetValueExW(key, name, None, REG_DWORD, Some(&value.to_le_bytes()));
        let results = [
            text(w!("DisplayName"), NAME),
            text(w!("DisplayVersion"), VERSION),
            text(w!("Publisher"), "Rinci Labs"),
            text(w!("DisplayIcon"), &format!("{},0", exe.display())),
            text(w!("InstallLocation"), &dir.display().to_string()),
            text(w!("UninstallString"), &format!("\"{}\" --uninstall", exe.display())),
            number(w!("NoModify"), 1),
            number(w!("NoRepair"), 1),
            number(w!("EstimatedSize"), size_kb),
        ];
        let _ = RegCloseKey(key);
        results.into_iter().try_for_each(|status| status.ok())
    }
}

/// Takes back the tunnel permissions given to `sid` and removes everything [`install`] added.
/// Runs elevated.
pub fn remove(sid: &str) -> std::result::Result<(), elevated::Fail> {
    // First, and all or nothing: Gate does not report itself uninstalled while an account can
    // still start and stop a tunnel because of it. A tunnel that was never granted has nothing
    // to take back, and that is not a failure.
    for (tunnel, _) in system::service::list(wireguard::SERVICE_PREFIX).unwrap_or_default() {
        system::service::revoke_control(&wireguard::service_name(&tunnel), sid).map_err(|_| elevated::Fail::Service)?;
    }
    if let Some(link) = start_menu() {
        let _ = std::fs::remove_file(link);
    }
    let _ = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, UNINSTALL_KEY) };
    remove_later(&dir()).map_err(|_| elevated::Fail::Install)
}

/// Deletes the install folder once the copies of gate.exe running from it have exited (a running
/// exe cannot delete itself). Tries once a second for half a minute.
fn remove_later(dir: &Path) -> Res<()> {
    let dir = dir.display().to_string();
    // The folder name goes into a command line for cmd.exe, which would act on these.
    if format!("{dir}{}", system::system32().display()).contains(['"', '%', '&', '^', '|', '<', '>', '!', '(', ')']) {
        return Err("The install folder could not be removed; delete it by hand".into());
    }
    // Every program named by its full path, and started in System32: this runs as administrator,
    // and cmd.exe would otherwise look for "ping" in whatever folder it was started in first.
    let system32 = system::system32();
    let ping = system32.join("ping.exe").display().to_string();
    let command = format!(
        "/d /c for /l %i in (1,1,30) do @(\"{ping}\" -n 2 127.0.0.1 >nul & rmdir /s /q \"{dir}\" 2>nul & if not exist \"{dir}\" exit)"
    );
    std::process::Command::new(system32.join("cmd.exe"))
        .raw_arg(command)
        .current_dir(&system32)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
        .map_err(|e| format!("The install folder could not be removed: {e}"))
}

// --- user side -----------------------------------------------------------------------------

/// Runs from Settings > Apps (`gate.exe --uninstall`). The question is asked by the elevated
/// copy, after the UAC prompt, so that no other program can answer it.
pub fn uninstall() -> ExitCode {
    match elevated::request(&Op::Uninstall) {
        Ok(()) => {
            // The install folder is deleted as soon as no copy of Gate runs from it.
            stop_running();
            // Windows must not be left starting a program that is no longer there.
            let _ = set_autostart(false);
            let _ = std::fs::remove_dir_all(settings::dir());
            ask("Rinci Gate has been uninstalled.", MB_ICONINFORMATION);
            ExitCode::SUCCESS
        }
        Err(why) if why == elevated::CANCELLED => ExitCode::SUCCESS,
        Err(why) => {
            ask(&format!("Rinci Gate was not uninstalled.\n\n{why}"), MB_ICONERROR);
            ExitCode::FAILURE
        }
    }
}

/// Starts the installed copy in place of this one.
pub fn start_installed() -> Res<()> {
    std::process::Command::new(exe()).spawn().map(drop).map_err(|e| format!("Installed, but it could not be started: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_only_told_to_start_the_installed_copy() {
        // The test binary is not in Program Files, so it must not be registered; and the command
        // that would be, names the installed exe and nothing else.
        assert!(!is_installed_copy() && set_autostart(true).is_err());
        assert_eq!(startup_command(), format!("\"{}\" --startup", exe().display()));
    }
}
