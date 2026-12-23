//! Thin wrappers over the Win32 calls the rest of the app needs, so `unsafe` stays here and in
//! the other `system` modules.

pub mod json;
pub mod net;
pub mod proc;
pub mod service;
pub mod trust;

use std::ffi::OsString;
use std::io::Read;
use std::ops::Deref;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HGLOBAL, HLOCAL, HWND, LocalFree};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows::Win32::Security::{
    GetTokenInformation, LookupAccountSidW, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SID_NAME_USE, SidTypeUser,
    TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetFinalPathNameByHandleW, VOLUME_NAME_DOS};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, PROCESS_NAME_WIN32, QueryFullProcessImageNameW,
    SetProcessWorkingSetSize, WaitForSingleObject,
};
use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OPENFILENAMEW};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_LocalAppData, FOLDERID_ProgramData, FOLDERID_ProgramFiles, KNOWN_FOLDER_FLAG,
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, w};

/// Failures carry the text shown to the user.
pub type Res<T> = Result<T, String>;

/// Text up to the first NUL.
pub fn from_buf(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Windows' own description of a failed call.
pub fn text(e: windows::core::Error) -> String {
    e.message()
}

// Folders come from the shell rather than environment variables: those belong to the user's
// session and could point anywhere. A folder that cannot be read stops the program: an empty
// path would turn "System32\cmd.exe" into a file looked up in the current folder.
fn known_folder(id: &GUID) -> PathBuf {
    unsafe {
        let path = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).expect("Windows knows its own folders");
        let folder = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0 as *const _));
        assert!(folder.is_absolute(), "Windows named a folder that is not a full path");
        folder
    }
}

pub fn program_files() -> PathBuf {
    known_folder(&FOLDERID_ProgramFiles)
}

pub fn program_data() -> PathBuf {
    known_folder(&FOLDERID_ProgramData)
}

pub fn local_app_data() -> PathBuf {
    known_folder(&FOLDERID_LocalAppData)
}

/// The Start menu shared by every user.
pub fn common_programs() -> PathBuf {
    known_folder(&FOLDERID_CommonPrograms)
}

pub fn system32() -> PathBuf {
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    assert!(len > 0 && len < buf.len(), "Windows did not name its system folder");
    PathBuf::from(OsString::from_wide(&buf[..len]))
}

/// Whether `dir` is a real folder that an administrator put there: not a junction or a link, and
/// owned by the system, the Administrators group, or Windows' own installer. The elevated copy
/// writes only into such a folder. One a user could create might be a link to anywhere.
pub fn admin_owned_dir(dir: &Path) -> bool {
    const REPARSE_POINT: u32 = 0x400;
    /// Local System, Administrators, and TrustedInstaller.
    const OWNERS: [&str; 3] =
        ["S-1-5-18", "S-1-5-32-544", "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"];
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return false };
    if !meta.is_dir() || meta.file_attributes() & REPARSE_POINT != 0 {
        return false;
    }
    unsafe {
        let (mut owner, mut descriptor) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
        let read = GetNamedSecurityInfoW(
            &HSTRING::from(dir.as_os_str()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            &mut descriptor,
        );
        if read.is_err() {
            return false;
        }
        let mut sid = PWSTR::null();
        let named = ConvertSidToStringSidW(owner, &mut sid).ok().and_then(|()| sid.to_string().ok());
        LocalFree(Some(HLOCAL(sid.0.cast())));
        // `owner` points into the descriptor.
        LocalFree(Some(HLOCAL(descriptor.0)));
        named.is_some_and(|sid| OWNERS.contains(&sid.as_str()))
    }
}

/// Whether `path` is a full path by drive letter on a disk of this PC. A network share would
/// make whoever opens it sign in to that server, and device paths name pipes and other things
/// that are not files.
pub fn on_local_disk(path: &Path) -> bool {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else { return false };
    let Prefix::Disk(letter) = prefix.kind() else { return false };
    if parts.next() != Some(Component::RootDir) {
        return false;
    }
    // A second colon names an alternate data stream.
    if path.as_os_str().to_string_lossy().chars().skip(2).any(|c| c == ':') {
        return false;
    }
    local_drive(letter)
}

/// Whether a drive letter is a disk in or plugged into this PC, not a mapped share.
fn local_drive(letter: u8) -> bool {
    /// `GetDriveTypeW` answers for a USB stick and for an internal disk.
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    let root = format!("{}:\\", char::from(letter));
    matches!(unsafe { GetDriveTypeW(&HSTRING::from(root)) }, DRIVE_FIXED | DRIVE_REMOVABLE)
}

