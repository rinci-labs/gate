# Rinci Gate

One window for every VPN on a Windows PC. Cloudflare WARP, WireGuard, Tailscale, and the VPNs
built into Windows show up in one list; connect, disconnect, or switch account with one click, and
see where your traffic actually goes. Native, local, no account of its own.

Gate does not replace those VPN apps. It drives the ones you already have installed, through
their own command lines and Windows services, and it stores none of their keys or passwords.

## Features

- **One list.** Every WARP organization, WireGuard tunnel, Tailscale account, and Windows VPN
  entry on the PC, each with its state: connected, connecting, needs a sign-in, or the reason it
  failed in plain words.
- **Switch accounts.** WARP between Zero Trust organizations (Cloudflare's own multi-organization
  list, so each keeps its sign-in), Tailscale between signed-in accounts, WireGuard between
  tunnels. The same from the tray icon, without opening the window.
- **One at a time, if you want.** With "Turn the other VPNs off when one connects" ticked in the
  settings menu (the gear), a switch disconnects what was running first, and puts it back if the
  new connection fails. A profile marked "Keep on beside other VPNs" is left alone. Off by default.
- **Security at a glance.** One headline says whether internet traffic leaves through a VPN. The
  Security page beside the list checks the route, IPv6, DNS, VPNs that clash, the signature of
  each VPN app, Windows Firewall, WireGuard's script setting, and where Gate itself runs from.
  "Check public IP" asks cloudflare.com which address it sees, only when you press it.
- **Statistics.** For each connected VPN: download and upload speed now and over the last two
  minutes, how much went through and for how long since Gate began watching, the fastest it has
  been, and the tunnel's address, DNS servers, and packet size. Read from Windows' own counters;
  nothing is saved or sent.
- **Runs only when you want it.** Closing the window leaves Gate in the tray, where it reads
  nothing on a timer. Untick "Keep Gate in the tray when its window is closed" in the settings
  menu and closing it ends it. "Start Gate when I sign in to Windows" is off until you tick it.
- **As much as you want to see.** The ✕ on the Security and Statistics panel hides it and leaves
  the list alone in the window. While it is hidden, anything that wants a look is still said under
  the headline; a click there, or "Show Security and Statistics" in the settings menu, brings the
  panel back.
- **Add profiles.** A WARP organization by its team name; a WireGuard tunnel from a `.conf` file
  (pick it or drop it on the window), stored encrypted by WireGuard with its script lines left out;
  a Tailscale account through the browser; Windows VPNs through Windows Settings.

## Install

