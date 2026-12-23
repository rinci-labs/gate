# Changelog

All notable changes to Rinci Gate. The format follows [Keep a Changelog](https://keepachangelog.com),
and versions follow [Semantic Versioning](https://semver.org).

## [Unreleased]

### Changed

- A short list in a tall window no longer leaves the rest empty: the RINCI wordmark stands there
  and resolves out of pixel blocks when the window opens, as the pixel logo of `@rinci/brand` does.
- With the side panel hidden the list may be 720 wide instead of 640.

## [0.1.0] - 2026-12-23

### Added

- One list of every Cloudflare WARP organization, WireGuard tunnel, Tailscale account, and Windows
  VPN on the PC, with each one's state and a Connect / Disconnect button.
- Switching: WARP between Zero Trust organizations, Tailscale between accounts, WireGuard between
  tunnels, from the window or the tray icon.
- "Turn the other VPNs off when one connects", off by default, with the previous connection put
  back when the new one fails. A profile can be marked to stay on beside the others.
- A headline saying whether internet traffic leaves through a VPN, and a Security page: route,
  IPv6, DNS, clashing VPNs, the signature of each VPN app, Windows Firewall, WireGuard's script
  setting, and where Gate runs from. "Check public IP" on request.
- A Statistics page: for each connected VPN, its speed now and over the last two minutes, how
  much went through and for how long, the fastest it has been, and the tunnel's address, DNS
  servers, and packet size. Kept in memory only.
- "Keep Gate in the tray when its window is closed" (on by default; off, closing the window ends
  Gate) and "Start Gate when I sign in to Windows" (off by default, for the installed copy).
- The Security and Statistics panel can be hidden, leaving the list alone in the window.
- The question before an administrator step is asked in Gate's own window, which names what will
  change and cannot be answered by another program.
- Add a WARP organization by team name, a WireGuard tunnel from a `.conf` file (script lines left
  out, stored encrypted by WireGuard), or a Tailscale account through the browser.
- Install to Program Files and uninstall from Settings > Apps; uninstalling takes back the
  permission over WireGuard tunnels.
- `gate.exe --status` prints the same state without changing anything.