/// Whether an open file really is on a disk of this PC, whatever path it was opened by.
fn opened_on_local_disk(file: &std::fs::File) -> bool {
    let mut buf = [0u16; 1024];
    // SAFETY: the handle is the open file's own, and the buffer is a local.
    let len = unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buf, VOLUME_NAME_DOS) } as usize;
    if len == 0 || len >= buf.len() {
        return false;
    }
    // Windows answers `\\?\C:\...` for a disk and `\\?\UNC\...` for a share.
    let path = PathBuf::from(OsString::from_wide(&buf[..len]));
    matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(letter) if local_drive(letter)))
}

fn with_token<T>(read: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let out = read(token);
        let _ = CloseHandle(token);
        out
    }
}

/// For a process that runs as administrator: DLLs loaded at run time come from System32 only,
/// like the ones named at link time, and the folder it was started in, which belongs to whoever
/// started it, is left at once so nothing is ever looked up relative to it.
pub fn harden() {
    // SAFETY: a process-wide setting, made before any other thread exists.
    let dlls = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }.is_ok();
    let moved = std::env::set_current_dir(system32()).is_ok();
    HARDENED.store(dlls && moved, std::sync::atomic::Ordering::Relaxed);
}

/// Whether [`harden`] ran and both of its steps took.
pub fn hardened() -> bool {
    HARDENED.load(std::sync::atomic::Ordering::Relaxed)
}

static HARDENED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where the exe of this process is right now. Unlike `std::env::current_exe`, this follows the
/// file if it was renamed after the process started.
pub fn image_path() -> Option<PathBuf> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: the buffer is a local and `len` holds its size.
    unsafe { QueryFullProcessImageNameW(GetCurrentProcess(), PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len) }.ok()?;
    Some(PathBuf::from(OsString::from_wide(&path[..len as usize])))
}

/// Whether Windows is set to show animations inside windows (Settings > Accessibility > Visual
/// effects > Animation effects). Assumed on if it cannot be read.
pub fn animations() -> bool {
    let mut on = windows::core::BOOL(1);
    // The setting is read into a BOOL, which is what this action documents.
    let read = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    read.is_err() || on.as_bool()
}

/// Hands the memory this process is not using right now back to Windows. Called when the window
/// goes away: what it needs again later is read back as it is touched.
pub fn release_memory() {
    // Both sizes at their largest value is the documented way to ask for this.
    let _ = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

pub fn is_elevated() -> bool {
    with_token(|token| unsafe {
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0;
        GetTokenInformation(token, TokenElevation, Some((&raw mut info).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut len).ok()?;
        Some(info.TokenIsElevated != 0)
    })
    .unwrap_or(false)
}

/// The Windows account this process runs as, as an SID string.
pub fn user_sid() -> Res<String> {
    with_token(|token| unsafe {
        let mut buf = [0u64; 32];
        let mut len = 0;
        GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), size_of_val(&buf) as u32, &mut len).ok()?;
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid).ok()?;
        let out = sid.to_string().ok();
        LocalFree(Some(HLOCAL(sid.0.cast())));
        out
    })
    .ok_or_else(|| "Could not read which Windows account is signed in".into())
}

/// The name of the user account behind `sid`, as `DOMAIN\name`. `None` for anything that is not
/// one person's account: a group such as Users or Everyone, a service, or an unknown SID.
pub fn user_account(sid: &str) -> Option<String> {
    unsafe {
        let mut raw = PSID::default();
        ConvertStringSidToSidW(&HSTRING::from(sid), &mut raw).ok()?;
        let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
        let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
        let mut kind = SID_NAME_USE::default();
        let found = LookupAccountSidW(
            PCWSTR::null(),
            raw,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        );
        LocalFree(Some(HLOCAL(raw.0)));
        found.ok()?;
        (kind == SidTypeUser).then(|| format!(r"{}\{}", from_buf(&domain), from_buf(&name)))
    }
}

/// Reads a DWORD under HKEY_LOCAL_MACHINE.
pub fn reg_dword(key: &str, value: &str) -> Option<u32> {
    let (mut data, mut len) = (0u32, 4u32);
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&mut len),
        )
    };
    status.is_ok().then_some(data)
}

/// Quotes one argument the way `CommandLineToArgvW` splits it back.
fn quote(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

/// Runs `exe` through the UAC prompt, waits for it, and returns its exit code. `None` when the
/// user declined the prompt.
pub fn run_as_admin(exe: &Path, args: &[&str]) -> Res<Option<u32>> {
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" "));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        // Not hidden: the elevated copy shows its own confirmation.
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(None) } else { Err(text(e)) };
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        Ok(Some(code))
    }
}