Requires Windows 10 version 2004 or later, or Windows 11 (64-bit), and at least one of
[Cloudflare WARP](https://developers.cloudflare.com/cloudflare-one/team-and-resources/devices/cloudflare-one-client/download/),
[WireGuard](https://www.wireguard.com/install/), or [Tailscale](https://tailscale.com/download/windows).

1. Download **gate.exe** from [Releases](https://github.com/rinci-labs/gate/releases) and open it.
   Gate has no paid code-signing certificate, so Windows may show *"Windows protected your PC"*:
   click **More info → Run anyway**. See [Security](#security) to verify the file.
2. It runs as it is. To keep it, press **Install** on the Security page and approve the
   administrator prompt: Gate copies itself to `C:\Program Files\Rinci Gate`, adds a Start menu
   shortcut, and reopens from there.

Gate is installed to Program Files, unlike most small tools, on purpose: it sometimes starts
itself as administrator, so its file must be one that only an administrator can replace. Until it
is installed, the Security page says so.

**Update**: open a newer `gate.exe` and press Install.
**Uninstall**: Windows Settings → Apps → Rinci Gate → Uninstall. That also takes back Gate's
permission over WireGuard tunnels and deletes its settings; your VPN apps and profiles stay.

## What Gate does to each VPN

| VPN | How Gate drives it | Where its secrets live | Needs an administrator |
|---|---|---|---|
| Cloudflare WARP | `warp-cli` | In the WARP service | To change the list of organizations |
| WireGuard | The tunnel's Windows service | Encrypted by WireGuard for the system account | Once, to let your account start and stop tunnels; to add or remove one |
| Tailscale | `tailscale` | In the Tailscale service | No |
| Windows VPN | `rasdial` | In Windows | No |

- **WARP organizations** are kept in `C:\ProgramData\Cloudflare\mdm.xml`, the file Cloudflare
  documents for [switching between organizations](https://developers.cloudflare.com/cloudflare-one/team-and-resources/devices/cloudflare-one-client/deployment/mdm-deployment/switch-organizations/).
  Gate only writes that file if it is absent or was written by Gate; one your company manages is
  left alone. The first time you add an organization, the account in use joins the list and WARP
  may ask you to sign in again.
- **WireGuard tunnels** are Windows services whose configs only the system account can read. The
  first time you connect one, Windows asks for an administrator and Gate asks you to confirm; after
  that your account may start and stop tunnels without a prompt. It never gains the right to read
  or change them.

## Security

The full model, including what Gate does not protect against, is in [SECURITY.md](SECURITY.md).
In short:

- Gate never runs as administrator. For six fixed steps it starts a second copy through the UAC
  prompt; that copy checks every argument again and asks you to confirm what it is about to do in
  a window that other programs cannot answer for you.
- It runs a VPN app only if the file carries a valid signature from that app's publisher.
- It keeps no keys, tokens, or passwords. A WireGuard config is read to show you what it would do,
  then wiped from memory.
- **There is no kill switch.** While you switch from one VPN to another, traffic goes out over
  your normal connection for a few seconds. WireGuard's own kill switch still applies to tunnels
  that route everything.
- The Security page reads Windows' routing table and DNS settings; it does not test traffic. Green
  means nothing was seen going around the VPN, not a guarantee.
- Open source. The only dependencies are Microsoft's official
  [windows-rs](https://github.com/microsoft/windows-rs) crates.
- Releases are built by GitHub Actions from this repository
  (`.github/workflows/release.yml`). Verify a download with `SHA256SUMS.txt` on the release page,
  or with `gh attestation verify gate.exe -R rinci-labs/gate`, which checks that the file was
  built by that workflow from this code. From v0.1.2 on a release is immutable: once published,
  its files cannot be replaced and its tag cannot be moved.

## Privacy

- No Gate account, no telemetry, no update check.
- Gate sends nothing over the network itself, with one exception you start by hand: **Check public
  IP** makes one request to `https://www.cloudflare.com/cdn-cgi/trace`, so Cloudflare sees this
  PC's address at that moment.
- Settings are plain text in `%LOCALAPPDATA%\Rinci Gate\settings.txt`: the one-at-a-time setting,
  the tray setting, whether the side panel is shown, which profiles may stay on, and the names of
  WireGuard tunnels it has seen.
  "Start Gate when I sign in to Windows" is one value under your account's `Run` key in the
  registry, removed when you turn it off or uninstall.
- Statistics are counted in memory while Gate runs and are gone when it closes.
- There is no log file.

## Build

Requires [Rust](https://rustup.rs) (version pinned in `rust-toolchain.toml`) and Visual Studio
Build Tools with the C++ workload and Windows SDK.

```bash
cargo build --release   # target\release\gate.exe
cargo test              # also renders every window state to target\preview\*.png
cargo clippy --all-targets
```

- `gate.exe --status` prints what the window would show and changes nothing. Release builds have
  no console, so pipe it: `gate --status | more`.
- Debug builds (`cargo run`) open a console with diagnostics.
- The icon is drawn by `node packaging/icon.mjs`, which writes `packaging/gate.ico`.

## Project layout

| Path | Contents |
|---|---|
| `src/main.rs` | Entry point: command line, DPI awareness, single-instance guard |
| `src/app.rs` | The window: state, message loop, mouse and keyboard, menus |
| `src/ui/` | Direct2D renderer (`mod.rs`), the window's layout (`view.rs`), design tokens (`tokens.rs`), render tests |
| `src/engine.rs` | The one thread that talks to the VPN apps: reading state, switching, rolling back |
| `src/vpn/` | One module per VPN: `warp`, `wireguard`, `tailscale`, `ras` |
| `src/checks.rs` | The findings on the Security page and the headline |
| `src/system/` | Windows wrappers: processes, services, signatures, routes and adapters, JSON |
| `src/shell/` | The administrator steps (`elevated.rs`) and the window that asks before each (`prompt.rs`), install and uninstall, settings, tray |
| `build.rs`, `packaging/` | Exe manifest, icon, and the script that draws it |
| `site/` | The install page (gate.rin.ci); see [site/README.md](site/README.md) |

## Performance

Gate draws only when something changes and otherwise sleeps on the message queue. It learns that
a VPN went up or down from Windows' route-change notification rather than by polling. With the
window open, a read every 20 seconds covers what changes without touching a route, and the byte
counters of connected VPNs are read every 2 seconds. In the tray or minimized it reads nothing on
a timer, keeps no picture of its window, and hands its memory back to Windows; it reads again when
a route changes, when the cursor reaches its tray icon, and when the window comes back.

Measured on one Windows 11 PC with two VPNs connected: a 0.9 MB exe; a full read of every VPN in
about 0.3 seconds; with the window open, about half a second of CPU per minute and 20 to 35 MB of
private memory, more for a larger window; in the tray, no CPU time over half a minute and a
working set under 5 MB.

## License

[MIT](LICENSE).
