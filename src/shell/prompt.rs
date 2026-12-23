//! The administrator copy's question, in a small window of its own that looks like the rest of
//! Gate.
//!
//! It is as hard to answer for someone else as a message box: the window belongs to an elevated
//! process, so Windows drops input and messages that a program without administrator rights
//! sends to it. On top of that the keyboard starts on Cancel, and the button that says yes
//! ignores input for the first moment, so a click or key press that was already on its way to
//! another window cannot answer.
//!
//! This is the only drawing code that runs elevated. It takes its fonts from Windows' own folder
//! and nowhere else (`Typeface::WindowsOnly`), so it never parses a font a user installed.
//!
//! Windows lets a few messages through to an elevated window from any program, `WM_SIZE` among
//! them. So nothing here believes what a message says about the window: size and scale are asked
//! of Windows each time, and the picture always matches the click targets.
//!
//! Another program can still put a window of its own over this one, drawn to look harmless and
//! letting clicks fall through. So ten times a second the question looks for a window above it,
//! lifts itself over what it finds, and starts its wait again: a yes counts only after the real
//! question has been on top, in full view, for the whole wait.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, IntersectRect, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GW_HWNDPREV, GetClientRect, GetCursorPos, GetMessageW,
    GetWindow, GetWindowRect, HWND_TOPMOST, IDC_ARROW, IDYES, IsIconic, IsWindowVisible, LoadCursorW, LoadIconW, MB_DEFBUTTON2,
    MB_ICONQUESTION, MB_ICONWARNING, MB_YESNO, MSG, RegisterClassExW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowPos, WINDOW_EX_STYLE, WINDOW_STYLE,
    TranslateMessage, WM_CLOSE, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_EX_DLGMODALFRAME, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU,
};
use windows::core::{Error, PCWSTR, Result, w};

use super::install;
use crate::ui::{self, Hit, Prompt, PromptState, Renderer, Tone, Typeface, tokens};

const CLASS: PCWSTR = w!("RinciGatePrompt");
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_WATCH: usize = 1;
/// How often the question checks that nothing is drawn over it.
const WATCH_MS: u32 = 100;
/// How long the question must have been on top, uncovered, before yes can be used.
const ARM: Duration = Duration::from_millis(700);
/// The most windows looked at above this one. The order can change during the walk, and Windows
/// warns that such a walk may then never end.
const WINDOWS_ABOVE: usize = 2048;
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0);
const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_DLGMODALFRAME.0);

struct Dialog {
    hwnd: HWND,
    renderer: Renderer,
    prompt: Prompt,
    state: PromptState,
    tracking_leave: bool,
    answer: Option<bool>,
    /// The client size the renderer was last fitted to, in pixels.
    fitted: (i32, i32),
    /// Since when the window has been on top with nothing over it. The clock decides when yes
    /// may be used, not a timer message.
    shown: Instant,
    /// Whether the last picture showed yes as usable.
    drawn_armed: bool,
}

/// What a message handler wants done once the dialog is no longer borrowed: resizing the window
/// sends it messages of its own.
enum Reply {
    Default,
    Done(isize),
    /// Give the window this outer size, in pixels.
    Resize(i32, i32),
}

thread_local! {
    static DIALOG: RefCell<Option<Dialog>> = const { RefCell::new(None) };
}

/// Shows the question and waits for the answer. Anything but a deliberate yes is a no.
pub fn ask(prompt: Prompt) -> bool {
    let plain = prompt.plain();
    let icon = if prompt.tone == Tone::Plain { MB_ICONQUESTION } else { MB_ICONWARNING };
    // If the window cannot be made (a font file gone, no Direct2D), the question is still asked,
    // as a message box whose default answer is no.
    show(prompt).unwrap_or_else(|_| install::ask(&plain, MB_YESNO | MB_DEFBUTTON2 | icon) == IDYES)
}

/// The outer window size, in pixels, for a question `height` DIP tall at `dpi`.
fn outer_size(height: f32, dpi: u32) -> (i32, i32) {
    let scale = dpi as f32 / 96.0;
    let mut frame = RECT { left: 0, top: 0, right: (tokens::SHEET_W * scale).round() as i32, bottom: (height * scale).round() as i32 };
    let _ = unsafe { AdjustWindowRectExForDpi(&mut frame, STYLE, false, EX_STYLE, dpi) };
    (frame.right - frame.left, frame.bottom - frame.top)
}