/// Opens a web page or a Windows settings page in its default handler. Anything else is refused,
/// so text printed by a VPN client can never start a program.
pub fn open_url(url: &str) -> Res<()> {
    if !(url.starts_with("https://") || url.starts_with("ms-settings:")) {
        return Err("Refused to open an address that is not https".into());
    }
    let file = HSTRING::from(url);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(text)
}

/// The system file picker for a WireGuard config. Runs its own message loop until closed.
pub fn pick_conf_file(owner: HWND) -> Option<PathBuf> {
    let filter: Vec<u16> = "WireGuard config (*.conf)\0*.conf\0\0".encode_utf16().collect();
    let mut file = [0u16; 1024];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrTitle: w!("Choose a WireGuard config"),
        Flags: OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe { GetOpenFileNameW(&mut dialog) }.as_bool().then(|| from_buf(&file).into())
}

/// Clipboard text, for Ctrl+V in a text box.
pub fn clipboard_text() -> Option<String> {
    unsafe {
        OpenClipboard(None).ok()?;
        let found = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().and_then(|handle| {
            let memory = HGLOBAL(handle.0);
            let ptr = GlobalLock(memory) as *const u16;
            if ptr.is_null() {
                return None;
            }
            // Read within the block's size: whoever put the text there may have left out the NUL.
            let found = from_buf(std::slice::from_raw_parts(ptr, GlobalSize(memory) / 2));
            let _ = GlobalUnlock(memory);
            Some(found)
        });
        let _ = CloseClipboard();
        found
    }
}

/// Text that is wiped when dropped: a WireGuard config holds a private key.
pub struct Secret(String);

impl Secret {
    pub fn with_capacity(bytes: usize) -> Self {
        Self(String::with_capacity(bytes))
    }

    /// Reads a text file of at most `limit` bytes into a buffer that never has to grow, so no
    /// copy of the key is left behind in freed memory.
    pub fn read(path: &Path, limit: u64) -> std::io::Result<Self> {
        Self::take(Self::open(path)?, limit)
    }

    /// Like [`Secret::read`], for the administrator copy, whose path comes from another program.
    /// The file must be on a disk of this PC and reached through no link or junction: a share
    /// would make this account sign in to a server of that program's choosing.
    pub fn read_local(path: &Path, limit: u64) -> std::io::Result<Self> {
        let refused = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
        // Before opening, so that a link is not followed in the first place.
        let linked = |part: &Path| std::fs::symlink_metadata(part).is_ok_and(|found| found.file_type().is_symlink());
        if !on_local_disk(path) || path.ancestors().any(linked) {
            return Err(refused());
        }
        let file = Self::open(path)?;
        // And after, on what was actually opened, in case the path was changed in between.
        if !opened_on_local_disk(&file) {
            return Err(refused());
        }
        Self::take(file, limit)
    }

    fn open(path: &Path) -> std::io::Result<std::fs::File> {
        /// If the path turns out to be a pipe, its server may learn who opened it and no more.
        const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
        let file = std::fs::OpenOptions::new().read(true).security_qos_flags(SECURITY_IDENTIFICATION).open(path)?;
        if !file.metadata()?.is_file() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        Ok(file)
    }

