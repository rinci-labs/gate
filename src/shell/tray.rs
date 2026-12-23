//! The tray icon, and the two native menus: the tray's, and a profile's.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HICON, HMENU, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, PostMessageW, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    WM_APP, WM_NULL,
};
use windows::core::{HSTRING, PCWSTR};

pub const WM_TRAY: u32 = WM_APP + 1;

const ID_OPEN: usize = 1;
const ID_QUIT: usize = 2;
const ID_DISCONNECT_ALL: usize = 3;
const ID_TOGETHER: usize = 4;
const ID_REMOVE: usize = 5;
const ID_EXCLUSIVE: usize = 6;
const ID_KEEP: usize = 7;
const ID_START: usize = 8;
const ID_PANEL: usize = 9;
/// Profiles follow from here, in the order of the list in the window.
const ID_PROFILE: usize = 100;

pub struct Tray {
    data: NOTIFYICONDATAW,
    /// Whether Explorer took the icon. It cannot while the taskbar is not there yet.
    shown: bool,
}

/// Copies `text` into a fixed field of the tray structure, cut to fit.
fn put(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    field.fill(0);
    for (dst, src) in field[..room].iter_mut().zip(text.encode_utf16()) {
        *dst = src;
    }
}

impl Tray {
    pub fn new(hwnd: HWND, icon: HICON) -> Self {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon,
            ..Default::default()
        };
        put(&mut data.szTip, "Rinci Gate");
        let mut tray = Self { data, shown: false };
        tray.add();
        tray
    }

    /// Called again when Explorer restarts, since the tray icon disappears with it, and until
    /// Explorer has taken the icon at all.
    pub fn add(&mut self) {
        self.shown = unsafe { Shell_NotifyIconW(NIM_ADD, &self.data) }.as_bool();
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// The text shown when the cursor rests on the icon.
    pub fn set_tip(&mut self, tip: &str) {
        // Explorer is another process; it is only told when the text is a different one.
        let mut field = self.data.szTip;
        put(&mut field, tip);
        if field == self.data.szTip {
            return;
        }
        self.data.szTip = field;
        self.data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data) };
    }

    /// A notification from the tray icon.
    pub fn notify(&mut self, title: &str, text: &str) {
        put(&mut self.data.szInfoTitle, title);
        put(&mut self.data.szInfo, text);
        self.data.dwInfoFlags = NIIF_INFO;
        self.data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_INFO;
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data) };
        // Said once: an icon added again after Explorer restarts must not say it again.
        self.data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data) };
    }
}

fn item(menu: HMENU, flags: MENU_ITEM_FLAGS, id: usize, label: &str) {
    // A lone "&" would underline the next letter instead of being shown.
    let _ = unsafe { AppendMenuW(menu, MF_STRING | flags, id, &HSTRING::from(label.replace('&', "&&"))) };
}

fn separator(menu: HMENU) {
    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
}

fn check(on: bool) -> MENU_ITEM_FLAGS {
    if on { MF_CHECKED } else { MF_UNCHECKED }
}

fn enabled(on: bool) -> MENU_ITEM_FLAGS {
    if on { MENU_ITEM_FLAGS(0) } else { MF_GRAYED }
}

/// Shows the menu at the cursor, waits for a choice, then destroys the menu. The menu runs its
/// own message loop, so this must not be called while the app state is borrowed.
unsafe fn track(hwnd: HWND, menu: HMENU) -> usize {
    unsafe {
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        // Without this the menu does not close when the user clicks outside it.
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, cursor.x, cursor.y, None, hwnd, None).0 as usize;
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        chosen
    }
}

pub struct TrayItem {
    pub label: String,
    pub on: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrayChoice {
    Open,
    Quit,
    DisconnectAll,
    /// Connect or disconnect the profile at this position.
    Toggle(usize),
}

/// The tray menu: every profile with a tick while it is on, then the app's own entries. While
/// something is in progress (`idle` false) the profiles cannot be chosen.
pub fn tray_menu(hwnd: HWND, items: &[TrayItem], idle: bool) -> Option<TrayChoice> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (index, entry) in items.iter().enumerate() {
            item(menu, check(entry.on) | enabled(idle), ID_PROFILE + index, &entry.label);
        }
        if !items.is_empty() {
            separator(menu);
        }
        item(menu, enabled(idle && items.iter().any(|entry| entry.on)), ID_DISCONNECT_ALL, "Disconnect all");
        separator(menu);
        item(menu, MENU_ITEM_FLAGS(0), ID_OPEN, "Open Rinci Gate");
        item(menu, MENU_ITEM_FLAGS(0), ID_QUIT, "Quit");
        match track(hwnd, menu) {
            ID_OPEN => Some(TrayChoice::Open),
            ID_QUIT => Some(TrayChoice::Quit),
            ID_DISCONNECT_ALL => Some(TrayChoice::DisconnectAll),
            id if id >= ID_PROFILE => Some(TrayChoice::Toggle(id - ID_PROFILE)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProfileChoice {
    /// Whether the profile may stay on beside other VPNs.
    Together(bool),
    Remove,
}

/// Gate's own settings, as they are now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Toggles {
    pub exclusive: bool,
    pub tray: bool,
    pub autostart: bool,
    /// Windows is only ever told to start the installed copy.
    pub installed: bool,
    pub panel: bool,
    /// False while something is in progress.
    pub idle: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Setting {
    Exclusive,
    Tray,
    Autostart,
    Panel,
}

/// The settings menu: each one with a tick while it is on. Choosing one flips it.
pub fn settings_menu(hwnd: HWND, now: Toggles) -> Option<Setting> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let usable = enabled(now.idle);
        item(menu, check(now.exclusive) | usable, ID_EXCLUSIVE, "Turn the other VPNs off when one connects");
        separator(menu);
        item(menu, check(now.tray) | usable, ID_KEEP, "Keep Gate in the tray when its window is closed");
        let start = if now.installed { "Start Gate when I sign in to Windows" } else { "Start Gate when I sign in to Windows (install Gate first)" };
        item(menu, check(now.autostart) | enabled(now.idle && now.installed), ID_START, start);
        separator(menu);
        item(menu, check(now.panel) | usable, ID_PANEL, "Show Security and Statistics");
        match track(hwnd, menu) {
            ID_EXCLUSIVE => Some(Setting::Exclusive),
            ID_KEEP => Some(Setting::Tray),
            ID_START => Some(Setting::Autostart),
            ID_PANEL => Some(Setting::Panel),
            _ => None,
        }
    }
}

/// A profile's own menu. `removable` is false while it is connected, and for the VPNs built into
/// Windows, which are removed in Settings.
pub fn profile_menu(hwnd: HWND, together: bool, removable: bool) -> Option<ProfileChoice> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        item(menu, check(together), ID_TOGETHER, "Keep on beside other VPNs");
        separator(menu);
        item(menu, enabled(removable), ID_REMOVE, "Remove…");
        match track(hwnd, menu) {
            ID_TOGETHER => Some(ProfileChoice::Together(!together)),
            ID_REMOVE => Some(ProfileChoice::Remove),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_to_the_field_and_stays_terminated() {
        let mut field = [1u16; 8];
        put(&mut field, "Rinci Gate status");
        assert_eq!(String::from_utf16_lossy(&field[..7]), "Rinci G");
        assert_eq!(field[7], 0);
        put(&mut field, "ok");
        assert_eq!(&field[..3], &[b'o' as u16, b'k' as u16, 0]);
    }
}
