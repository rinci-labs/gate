# Guide for coding agents

This file is for AI agents (Claude Code, Cursor, omp, Codex, etc.) and contributors changing code
in this repository. The UI design and architecture are in [DESIGN.md](DESIGN.md); the security
model is in [SECURITY.md](SECURITY.md); installation and usage are in the [README](README.md).

## Overview

Rinci Gate is one window for every VPN on a Windows PC, written in Rust. A single binary
(`gate.exe`), no extra runtime, runs locally with no account. It drives VPN apps that are already
installed (Cloudflare WARP, WireGuard, Tailscale, and the VPNs built into Windows); it is not a
VPN itself. Windows 10 2004+ and Windows 11 (64-bit) only.

## Commands

```sh
cargo build                     # debug build (console window, debug_log! enabled)
cargo build --release --locked  # release build, as in CI
cargo test --locked             # all tests, same as the test workflow; writes target/preview/*.png
cargo clippy --all-targets      # lint; clippy is installed via rust-toolchain.toml
cargo run -- --status           # print what the window would show; changes nothing
```

The compiler version is pinned in `rust-toolchain.toml` (1.99.1). Do not change it without a
reason, because release builds on GitHub Actions use the same version.

Before calling work done: `cargo build` and `cargo test` must pass without errors. After a change
to anything drawn, look at the images in `target/preview`.

`cargo test` reads this PC's routing table, services, and account, and starts `ping.exe` once. It
never connects or disconnects a VPN and never asks for an administrator.

For a change under `site/`: `bun run check` and `bun run build` in that folder. Names in test data
and previews are made up (`Northwind`, `studio`, `sam@github`); the page shows one of those
previews, so never put a real organization, tunnel, or account name in them.

## Layout

| Path | Contents |
|---|---|
| `src/main.rs` | Entry point: `--elevated`, `--status`, `--uninstall`, `--startup` (how Windows starts it at sign-in), DPI, single-instance mutex, then `app::run()`. Debug builds also have `--prompt`, which shows a sample administrator question |
| `src/app.rs` | `App` state, window creation, message loop, `wndproc`, clicks, typing, menus |
| `src/ui/mod.rs` | `Renderer` (Direct2D + DirectWrite), `Scene`, `Hit`, `Sheet`, drawing primitives |
| `src/ui/view.rs` | The layout of the window and its sheets, and the controls |
| `src/ui/tokens.rs` | Design tokens: spacing, radii, type sizes, opacity |
| `src/ui/tests.rs` | Renderer tests and `target/preview` images |
| `src/engine.rs` | The worker thread: `Cmd` in, `Snapshot` out; switching and rollback |
| `src/vpn/` | `Kind`, `Profile`, `State`, and one module per VPN: `warp`, `wireguard`, `tailscale`, `ras` |
| `src/checks.rs` | `Check`, `Verdict`, and each finding on the Security page |
| `src/system/` | Windows wrappers: `proc` (run a CLI), `service`, `trust` (signatures), `net` (routes, adapters), `json`, and the helpers in `mod.rs` |
| `src/shell/` | `elevated` (the administrator steps), `prompt` (the window that asks before one), `install` (also the start at sign-in), `settings`, `tray` |
| `packaging/` | Manifest (`gate.exe.manifest`), icon (`gate.ico`), and `icon.mjs`, which draws it |
| `site/` | The install page at gate.rin.ci (Astro, Bun; see `site/README.md`). Its text restates `README.md` and `SECURITY.md`, so change those first |
| `.github/workflows/` | `test.yml` (tests, clippy, release build on Blacksmith runners), `release.yml` (release, GitHub-hosted), `site.yml` (checks and builds `site/`) |

## Code rules

- **Language:** comments, doc comments, UI text, and commit messages are in English. Identifiers
  are in English too.
- **Dependencies:** only Microsoft's official crates from the windows-rs repository (`windows`,
  `windows-numerics`, etc.). Do not add third-party crates: the exe sometimes runs as
  administrator, and nothing else is allowed into it. When adding a new `windows` feature in
  `Cargo.toml`, give a short reason if it is not obvious.
- **The elevated copy trusts nothing.** Everything in `shell/elevated.rs` and whatever it calls
  must hold up against arbitrary arguments from an unprivileged program. A new step needs: its
  arguments validated against a fixed shape, a confirmation shown by the elevated side if it
  changes how the PC connects, an exit code in `Fail`, and a row in SECURITY.md. It reports back
  through its exit code only.
- **Running a VPN app:** only through `system::proc::run`, by the full path from
  `trust::Client::trusted()`, which refuses a binary whose signature does not match. Never through
  a shell. A name or ID that came from outside and goes back as an argument passes through
  `vpn::argument`.
- **Secrets:** a WireGuard config is held in `system::Secret` and never copied into a `String`,
  logged, shown, or stored. Only `Conf::summary()` reaches the UI.
- **UI numbers:** spacing, radii, type sizes, and opacity come from `ui::tokens`, not new literals
  in `ui/mod.rs` or `ui/view.rs`. See [DESIGN.md](DESIGN.md).
- **UI text** states what was observed or what will happen, in plain words. A finding on the
  Security page never claims more than was read: "Through CloudflareWARP", not "You are safe".
- **Out of sight, out of work.** While the window is hidden or minimized (`App::seen`), nothing
  runs on a timer and nothing is drawn. A new feature that needs a periodic read gets it only
  while the window is visible.
- **Logging:** `debug_log!` is for debug builds only. There is no log file. Never print keys,
  addresses, account names, or tunnel names.
- **Network:** Gate sends nothing by itself. The one request it can make (`checks::outside`) runs
  only when the user presses its button. New features must not send data out without the user's
  explicit action.
- **User data:** `%LOCALAPPDATA%\Rinci Gate\settings.txt`, plain text, so it can be read with
  Notepad. No keys, tokens, or passwords in it, ever. Statistics are never written anywhere.
- **`unsafe`:** only around Win32/COM calls, with a comment when there is a non-obvious
  requirement (an alignment, a handle intentionally left open, who frees a pointer).
- **Threads:** the UI thread never waits on a VPN app or the disk; that is the engine's thread.
  Native menus and the file picker run their own message loops, so `wndproc` runs them after the
  app state is released (`Reply`).
- Follow the surrounding style: small modules per concern, named constants with doc comments,
  small value types (`Button`, `Region`) instead of long argument lists, no abstractions that are
  not used yet.
- `cargo clippy --all-targets` must stay free of warnings.

## Adding a VPN

1. Add a variant to `vpn::Kind` and to `Kind::ALL`, with its `label()` and whether it is
   `single_session()`.
2. Write `src/vpn/<name>.rs` with `profiles()`, `connect()`, and `disconnect()`. If it runs a
   command line, add its exe and publisher to `system::trust::Client`.
3. Hook it into `Worker::read_kind`, `start`, and `stop` in `engine.rs`, and into
   `net::vpn_of` so its adapter is recognised by the leak checks.
4. Add its tab to the add sheet in `ui/view.rs` and its action to `App::submit`.
5. Add a row to the table in the README and, if it needs an administrator, a step in
   `shell/elevated.rs` and SECURITY.md.
