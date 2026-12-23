# Changelog

All notable changes to Rinci Gate. The format follows [Keep a Changelog](https://keepachangelog.com),
and versions follow [Semantic Versioning](https://semver.org).

## [0.1.2] - 2026-12-23

No change to the app itself.

### Security

- Releases are immutable from this one on: once published, a release's files cannot be added to,
  replaced, or removed, and its tag cannot be moved. The release workflow publishes as a draft
  first for that reason, and this release is its first run.

## [0.1.1] - 2026-12-23

### Changed

- A short list in a tall window no longer leaves the rest empty: the RINCI wordmark stands there
  and resolves out of pixel blocks when the window opens, as the pixel logo of `@rinci/brand` does.
- With the side panel hidden the list may be 720 wide instead of 640.
- Changing one of Gate's own settings takes effect at once, without reading every VPN app again,
  and leaves the last message where it is.
- The install page refuses to be shown inside another site's frame.

### Fixed

- Tailscale could not be connected from Gate when it had settings of its own, such as an exit
  node or advertised routes.
- Tailscale that is switched off is shown as off, also while a firewall keeps it from its servers.
- A window moved to a screen with another scale was drawn stretched, with clicks landing beside
  their buttons, until it was resized.
- Switching "Keep Gate in the tray" off and closing the window straight away left Gate running
  with neither a window nor an icon.
- Started at sign-in before the taskbar was there, Gate could run without its tray icon. It now
  asks again, and opens its window if the icon still cannot be shown.
- "Start Gate when I sign in to Windows" stayed ticked after Task Manager had switched the entry
  off.
- The address "seen from outside" stayed on screen after the route had changed.
- A click in the tray menu could do the opposite of what the menu showed, when the state changed
  while the menu was open.
- Timers kept running while the window was hidden.
- Statistics could sit on the wrong row for a moment during a switch, and a tunnel's address
  disappeared when its counters started over.
- A very long error from a VPN app could push the message bar's Dismiss button off the window.
- "Rinci Gate is still running" could be shown again when Explorer restarted.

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
