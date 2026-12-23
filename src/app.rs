//! The window: owns the state, runs the message loop, and turns input into engine commands.
//! Drawing is in `ui`; everything that talks to a VPN is on the engine's thread.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient, UpdateWindow, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, IsWindowVisible, GetSystemMetrics, HICON,
    IDC_ARROW, IDI_APPLICATION, IMAGE_ICON, IsIconic, KillTimer, LR_DEFAULTCOLOR, LoadCursorW, LoadIconW, LoadImageW, MINMAXINFO,
    MSG, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SIZE_MINIMIZED, SM_CXSMICON, SM_CYSMICON,
    SW_HIDE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND,
    WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SIZE, WM_TIMER,
    WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{Error, Result, w};

use crate::engine::{Cmd, Engine, Snapshot};
use crate::shell::install;
use crate::shell::tray::{self, ProfileChoice, Setting, Toggles, Tray, TrayChoice, TrayItem, WM_TRAY};
use crate::system::{self, Secret, from_buf};
use crate::ui::{self, Deck, Form, Hit, ICON_RESOURCE, Logo, Renderer, Scene, Sheet, Tunnel, Typeface, tokens};
use crate::vpn::{Kind, warp, wireguard};

/// Posted by the engine's thread after every new snapshot.
const WM_ENGINE: u32 = WM_APP + 2;
/// The cursor moving over the tray icon asks for a fresh read at most this often.
const TRAY_READ: Duration = Duration::from_secs(5);
/// Redraws the "working" dots while something is in progress.
const TIMER_PULSE: usize = 1;
/// Draws the wordmark's next step while it is making its entrance, and not after.
const TIMER_FRAME: usize = 2;
/// Asks Explorer again to take the tray icon, while it has not.
const TIMER_TRAY: usize = 3;
const TRAY_RETRY_MS: u32 = 3000;
/// After this many tries without an icon, the window opens instead.
const TRAY_TRIES: u32 = 10;
/// The pointer has to have left the wordmark alone this long before it replays, as on the web.
const LOGO_REST: Duration = Duration::from_millis(1200);
const PULSE_MS: u32 = 60;
/// Posted by `Shell_NotifyIcon` for a right-click or the menu key.
const WM_CONTEXTMENU: u32 = 0x007B;
const WM_MOUSELEAVE: u32 = 0x02A3;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// What a message handler wants done after the app state is released. Menus and the file picker
/// run their own message loops, so they cannot run while the state is borrowed.
enum Reply {
    Default,
    Done(isize),
    ProfileMenu(usize),
    TrayMenu,
    SettingsMenu,
    Pick,
}

/// `startup` is true when Windows started Gate at sign-in: it then goes straight to the tray, if
/// it is set to stay there, instead of opening a window nobody asked for.
pub fn run(startup: bool) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let icon = LoadIconW(Some(instance.into()), ICON_RESOURCE).or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: install::WINDOW_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err(Error::from_thread());
        }
        let (width, height) = outer_size(tokens::WINDOW, GetDpiForSystem());
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            install::WINDOW_CLASS,
            install::TITLE,
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        ui::dark_frame(hwnd);
        DragAcceptFiles(hwnd, true);

        let small = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let tray_icon = LoadImageW(Some(instance.into()), ICON_RESOURCE, IMAGE_ICON, small.0, small.1, LR_DEFAULTCOLOR)
            .map_or(icon, |handle| HICON(handle.0));
        let mut app = App::new(hwnd, tray_icon)?;
        app.watch_tray();
        let in_tray = startup && app.tray.is_some();
        if in_tray {
            app.seen(false);
        }
        APP.with(|cell| *cell.borrow_mut() = Some(app));
        if !in_tray {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = UpdateWindow(hwnd);
        }

        let mut msg = MSG::default();
        // Sleeps until a message arrives; nothing is drawn or polled on this thread otherwise.
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Dropping the app removes the tray icon before the process exits.
        APP.with(|cell| cell.borrow_mut().take());
        Ok(())
    }
}