fn show(prompt: Prompt) -> Result<bool> {
    // SAFETY: plain Win32 window calls on this thread; every pointer passed is to a local that
    // outlives its call.
    unsafe {
        // Fails harmlessly when the process has already chosen; without it the text is blurry.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hIcon: LoadIconW(Some(instance.into()), ui::ICON_RESOURCE).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        };
        // Zero for a second question in the same process: the class is already there.
        RegisterClassExW(&class);

        let monitor = MonitorFromRect(&near(), MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);

        let work = info.rcWork;
        let hwnd =
            CreateWindowExW(EX_STYLE, CLASS, install::TITLE, STYLE, work.left, work.top, 1, 1, None, None, Some(instance.into()), None)?;
        ui::dark_frame(hwnd);
        // Windows' own fonts must have every character of the question. A name they would draw
        // as boxes is not a name the person can agree to, so that question goes to a message box.
        let renderer = match Renderer::new(hwnd, dpi, Typeface::WindowsOnly) {
            Ok(renderer) if renderer.can_show(&prompt.plain()) => renderer,
            other => {
                let _ = DestroyWindow(hwnd);
                return Err(other.err().unwrap_or_else(Error::empty));
            }
        };

        // As tall as the question needs, in the middle of that screen.
        let (width, height) = outer_size(renderer.prompt_height(&prompt), dpi);
        // A question too tall for the screen would hide its end, and its buttons with it: that
        // is a no, not something to agree to unseen.
        if width > work.right - work.left || height > work.bottom - work.top {
            let _ = DestroyWindow(hwnd);
            return Ok(false);
        }
        let (x, y) = ((work.left + work.right - width) / 2, (work.top + work.bottom - height) / 2);

        let (state, shown) = (PromptState::default(), Instant::now());
        let dialog =
            Dialog { hwnd, renderer, prompt, state, tracking_leave: false, answer: None, fitted: (0, 0), shown, drawn_armed: false };
        DIALOG.with(|cell| *cell.borrow_mut() = Some(dialog));
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_SHOWWINDOW);
        let _ = SetForegroundWindow(hwnd);
        SetTimer(Some(hwnd), TIMER_WATCH, WATCH_MS, None);

        let mut msg = MSG::default();
        let mut answer = None;
        while answer.is_none() && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            answer = DIALOG.with(|cell| cell.borrow().as_ref().and_then(|dialog| dialog.answer));
        }
        let _ = DestroyWindow(hwnd);
        DIALOG.with(|cell| cell.borrow_mut().take());
        Ok(answer.unwrap_or(false))
    }
}