    fn take(file: std::fs::File, limit: u64) -> std::io::Result<Self> {
        // Sized for the limit, not for what the file claims to hold: that can be wrong.
        let mut out = Self::with_capacity(limit as usize + 1);
        file.take(limit + 1).read_to_string(&mut out.0)?;
        if out.0.len() as u64 > limit {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        Ok(out)
    }

    /// Appends without growing; text past the capacity is refused.
    pub fn push_str(&mut self, part: &str) -> bool {
        let fits = self.0.len() + part.len() <= self.0.capacity();
        if fits {
            self.0.push_str(part);
        }
        fits
    }
}

impl Deref for Secret {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // The whole buffer, not just the text: a read that failed half way leaves bytes past
        // the end. Volatile, so the wipe is not optimised away as a write to memory about to be
        // freed.
        let buffer = unsafe { self.0.as_mut_vec() };
        let (start, capacity) = (buffer.as_mut_ptr(), buffer.capacity());
        for offset in 0..capacity {
            unsafe { std::ptr::write_volatile(start.add(offset), 0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::CommandLineToArgvW;

    #[test]
    fn quoted_arguments_survive_windows_parsing() {
        let args = ["plain", "", "two words", r"C:\dir with space\", r#"a"b"#, r#"tail\"#, r#"x\\"y"#];
        let line = format!("app.exe {}", args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" "));
        let parsed: Vec<String> = unsafe {
            let mut count = 0;
            let argv = CommandLineToArgvW(&HSTRING::from(line), &mut count);
            let out = (1..count as usize).map(|i| (*argv.add(i)).to_string().unwrap()).collect();
            LocalFree(Some(HLOCAL(argv.cast())));
            out
        };
        assert_eq!(parsed, args);
    }

    #[test]
    fn only_a_person_counts_as_a_user_account() {
        let me = user_account(&user_sid().unwrap()).unwrap();
        assert!(me.contains('\\'), "{me}");
        // Everyone, Users, Administrators, Local System, and a made-up account.
        for other in ["S-1-1-0", "S-1-5-32-545", "S-1-5-32-544", "S-1-5-18", "S-1-5-21-1-2-3-4", "junk"] {
            assert_eq!(user_account(other), None, "{other}");
        }
    }

    #[test]
    fn only_https_and_settings_urls_open() {
        for url in ["http://a.b", "file:///c:/x.exe", "calc.exe", "C:\\x.exe"] {
            assert!(open_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn secret_never_grows_past_its_buffer() {
        let mut secret = Secret::with_capacity(8);
        let room = secret.0.capacity();
        assert!(secret.push_str(&"a".repeat(room)));
        assert!(!secret.push_str("b"));
        assert_eq!(secret.len(), room);
    }

    #[test]
    fn secret_reads_files_within_the_limit_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("gate-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.conf");
        std::fs::write(&file, "12345678").unwrap();

        let read = Secret::read(&file, 8).unwrap();
        assert_eq!(&*read, "12345678");
        assert_eq!(read.0.capacity(), 9, "the buffer is sized by the limit, so it never moves");
        assert_eq!(Secret::read(&file, 7).err().map(|e| e.kind()), Some(std::io::ErrorKind::FileTooLarge));
        assert!(Secret::read(&dir, 8).is_err(), "a folder is not a config");
        std::fs::write(&file, [0xFF, 0xFE, 0x00]).unwrap();
        assert!(Secret::read(&file, 8).is_err(), "not text");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_administrator_copy_reads_no_file_through_a_link() {
        let dir = std::env::temp_dir().join(format!("gate-link-{}", std::process::id()));
        let (real, link) = (dir.join("real"), dir.join("link"));
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("a.conf"), "12345678").unwrap();
        assert_eq!(&*Secret::read_local(&real.join("a.conf"), 8).unwrap(), "12345678");
        for other in [r"\\localhost\C$\Windows\win.ini", r"\\.\pipe\x", "a.conf"] {
            assert!(Secret::read_local(Path::new(other), 8).is_err(), "{other}");
        }

        // A junction needs no special right to make, which is what makes it the tool for this.
        let made = std::process::Command::new(system32().join("cmd.exe")).args(["/c", "mklink", "/J"]).arg(&link).arg(&real).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        assert_eq!(&*Secret::read(&link.join("a.conf"), 8).unwrap(), "12345678", "the junction works");
        assert!(Secret::read_local(&link.join("a.conf"), 8).is_err(), "but the administrator copy does not follow it");

        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_folders_an_administrator_made_are_written_to() {
        assert!(admin_owned_dir(&system32()));
        assert!(admin_owned_dir(&program_files()));
        assert!(!admin_owned_dir(&system32().join("no-such-folder")));
        assert!(!admin_owned_dir(&system32().join("cmd.exe")), "a file is not a folder");
        // Run elevated, as on a build machine, new folders belong to Administrators.
        if !is_elevated() {
            let mine = std::env::temp_dir().join(format!("gate-owner-{}", std::process::id()));
            std::fs::create_dir_all(&mine).unwrap();
            assert!(!admin_owned_dir(&mine));
            std::fs::remove_dir(&mine).unwrap();
        }
    }

    #[test]
    fn only_drive_letter_paths_on_this_pc_count_as_local() {
        assert!(on_local_disk(&system32().join("cmd.exe")));
        for other in [r"\\server\share\a.conf", r"\\.\pipe\x", r"\\?\C:\a.conf", r"C:a.conf", "a.conf", r"C:\a.conf:stream", ""] {
            assert!(!on_local_disk(Path::new(other)), "{other}");
        }
    }
}
