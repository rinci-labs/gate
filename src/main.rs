//! Gate: one door for every VPN on Windows.
//!
//! Layout: `app` owns the window and its state, `ui` draws it, `engine` is the one thread that
//! talks to the VPN clients in `vpn`, `checks` turns what was read into findings, `system` wraps
//! Windows, and `shell` covers the administrator steps, install, settings, and the tray.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Diagnostic message, shown only in debug builds (which have a console window). Never include
/// keys, addresses, or account names.
macro_rules! debug_log {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) {
            eprintln!($($arg)*);
        }
    };
}

mod app;
mod checks;
mod engine;
mod shell;
mod system;
mod ui;
mod vpn;

use std::process::ExitCode;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::core::w;

use shell::{elevated, install};

fn main() -> ExitCode {
    // Gate is not meant to run as administrator except for its own short steps, but any program
    // can start it that way and the person at the PC may agree. Whatever mode this is, an
    // elevated copy takes nothing from the folder or the search path it was started with.
    if system::is_elevated() {
        system::harden();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        // The administrator steps (see `elevated`). Whatever follows is checked there.
        Some(elevated::FLAG) => elevated::main(&args[1..]).into(),
        // Prints what the window would show and changes nothing. Release builds have no console,
        // so pipe the output: `gate --status | more`.
        Some("--status") => {
            print_status();
            ExitCode::SUCCESS
        }
        // From Settings > Apps.
        Some("--uninstall") => install::uninstall(),
        // Debug builds only: shows a question without the administrator prompt before it, to look
        // at the window and to drive it from a test, and prints the answer.
        #[cfg(debug_assertions)]
        Some("--prompt") => {
            let question = ui::Prompt {
                title: "Let this account control WireGuard tunnels?".into(),
                lead: r"OFFICE-PC\sam will start and stop these tunnels without an administrator prompt:".into(),
                items: vec![("", "home".into()), ("", "studio".into())],
                note: r"Any program running as OFFICE-PC\sam can then do the same. None of them can read or change a tunnel.".into(),
                action: "Allow",
                tone: ui::Tone::Plain,
            };
            println!("{}", if shell::prompt::ask(question) { "yes" } else { "no" });
            ExitCode::SUCCESS
        }
        // How Windows starts Gate at sign-in, when asked to.
        Some(install::STARTUP_FLAG) => window(true),
        _ => window(false),
    }
}

fn window(startup: bool) -> ExitCode {
    unsafe {
        // Must happen before any window is created, so the window stays sharp at every scale.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    if !single_instance() {
        install::show_running();
        return ExitCode::SUCCESS;
    }
    match app::run(startup) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Only one copy may run. Returns false when another one stays in charge.
fn single_instance() -> bool {
    // A download takes over from the installed copy, so it can update it; the installed copy
    // takes over from a download, as it does right after an install. Two of a kind do not.
    let takes_over = install::is_installed_copy() != install::running_is_installed();
    for attempt in 0..50 {
        unsafe {
            // The handle is intentionally never closed on success, so the mutex lives until the
            // process exits.
            let Ok(mutex) = CreateMutexW(None, true, w!("Local\\RinciGate.SingleInstance")) else { return true };
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return true;
            }
            let _ = CloseHandle(mutex);
        }
        if !takes_over {
            return false;
        }
        if attempt == 0 {
            install::stop_running();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn print_status() {
    let s = engine::read_once();
    println!("{} (through {})", s.verdict.headline(), s.via.as_deref().unwrap_or("nothing"));
    for p in &s.profiles {
        println!("[{}] {} | {:?} | needs admin once: {}", p.kind.label(), p.name, p.state, p.locked);
    }
    for c in &s.checks {
        println!("{:?} | {} | {}", c.level, c.title, c.detail);
    }
}