/// Which screen the question goes on: the one with Gate's window if that is showing, else the
/// one with the pointer. Only the screen is taken from that window, never the exact place, since
/// any program can put up a window that looks like Gate's to this lookup.
fn near() -> RECT {
    // SAFETY: both calls only write to the locals passed to them.
    unsafe {
        let mut area = RECT::default();
        if let Some(window) = install::running_window()
            && IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool()
            && GetWindowRect(window, &mut area).is_ok()
        {
            return area;
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        RECT { left: at.x, top: at.y, right: at.x, bottom: at.y }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // None while the dialog is being built or is already borrowed, which is when Windows sends a
    // message from inside a call the handler made.
    let reply = DIALOG.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        let dialog = guard.as_mut().filter(|dialog| dialog.hwnd == hwnd)?;
        Some(dialog.handle(msg, wparam, lparam))
    });
    match reply.unwrap_or(Reply::Default) {
        Reply::Done(result) => LRESULT(result),
        Reply::Default => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        Reply::Resize(width, height) => {
            let _ = unsafe { SetWindowPos(hwnd, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
            LRESULT(0)
        }
    }
}

impl Dialog {
    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Reply {
        self.state.armed = self.shown.elapsed() >= ARM;
        match msg {
            WM_PAINT => {
                self.fit();
                self.drawn_armed = self.state.armed;
                self.renderer.draw_prompt(&self.prompt, &self.state);
                let _ = unsafe { ValidateRect(Some(self.hwnd), None) };
            }
            WM_ERASEBKGND => return Reply::Done(1),
            WM_SIZE => self.invalidate(),
            // Dragged to a screen with another scale. The message's own numbers and its pointer
            // are not used: the scale is asked of Windows and the size worked out again.
            WM_DPICHANGED => {
                let dpi = unsafe { GetDpiForWindow(self.hwnd) };
                self.renderer.set_dpi(dpi);
                let (width, height) = outer_size(self.renderer.prompt_height(&self.prompt), dpi);
                return Reply::Resize(width, height);
            }
            WM_MOUSEMOVE => {
                if !self.tracking_leave {
                    let mut track =
                        TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                    self.tracking_leave = unsafe { TrackMouseEvent(&mut track) }.is_ok();
                }
                let hit = self.hit_at(lparam);
                self.hover(hit);
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                self.hover(None);
            }
            WM_LBUTTONDOWN => {
                self.state.pressed = self.hit_at(lparam);
                unsafe { SetCapture(self.hwnd) };
                self.invalidate();
            }
            WM_LBUTTONUP => {
                let _ = unsafe { ReleaseCapture() };
                let pressed = self.state.pressed.take();
                self.invalidate();
                if let Some(hit) = self.hit_at(lparam).filter(|hit| pressed == Some(*hit)) {
                    self.choose(hit);
                }
            }
            WM_KEYDOWN => match VIRTUAL_KEY(wparam.0 as u16) {
                VK_ESCAPE => self.answer = Some(false),
                VK_TAB | VK_LEFT | VK_RIGHT => {
                    self.state.action_focused = !self.state.action_focused;
                    self.invalidate();
                }
                VK_RETURN | VK_SPACE => self.choose(if self.state.action_focused { Hit::Submit } else { Hit::Close }),
                _ => return Reply::Default,
            },
            WM_TIMER if wparam.0 == TIMER_WATCH => {
                self.stay_on_top();
                if self.state.armed != self.drawn_armed {
                    self.invalidate();
                }
            }
            // The title bar's close button and Alt+F4 are a no.
            WM_CLOSE => self.answer = Some(false),
            _ => return Reply::Default,
        }
        Reply::Done(0)
    }

    /// Makes the picture exactly as large as the window is right now, by asking Windows.
    fn fit(&mut self) {
        let mut client = RECT::default();
        if unsafe { GetClientRect(self.hwnd, &mut client) }.is_ok() && self.fitted != (client.right, client.bottom) {
            self.fitted = (client.right, client.bottom);
            self.renderer.resize(client.right.max(1) as u32, client.bottom.max(1) as u32);
        }
    }

    fn choose(&mut self, hit: Hit) {
        match hit {
            Hit::Close => self.answer = Some(false),
            Hit::Submit if self.state.armed && !self.stay_on_top() => self.answer = Some(true),
            _ => {}
        }
    }

    /// Whether another window is over this one. If so, this one is lifted above it and the wait
    /// before yes starts again.
    fn stay_on_top(&mut self) -> bool {
        let covered = self.covered();
        if covered {
            self.shown = Instant::now();
            self.state.armed = false;
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
        }
        covered
    }

    /// Whether any window that is really on screen sits above this one and overlaps it.
    fn covered(&self) -> bool {
        // SAFETY: every call only reads, and writes to the locals passed to it.
        unsafe {
            let mut mine = RECT::default();
            if GetWindowRect(self.hwnd, &mut mine).is_err() {
                return true;
            }
            let mut above = GetWindow(self.hwnd, GW_HWNDPREV);
            for _ in 0..WINDOWS_ABOVE {
                let Ok(window) = above else { return false };
                let (mut area, mut shared, mut cloaked) = (RECT::default(), RECT::default(), 0u32);
                // A cloaked window counts as visible to Windows but is not drawn.
                let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
                if IsWindowVisible(window).as_bool()
                    && cloaked == 0
                    && GetWindowRect(window, &mut area).is_ok()
                    && IntersectRect(&mut shared, &mine, &area).as_bool()
                {
                    return true;
                }
                above = GetWindow(window, GW_HWNDPREV);
            }
            // Too many to look at is not the same as none.
            true
        }
    }

    fn hit_at(&self, lparam: LPARAM) -> Option<Hit> {
        let scale = self.renderer.scale();
        let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
        self.renderer.hit_at(x / scale, y / scale)
    }

    fn hover(&mut self, hit: Option<Hit>) {
        if self.state.hovered != hit {
            self.state.hovered = hit;
            self.invalidate();
        }
    }

    fn invalidate(&self) {
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }
}