/// The window size that gives a client area of `client` DIP at `dpi`.
fn outer_size(client: (f32, f32), dpi: u32) -> (i32, i32) {
    let scale = dpi as f32 / 96.0;
    let mut frame = RECT { left: 0, top: 0, right: (client.0 * scale).round() as i32, bottom: (client.1 * scale).round() as i32 };
    let _ = unsafe { AdjustWindowRectExForDpi(&mut frame, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi) };
    (frame.right - frame.left, frame.bottom - frame.top)
}

/// Access the app state. Returns `None` if the state is already borrowed, e.g. when Windows
/// sends a nested message in the middle of an API call.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match with_app(|app| app.handle(msg, wparam, lparam)).unwrap_or(Reply::Default) {
        Reply::Done(result) => return LRESULT(result),
        Reply::Default => {}
        // The list can change while a menu is open, so a menu remembers its profiles by key,
        // not by where they stood in the list when it opened.
        Reply::ProfileMenu(index) => {
            if let Some((key, together, removable)) = with_app(|app| app.menu_state(index)).flatten() {
                let choice = tray::profile_menu(hwnd, together, removable);
                with_app(|app| app.on_profile_menu(&key, choice));
            }
            return LRESULT(0);
        }
        Reply::SettingsMenu => {
            if let Some(now) = with_app(|app| app.toggles()) {
                let choice = tray::settings_menu(hwnd, now);
                with_app(|app| app.on_setting(choice, now));
            }
            return LRESULT(0);
        }
        Reply::TrayMenu => {
            if let Some((items, keys, idle)) = with_app(|app| app.tray_items()) {
                let choice = tray::tray_menu(hwnd, &items, idle);
                with_app(|app| app.on_tray_menu(choice, &keys));
            }
            return LRESULT(0);
        }
        Reply::Pick => {
            let path = system::pick_conf_file(hwnd);
            with_app(|app| app.on_picked(path));
            return LRESULT(0);
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

struct App {
    hwnd: HWND,
    renderer: Renderer,
    engine: Engine,
    /// There only while Gate is set to stay in the tray.
    tray: Option<Tray>,
    tray_icon: HICON,
    /// Which page of the deck is open.
    deck: Deck,
    /// When the state was last read because the cursor came to the tray icon.
    tray_read: Option<Instant>,
    /// The state on screen. Click targets carry positions in its profile list, so it changes
    /// only together with a redraw.
    snap: Snapshot,
    hovered: Option<Hit>,
    /// The click target the mouse button went down on.
    pressed: Option<Hit>,
    tracking_leave: bool,
    scroll: [f32; 2],
    sheet: Option<Sheet>,
    installed_copy: bool,
    started: Instant,
    /// When the wordmark under the list last began to play, and whether as the short replay.
    logo_at: Instant,
    logo_replay: bool,
    /// Windows is set to show no animations, so the wordmark is only ever shown clean.
    logo_still: bool,
    animating: bool,
    /// How often Explorer has been asked again for the tray icon.
    tray_tries: u32,
    pulsing: bool,
    /// Whether the "still running in the tray" notice was shown.
    told_about_tray: bool,
    show_message: u32,
    quit_message: u32,
    taskbar_created: u32,
}

impl App {
    fn new(hwnd: HWND, tray_icon: HICON) -> Result<Self> {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        // The window handle as a number, so the engine's thread can post to it.
        let target = hwnd.0 as isize;
        let engine = Engine::start(move || {
            let _ = unsafe { PostMessageW(Some(HWND(target as *mut _)), WM_ENGINE, WPARAM(0), LPARAM(0)) };
        });
        Ok(Self {
            // A window that was started as administrator reads no font a user installed.
            renderer: Renderer::new(hwnd, dpi, if system::is_elevated() { Typeface::WindowsOnly } else { Typeface::Installed })?,
            // The engine's first snapshot already holds the settings; the rest is read later.
            tray: engine.read().settings.tray.then(|| Tray::new(hwnd, tray_icon)),
            tray_icon,
            deck: Deck::default(),
            tray_read: None,
            snap: engine.read(),
            engine,
            hwnd,
            hovered: None,
            pressed: None,
            tracking_leave: false,
            scroll: [0.0; 2],
            sheet: None,
            installed_copy: install::is_installed_copy(),
            started: Instant::now(),
            logo_at: Instant::now(),
            logo_replay: false,
            logo_still: !system::animations(),
            animating: false,
            tray_tries: 0,
            pulsing: false,
            told_about_tray: false,
            show_message: unsafe { RegisterWindowMessageW(install::SHOW_MESSAGE) },
            quit_message: unsafe { RegisterWindowMessageW(install::QUIT_MESSAGE) },
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        })
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Reply {
        match msg {
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                unsafe { BeginPaint(self.hwnd, &mut paint) };
                self.draw();
                let _ = unsafe { EndPaint(self.hwnd, &paint) };
                Reply::Done(0)
            }
            // The whole client area is drawn every time; erasing first would only flicker.
            WM_ERASEBKGND => Reply::Done(1),
            WM_SIZE => {
                if wparam.0 as u32 == SIZE_MINIMIZED {
                    self.seen(false);
                } else if unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
                    self.seen(true);
                }
                Reply::Done(0)
            }
            // Both of these carry a pointer from Windows. Any program can post the message with
            // none, so a missing one is left to the default handler.
            WM_DPICHANGED if lparam.0 != 0 => {
                self.renderer.set_dpi((wparam.0 & 0xFFFF) as u32);
                let to = unsafe { &*(lparam.0 as *const RECT) };
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = unsafe { SetWindowPos(self.hwnd, None, to.left, to.top, to.right - to.left, to.bottom - to.top, flags) };
                // The WM_SIZE this sends arrives while the state is borrowed and is not handled,
                // so the picture is fitted to the new size here. Left as it was, it would be
                // stretched over the window and clicks would land beside what is drawn.
                if self.engine.visible.load(Ordering::Relaxed) {
                    self.fit();
                }
                Reply::Done(0)
            }
            WM_GETMINMAXINFO if lparam.0 != 0 => {
                let (width, height) = outer_size(tokens::WINDOW_MIN, unsafe { GetDpiForWindow(self.hwnd) });
                unsafe { (*(lparam.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: width, y: height } };
                Reply::Done(0)
            }
            WM_MOUSEMOVE => {
                if !self.tracking_leave {
                    let mut track =
                        TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                    self.tracking_leave = unsafe { TrackMouseEvent(&mut track) }.is_ok();
                }
                let hit = self.hit_at(lparam);
                self.hover(hit);
                Reply::Done(0)
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                self.hover(None);
                Reply::Done(0)
            }
            WM_LBUTTONDOWN => {
                self.pressed = self.hit_at(lparam);
                unsafe { SetCapture(self.hwnd) };
                self.invalidate();
                Reply::Done(0)
            }
            WM_LBUTTONUP => {
                let _ = unsafe { ReleaseCapture() };
                let hit = self.hit_at(lparam);
                let pressed = self.pressed.take();
                self.invalidate();
                match hit {
                    Some(hit) if pressed == Some(hit) => self.click(hit),
                    _ => Reply::Done(0),
                }
            }
            WM_RBUTTONUP => match self.hit_at(lparam) {
                Some(Hit::Row(index) | Hit::Toggle(index) | Hit::More(index)) if self.snap.busy.is_none() => Reply::ProfileMenu(index),
                _ => Reply::Done(0),
            },
            WM_MOUSEWHEEL => {
                // Wheel messages carry screen coordinates.
                let mut at = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = unsafe { ScreenToClient(self.hwnd, &mut at) };
                let notches = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                let scale = self.renderer.scale();
                if self.sheet.is_none()
                    && let Some((region, overflow)) = self.renderer.region_at(at.x as f32 / scale, at.y as f32 / scale)
                {
                    self.scroll[region] = (self.scroll[region] - notches * tokens::WHEEL_STEP).clamp(0.0, overflow);
                    self.invalidate();
                }
                Reply::Done(0)
            }
            WM_CHAR => self.on_char(wparam.0 as u16),
            WM_DROPFILES => {
                let drop = HDROP(wparam.0 as *mut _);
                let mut path = [0u16; 1024];
                // A longer path would be cut short and name some other file: it is left alone.
                let fits = (unsafe { DragQueryFileW(drop, 0, None) } as usize) < path.len();
                let copied = if fits { unsafe { DragQueryFileW(drop, 0, Some(&mut path)) } } else { 0 };
                unsafe { DragFinish(drop) };
                if copied > 0 && self.snap.busy.is_none() {
                    self.load_conf(PathBuf::from(from_buf(&path)));
                }
                Reply::Done(0)
            }
            WM_TIMER if wparam.0 == TIMER_PULSE || wparam.0 == TIMER_FRAME => {
                self.invalidate();
                Reply::Done(0)
            }
            WM_TIMER if wparam.0 == TIMER_TRAY => {
                self.retry_tray();
                Reply::Done(0)
            }
            WM_ENGINE => {
                self.on_snapshot();
                Reply::Done(0)
            }
            // With no tray icon to come back from, closing the window ends Gate.
            WM_CLOSE => {
                if self.tray.is_some() { self.hide() } else { self.quit() }
                Reply::Done(0)
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                Reply::Done(0)
            }
            WM_TRAY => match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => {
                    self.show();
                    Reply::Done(0)
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => Reply::TrayMenu,
                // Nothing is read while Gate sits in the tray. The cursor reaching its icon is
                // the sign that someone is about to look, so the tip and the menu are fresh.
                WM_MOUSEMOVE => {
                    if !self.engine.visible.load(Ordering::Relaxed) && self.tray_read.is_none_or(|at| at.elapsed() > TRAY_READ) {
                        self.tray_read = Some(Instant::now());
                        self.send(Cmd::Refresh);
                    }
                    Reply::Done(0)
                }
                _ => Reply::Done(0),
            },
            _ if msg == self.show_message => {
                self.show();
                Reply::Done(0)
            }
            _ if msg == self.quit_message => {
                self.quit();
                Reply::Done(0)
            }
            _ if msg == self.taskbar_created => {
                if let Some(tray) = &mut self.tray {
                    tray.add();
                }
                Reply::Done(0)
            }
            _ => Reply::Default,
        }
    }

    // --- drawing -------------------------------------------------------------------------

    fn invalidate(&self) {
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn draw(&mut self) {
        for _ in 0..2 {
            let scene = Scene {
                snap: &self.snap,
                hovered: self.hovered,
                pressed: self.pressed,
                scroll: self.scroll,
                deck: self.deck,
                sheet: self.sheet.as_ref(),
                installed_copy: self.installed_copy,
                time: self.started.elapsed().as_secs_f32(),
                logo: if self.logo_still { Logo::Clean } else { Logo::at(self.logo_at.elapsed(), self.logo_replay) },
            };
            self.renderer.draw(&scene);
            // A list that got shorter, or a window that got taller, may leave the scroll position
            // past the end; one more frame puts it right.
            let overflow = self.renderer.overflow();
            let clamped = [self.scroll[0].min(overflow[0]), self.scroll[1].min(overflow[1])];
            if clamped == self.scroll {
                break;
            }
            self.scroll = clamped;
        }
        // Frames are asked for only while something on screen is mid-motion.
        let moving = self.renderer.moving();
        if moving != self.animating {
            self.animating = moving;
            unsafe {
                if moving {
                    SetTimer(Some(self.hwnd), TIMER_FRAME, tokens::LOGO_STEP_MS, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), TIMER_FRAME);
                }
            }
        }
    }

    /// The pointer position of a mouse message, in DIP.
    fn point(&self, lparam: LPARAM) -> (f32, f32) {
        let scale = self.renderer.scale();
        ((lparam.0 & 0xFFFF) as i16 as f32 / scale, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale)
    }

    fn hit_at(&self, lparam: LPARAM) -> Option<Hit> {
        let (x, y) = self.point(lparam);
        self.renderer.hit_at(x, y)
    }

    fn hover(&mut self, hit: Option<Hit>) {
        if self.hovered != hit {
            self.hovered = hit;
            // The pointer coming to the wordmark replays it, but not over and over.
            if hit == Some(Hit::Logo) && !self.animating && self.logo_at.elapsed() > LOGO_REST {
                self.play_logo(true);
            }
            self.invalidate();
        }
    }

    fn play_logo(&mut self, replay: bool) {
        (self.logo_at, self.logo_replay) = (Instant::now(), replay);
        // Asked each time, since the setting can change while Gate runs.
        self.logo_still = !system::animations();
    }

    // --- engine --------------------------------------------------------------------------

    fn on_snapshot(&mut self) {
        self.snap = self.engine.read();
        if self.snap.replaced {
            // The installed copy is starting and waits for this one to be gone.
            self.quit();
            return;
        }
        self.pulse();
        // The tray icon follows its setting at once, in both directions.
        match (self.snap.settings.tray, self.tray.is_some()) {
            (true, false) => {
                self.tray = Some(Tray::new(self.hwnd, self.tray_icon));
                self.watch_tray();
            }
            (false, true) => {
                self.tray = None;
                // Closed to the tray a moment before the tray was switched off: with the icon
                // gone there would be no way back to a window nobody can see.
                if !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
                    self.quit();
                    return;
                }
            }
            _ => {}
        }
        if self.snap.ready
            && let Some(tray) = &mut self.tray
        {
            tray.set_tip(&format!("Rinci Gate: {}", self.snap.verdict.headline()));
        }
        // A window nobody can see is not drawn; it is when it comes back. What the read behind
        // this state brought into memory is not needed again until the next one.
        if !self.engine.visible.load(Ordering::Relaxed) {
            system::release_memory();
            return;
        }
        // Drawn now rather than on the next paint: a click that is already queued must land on
        // this state's rows, not the previous one's.
        self.draw();
        let _ = unsafe { ValidateRect(Some(self.hwnd), None) };
    }

    /// The "working" dots move only while something is in progress and someone can see them.
    fn pulse(&mut self) {
        let working = self.snap.busy.is_some() && self.engine.visible.load(Ordering::Relaxed);
        if working != self.pulsing {
            self.pulsing = working;
            unsafe {
                if working {
                    SetTimer(Some(self.hwnd), TIMER_PULSE, PULSE_MS, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), TIMER_PULSE);
                }
            }
        }
    }

    /// Explorer takes no icon while its taskbar is not there, as can happen right at sign-in.
    /// Until it has, Gate asks again, and after a while opens its window instead: it must never
    /// run with neither a window nor an icon.
    fn watch_tray(&mut self) {
        if self.tray.as_ref().is_some_and(|tray| !tray.shown()) {
            self.tray_tries = 0;
            unsafe { SetTimer(Some(self.hwnd), TIMER_TRAY, TRAY_RETRY_MS, None) };
        }
    }

    fn retry_tray(&mut self) {
        let shown = match &mut self.tray {
            Some(tray) => {
                tray.add();
                tray.shown()
            }
            None => true,
        };
        self.tray_tries += 1;
        if shown || self.tray_tries >= TRAY_TRIES {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_TRAY) };
            if !shown && !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
                self.show();
            }
        }
    }

    /// Makes the picture as large as the window is now, and draws it.
    fn fit(&mut self) {
        let mut client = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut client) };
        self.renderer.resize(client.right as u32, client.bottom as u32);
        self.invalidate();
    }

    /// Tells the engine whether anyone can see the window. Unseen, Gate reads nothing on its own
    /// and keeps no picture of the window; seen again, it catches up at once.
    fn seen(&mut self, seen: bool) {
        let was = self.engine.visible.swap(seen, Ordering::Relaxed);
        self.pulse();
        if seen {
            self.fit();
            if !was {
                // This also wakes the engine, which waits for nothing but commands while unseen.
                self.send(Cmd::Refresh);
                // The wordmark makes its entrance again for whoever opened the window.
                self.play_logo(false);
            }
        } else if was {
            // No frame is drawn while unseen, so nothing would stop this timer either.
            if std::mem::take(&mut self.animating) {
                let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_FRAME) };
            }
            self.renderer.rest();
            system::release_memory();
        }
    }

    fn send(&self, cmd: Cmd) {
        self.engine.send(cmd);
    }

    fn toggle(&self, index: usize) {
        if let Some(p) = self.snap.profiles.get(index) {
            self.send(if p.active() { Cmd::Disconnect(p.key()) } else { Cmd::Connect(p.key()) });
        }
    }

    fn position(&self, key: &str) -> Option<usize> {
        self.snap.profiles.iter().position(|p| p.key() == key)
    }

    // --- window --------------------------------------------------------------------------

    fn show(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, if IsIconic(self.hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.seen(true);
    }

    /// Closing the window leaves Gate in the tray, where profiles can still be switched.
    fn hide(&mut self) {
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.seen(false);
        self.sheet = None;
        if !self.told_about_tray
            && let Some(tray) = &mut self.tray
        {
            self.told_about_tray = true;
            tray.notify("Rinci Gate is still running", "Switch VPNs from its tray icon. Right-click it to quit.");
        }
    }

    /// Ends Gate. The quit is posted here and not left to `WM_DESTROY`: destroying the window
    /// sends that message at once, while this state is still borrowed, so the handler for it
    /// never runs and the process would live on with no window.
    fn quit(&mut self) {
        // The tray icon goes with the window it reports to.
        self.tray = None;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            PostQuitMessage(0);
        }
    }

    // --- menus ---------------------------------------------------------------------------

    /// The profile's key, whether it is allowed beside others, and whether it can be removed now.
    fn menu_state(&self, index: usize) -> Option<(String, bool, bool)> {
        let p = self.snap.profiles.get(index)?;
        // The unnamed WARP account is the client's own, not an entry Gate added.
        let removable = !p.active() && p.kind != Kind::Windows && !(p.kind == Kind::Warp && p.id.is_empty());
        let key = p.key();
        Some((self.snap.settings.together.contains(&key), removable)).map(|(together, removable)| (key, together, removable))
    }

    fn on_profile_menu(&mut self, key: &str, choice: Option<ProfileChoice>) {
        let Some(p) = self.position(key).and_then(|at| self.snap.profiles.get(at)) else { return };
        match choice {
            Some(ProfileChoice::Together(on)) => self.send(Cmd::Together(p.key(), on)),
            Some(ProfileChoice::Remove) => {
                self.sheet = Some(Sheet::Remove(p.clone()));
                self.invalidate();
            }
            None => {}
        }
    }

    fn toggles(&self) -> Toggles {
        let settings = &self.snap.settings;
        Toggles {
            exclusive: settings.exclusive,
            tray: settings.tray,
            autostart: self.snap.autostart,
            installed: self.installed_copy,
            panel: settings.panel,
            idle: self.snap.busy.is_none(),
        }
    }

    /// Sets the chosen setting to the opposite of what the menu showed (`now`), which is what
    /// the click meant even if the setting has changed since the menu opened.
    fn on_setting(&mut self, choice: Option<Setting>, now: Toggles) {
        match choice {
            Some(Setting::Exclusive) => self.send(Cmd::Exclusive(!now.exclusive)),
            Some(Setting::Tray) => self.send(Cmd::Tray(!now.tray)),
            Some(Setting::Autostart) => self.send(Cmd::Autostart(!now.autostart)),
            Some(Setting::Panel) => self.set_panel(!now.panel),
            None => {}
        }
    }

    fn set_panel(&mut self, shown: bool) {
        self.scroll[1] = 0.0;
        self.send(Cmd::Panel(shown));
    }

    /// The tray menu's entries, the key of the profile behind each with whether it was shown as
    /// on, and whether they can be used.
    fn tray_items(&self) -> (Vec<TrayItem>, Vec<(String, bool)>, bool) {
        let items = self.snap.profiles.iter().map(|p| TrayItem { label: format!("{}  ·  {}", p.kind.label(), p.name), on: p.active() });
        (items.collect(), self.snap.profiles.iter().map(|p| (p.key(), p.active())).collect(), self.snap.busy.is_none())
    }

    fn on_tray_menu(&mut self, choice: Option<TrayChoice>, shown: &[(String, bool)]) {
        match choice {
            Some(TrayChoice::Open) => self.show(),
            Some(TrayChoice::Quit) => self.quit(),
            Some(TrayChoice::DisconnectAll) => self.send(Cmd::DisconnectAll),
            // A state read while the menu was open must not turn the click around: a profile
            // shown with a tick is disconnected, one shown without is connected.
            Some(TrayChoice::Toggle(index)) => {
                if let Some((key, on)) = shown.get(index).filter(|(key, _)| self.position(key).is_some()) {
                    self.send(if *on { Cmd::Disconnect(key.clone()) } else { Cmd::Connect(key.clone()) });
                }
            }
            None => {}
        }
    }

    // --- clicks --------------------------------------------------------------------------

    fn click(&mut self, hit: Hit) -> Reply {
        match hit {
            Hit::Add => {
                let kind = self.snap.installed.first().copied().unwrap_or(Kind::Windows);
                self.sheet = Some(Sheet::Add(Form::new(kind)));
            }
            Hit::DisconnectAll => self.send(Cmd::DisconnectAll),
            Hit::Toggle(index) => self.toggle(index),
            Hit::More(index) => return Reply::ProfileMenu(index),
            Hit::Settings => return Reply::SettingsMenu,
            Hit::Deck(page) => {
                self.deck = page;
                self.scroll[1] = 0.0;
            }
            Hit::Panel => self.set_panel(!self.snap.settings.panel),
            Hit::CheckOutside => self.send(Cmd::CheckOutside),
            Hit::Install => self.send(Cmd::Install),
            Hit::Dismiss => self.send(Cmd::DismissNotice),
            Hit::Scrim | Hit::Close => self.sheet = None,
            Hit::Row(_) | Hit::SheetBody | Hit::Logo => {}
            Hit::Pick => return Reply::Pick,
            Hit::Submit => self.submit(),
            Hit::ConfirmRemove => {
                if let Some(Sheet::Remove(p)) = self.sheet.take() {
                    self.send(Cmd::Remove(p.key()));
                }
            }
            Hit::Tab(_) | Hit::Field(_) | Hit::DeleteSource => {
                if let Some(Sheet::Add(form)) = &mut self.sheet {
                    match hit {
                        Hit::Tab(kind) => {
                            form.kind = kind;
                            form.error = None;
                            form.focus = form.fields().first().copied();
                        }
                        Hit::Field(field) => form.focus = Some(field),
                        _ => form.delete_source = !form.delete_source,
                    }
                }
            }
        }
        self.invalidate();
        Reply::Done(0)
    }

    /// The add sheet's one action.
    fn submit(&mut self) {
        let Some(Sheet::Add(form)) = &mut self.sheet else { return };
        if !self.snap.installed.contains(&form.kind) {
            return;
        }
        let command = match form.kind {
            Kind::Warp => warp_entry(&form.org, &form.label).map(Cmd::AddWarp),
            Kind::WireGuard => match &form.tunnel {
                Some(_) if !wireguard::valid_name(&form.tunnel_name) => {
                    Err("A tunnel name is up to 32 letters, digits, or _ = + . -".into())
                }
                Some(tunnel) => Ok(Cmd::ImportTunnel {
                    name: form.tunnel_name.clone(),
                    path: tunnel.path.clone(),
                    delete_source: form.delete_source,
                }),
                None => return,
            },
            Kind::Tailscale => Ok(Cmd::LoginTailscale),
            // Nothing to hand to the engine: Windows' own page does the rest.
            Kind::Windows => match system::open_url("ms-settings:network-vpn") {
                Ok(()) => {
                    self.sheet = None;
                    return;
                }
                Err(why) => Err(why),
            },
        };
        match command {
            Ok(command) => {
                self.sheet = None;
                self.send(command);
            }
            Err(why) => form.error = Some(why),
        }
    }

    fn on_picked(&mut self, path: Option<PathBuf>) {
        if let Some(path) = path {
            self.load_conf(path);
        }
    }

    /// Reads a WireGuard config that was picked or dropped, and shows what it would do.
    fn load_conf(&mut self, path: PathBuf) {
        if !matches!(self.sheet, Some(Sheet::Add(_))) {
            self.sheet = Some(Sheet::Add(Form::new(Kind::WireGuard)));
        }
        let Some(Sheet::Add(form)) = &mut self.sheet else { return };
        form.kind = Kind::WireGuard;
        match read_tunnel(&path) {
            Ok(summary) => {
                form.tunnel_name = clean_name(&path.file_stem().unwrap_or_default().to_string_lossy());
                form.tunnel = Some(Tunnel { path, summary });
                form.error = None;
            }
            Err(why) => {
                form.tunnel = None;
                form.error = Some(why);
            }
        }
        form.focus = form.fields().first().copied();
        self.invalidate();
    }

    // --- typing --------------------------------------------------------------------------

    fn on_char(&mut self, unit: u16) -> Reply {
        const BACKSPACE: u16 = 0x08;
        const TAB: u16 = 0x09;
        const ENTER: u16 = 0x0D;
        const PASTE: u16 = 0x16;
        const ESCAPE: u16 = 0x1B;
        /// Ctrl+Backspace.
        const CLEAR: u16 = 0x7F;

        let Some(sheet) = &mut self.sheet else { return Reply::Default };
        if unit == ESCAPE {
            self.sheet = None;
            self.invalidate();
            return Reply::Done(0);
        }
        // Enter never confirms a removal: that takes a click on the button.
        let Sheet::Add(form) = sheet else { return Reply::Done(0) };
        match (unit, form.focus) {
            (ENTER, _) => self.submit(),
            (TAB, _) => {
                let fields = form.fields();
                let next = form.focus.and_then(|f| fields.iter().position(|x| *x == f)).map_or(0, |i| i + 1);
                form.focus = fields.get(next % fields.len().max(1)).copied();
            }
            (BACKSPACE, Some(field)) => drop(form.value(field).pop()),
            (CLEAR, Some(field)) => form.value(field).clear(),
            (PASTE, Some(field)) => {
                let pasted = system::clipboard_text().unwrap_or_default();
                let line = pasted.lines().next().unwrap_or_default().trim();
                let room = tokens::FIELD_MAX.saturating_sub(form.value(field).chars().count());
                form.value(field).extend(line.chars().filter(|c| !c.is_control()).take(room));
            }
            (unit, Some(field)) if unit >= 0x20 => {
                // Every value these boxes accept is plain ASCII, so a lone surrogate half is dropped.
                if let Some(typed) = char::from_u32(unit.into())
                    && form.value(field).chars().count() < tokens::FIELD_MAX
                {
                    form.value(field).push(typed);
                }
            }
            _ => {}
        }
        self.invalidate();
        Reply::Done(0)
    }
}

/// What was typed for a WARP account, as the entry to store. Accepts the team name alone, or
/// the whole `https://team.cloudflareaccess.com` address.
fn warp_entry(org: &str, label: &str) -> std::result::Result<warp::Entry, String> {
    let org = org.trim().to_ascii_lowercase();
    let org = org.trim_start_matches("https://").trim_end_matches('/');
    let org = org.strip_suffix(".cloudflareaccess.com").unwrap_or(org);
    let label = match label.trim() {
        "" => org,
        named => named,
    };
    if !warp::valid_org(org) {
        return Err("A team name has only lowercase letters, digits, and hyphens".into());
    }
    if !warp::valid_label(label) {
        return Err("A name in the list is up to 40 letters, digits, spaces, dots, or hyphens".into());
    }
    Ok(warp::Entry { org: org.into(), label: label.into() })
}

/// A file name turned into a tunnel name WireGuard accepts.
fn clean_name(stem: &str) -> String {
    let mapped: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || "_=+.-".contains(c) { c } else { '-' }).take(32).collect();
    mapped.trim_matches(['.', '-']).to_owned()
}

/// What a config would do, for the add sheet. The key it holds is wiped when this returns.
fn read_tunnel(path: &Path) -> std::result::Result<Vec<(&'static str, String)>, String> {
    let raw = Secret::read(path, wireguard::MAX_CONF).map_err(|e| match e.kind() {
        std::io::ErrorKind::FileTooLarge => "That file is too large to be a WireGuard config".to_owned(),
        std::io::ErrorKind::InvalidData => "That file is not text".to_owned(),
        _ => format!("The file could not be read: {e}"),
    })?;
    Ok(wireguard::parse_conf(&raw)?.summary())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_become_valid_tunnel_names() {
        for (from, to) in [("wg0", "wg0"), ("My VPN (1)", "My-VPN--1"), (".x.", "x")] {
            assert_eq!(clean_name(from), to);
            assert!(wireguard::valid_name(to));
        }
    }

    #[test]
    fn a_pasted_team_address_becomes_its_team_name() {
        let entry = warp_entry(" https://NorthWind.cloudflareaccess.com/ ", "").unwrap();
        assert_eq!((entry.org.as_str(), entry.label.as_str()), ("northwind", "northwind"));
        assert_eq!(warp_entry("rinci", " Office ").unwrap().label, "Office");
        assert!(warp_entry("bad name", "x").is_err());
        assert!(warp_entry("rinci", "<x>").is_err());
        assert!(warp_entry("", "").is_err());
    }
}
