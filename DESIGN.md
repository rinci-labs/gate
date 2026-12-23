# Design

UI design and architecture of Rinci Gate. Working rules for contributors and AI agents are in
[AGENTS.md](AGENTS.md).

## Principles

- **The answer first.** The window opens on one sentence: whether internet traffic leaves through
  a VPN. Everything else is the detail behind that sentence.
- **Say what was seen.** Every line is something Gate read from Windows or a VPN app, in plain
  words, including why a connection failed. Nothing is called "safe" or "protected".
- **One list, one action each.** A profile is a row with its name, its state, and one button.
  Rarer choices are in the row's menu; rarer still, in the VPN's own app.
- **Quiet colour.** The RINCI ground and type, and one accent, used for "on" and for the window's
  primary action. Amber and red appear only when something needs a look.
- **Stays out of the way.** Draws only when something changes, learns of changes from Windows
  instead of polling, and does no work on a timer while its window is out of sight.
- **Private by default.** No account, no telemetry, nothing sent unless a button is pressed.

## Architecture

```
main.rs ──► app::run()                              engine thread
             │                                       │
             ├─ window (Win32) ── clicks ── Cmd ───► ├─ vpn::{warp, wireguard, tailscale, ras}
             │                                       ├─ system::{proc, service, trust, net}
             ├─ tray icon and native menus           ├─ checks
             │                                       └─ shell::elevated ── UAC ──► gate.exe --elevated
             └─ on WM_ENGINE: Snapshot ──► ui::Scene ──► Renderer (Direct2D)
                                                   │
                                                   └─ hit-test ──► ui::Hit ──► app.rs
```

- **`app`** owns the window's state and the message loop. It never waits on a VPN app.
- **`engine`** is one thread that runs one `Cmd` at a time, so two actions never overlap. After
  each it publishes a `Snapshot`; the window is told only if the snapshot differs from the last.
- **`ui::Scene`** is everything one frame shows; the renderer does not change state.
- **`ui::Hit`** is what a point in the window falls on, recorded while drawing; `app.rs` decides
  what a click on it does. Click targets that name a profile carry its position in the snapshot
  on screen, so a new snapshot is drawn the moment it arrives.
- **`shell::elevated`** is the only code that runs as administrator, in a separate process.

### Switching

`engine::Worker::switch_to` reads the state again, then:

1. asks for whatever needs an administrator before anything is disconnected, so a declined prompt
   changes nothing;
2. with "one at a time" on, disconnects the other active profiles, except any marked to stay and
   the one the VPN app replaces itself (WARP and Tailscale hold one session);
3. connects, and waits up to 30 seconds for the VPN app to report it;
4. on failure, disconnects the attempt and reconnects what it took down, and says which of those
   did not come back.

### When the state is read

Windows calls `net::watch_routes` on every routing-table change, which every VPN going up or down
causes, often hundreds of times in a burst; the engine reads once, 300 ms after the first. With
the window open, a periodic read every 20 s catches what changes no route, such as an expired
sign-in, and the byte counters of connected VPNs are read every 2 s (a tick: no process started,
no route read). Reads that wait on a VPN app run side by side, so a full read takes as long as the
slowest (about 0.3 s).

With the window hidden or minimized (`App::seen(false)`), the engine waits for commands only: no
periodic read and no ticks. The window gives up its render target's picture and hands its working
set back to Windows. A read happens when a route changes, when the cursor reaches the tray icon
(at most once in 5 s, so the tip and the menu are current), and when the window comes back.

## Layout

The window opens at 880 × 600 DIP and can be resized down to 720 × 480. Everything keeps 24 DIP
(`PAD`) to the window's edge. In a larger window the content stops growing at 1000 DIP
(`CONTENT_MAX`), or 720 (`LIST_MAX`) when the deck is hidden, and stays in the middle: a row
stretched across a whole screen puts a name and its button a metre apart.

- **Headline** (top 100 DIP): a status dot and the sentence in the hero size, the window's
  actions at the right on the same centre line as one group of equal height (**Disconnect all**,
  secondary and only while something is on; **Add VPN**, primary; the settings gear on a quiet
  square), and below it one line saying which adapter traffic leaves through and, after "Check
  public IP", the address seen from outside. The title bar already names the app, so the window
  has no brand row of its own.
- **Settings** are a native menu under the gear, each entry ticked while it is on: "Turn the other
  VPNs off when one connects", "Keep Gate in the tray when its window is closed", "Start Gate when
  I sign in to Windows" (unavailable until Gate is installed), and "Show Security and Statistics".
  They are choices made once, so they take no room in the window.
- **Profile list** (left, flexible): one group per VPN that has a profile or whose app is
  installed, with a caption label. A row is 56 DIP: status dot, name in the label weight, state
  under it, then the Connect / Disconnect button (96 DIP wide on every row so they line up) and the
  row's menu button. A connected row gets a hairline in the accent and, before its button, one
  quiet line with its speed.
- **Deck** (right, 304 DIP): a card as tall as its content, up to the window, with two pages
  chosen by the words at its top, the current one underlined in the accent. The ✕ in its corner
  hides it, as does the settings menu: the list then stands alone in the middle of the window.
  Hiding the deck never hides a warning: while anything wants a look, the line under the headline
  goes on with "· 2 things to look at" in the colour of the worst, and a click on it brings the
  deck back.
  - **Security**: a one-line summary ("Nothing needs attention" / "2 things to look at" in the
    colour of the worst), then each finding as a dot and a title. A finding that is fine and short
    has its detail on the same line, at the right; one that wants a look, or has more to say,
    keeps it wrapped underneath. Then **Check public IP** and, until Gate is installed,
    **Install**.
  - **Statistics**: for each connected VPN its name and kind, download and upload speed in the
    title size, a chart of the last two minutes (download rising from the baseline in the accent,
    upload hanging below it in a quiet fill, both to one scale that is named under the chart),
    then its figures as a two-column list. With nothing connected, one sentence saying so.
- **The wordmark**: when the list ends 240 DIP (`LOGO_ROOM`) or more above the bottom of its
  column, as in a maximized window, the RINCI wordmark stands in the middle of that room, 64 DIP
  tall. It is the pixel logo of `@rinci/brand`, drawn here the way that package draws it: clean
  and in the text colour at rest; on the way there, nine steps of 110 ms as blocks that get finer
  (`Logo::ENTRANCE`), the first ones assembling from a third of their blocks, with the blocks
  that only just arrived in the accent. The same hash decides which blocks, so it resolves here
  as that package's logo does. It plays when the window opens and, in three steps, when the pointer
  comes to it. Frames are asked for only while it plays (`Renderer::moving`), and not at all
  when Windows is set to show no animations.
- **Message bar** (bottom, only while needed): what is being done right now with three "working"
  dots, or the result of the last action with **Dismiss**. Errors carry a red hairline. While
  something is in progress, nothing else in the window can be started.
- **Sheets** (centred, 440 DIP wide): Add a VPN, and the removal confirmation. The window behind is
  dimmed and cannot be clicked. Escape or a click outside closes one; Enter runs the add sheet's
  action and never confirms a removal.

Either list scrolls with the mouse wheel when it does not fit, and then shows a thin thumb.

### An empty PC

With no VPN app installed and no Windows VPN, the list is one short paragraph saying what to
install. A VPN app that is installed but has no profile keeps its label with "No profiles yet", so
it is clear the app was found.

## Design tokens

Single source: `src/ui/tokens.rs`. The view must not use new literals for spacing, radii, type
sizes, or opacity.

### Spacing and layout (DIP)

| Token | Value | Used for |
|---|---|---|
| `PAD` | 24 | Window edge to content |
| `GUTTER` | 24 | Between the list and the deck |
| `INSET` | 16 | Padding inside the deck, sheets, and rows |
| `TIGHT` | 8 | Between adjacent elements |
| `HERO_H` | 100 | The headline block, down to the lists |
| `SIDE_W` | 304 | The deck |
| `ROW_H` / `ROW_GAP` | 56 / 6 | A profile row and the gap to the next |
| `SECTION_GAP` | 20 | Between one VPN's rows and the next VPN's label |
| `CONTROL_H` | 28 | Buttons |
| `FIELD_H` | 34 | Text boxes |
| `SHEET_W` | 440 | Sheets |

### Radii (DIP)

| Token | Value | Used for |
|---|---|---|
| `RADIUS_CONTROL` | 6 | Buttons, text boxes, checkboxes |
| `RADIUS_ROW` | 10 | Profile rows, the message bar |
| `RADIUS_CARD` | 14 | The deck and sheets |

Radii are kept small: the RINCI mark is all right angles, and capsule buttons would not sit beside
it.

### Fills (opacity of the text colour over the body)

| Token | Value | Used for |
|---|---|---|
| `FILL_GHOST` | 0.045 | Resting row and deck |
| `FILL_SUBTLE` | 0.08 | Resting button; hovered row |
| `FILL_SOFT` | 0.12 | Hovered button |
| `FILL_STRONG` | 0.16 | Current tab; at twice this, the upload bars of a chart |
| `FILL_PRESS` | 0.10 | Laid over any click target while the mouse button is held |
| `HAIRLINE` | 0.10 | Edges of the deck, sheets, and text boxes |
| `DISABLED` | 0.40 | A control that cannot be used right now |
| `SCRIM` | 0.62 | The window behind a sheet |

### Type (DIP)

Segoe UI Variable, in whole DIP so text lands on the pixel grid, nothing under 12:
`TYPE_CAPTION` 12 · `TYPE_BODY` 13 · `TYPE_LABEL` 14 (semibold) · `TYPE_TITLE` 17 (semibold) ·
`TYPE_HERO` 22 (semibold). Icons are glyphs from Segoe Fluent Icons (Segoe MDL2 Assets on
Windows 10).

### Colour

From `@rinci/brand` (`components.css`):

| Role | Value | Used for |
|---|---|---|
| `INK` | `#0A0B0A` | The window |
| `INK_2` | `#101210` | Sheets |
| `PAPER` | `#F4F5F3` | Text; every fill and hairline is this colour at an opacity |
| `DIM` | `#9AA09A` | Secondary text |
| `FAINT` | `#62675F` | Placeholders and switched-off dots only |
| `SIGNAL` | `#6FBF95` | The one accent: "on", the primary button, focus |

The brand has one accent, so two more colours carry "look at this" and "this is wrong", at the
accent's muted strength rather than a traffic light's: amber `#E3B45A` and red `#EC8479`.

**Contrast rule.** Paper, dim, signal, amber, and red each reach WCAG AA (4.5:1) on both `INK` and
`INK_2`, and ink reaches it on the signal fill of the primary button. `FAINT` does not, which is
why it never carries text that has to be read. `ui::tests::text_stays_readable_on_every_surface`
pins this.

### Controls

- **Button** (`Renderer::button`, `Button`, `Style`): `Primary` (accent fill, ink label),
  `Secondary` (a quiet fill), `Ghost` (no fill until hovered), `Danger` (red, for Remove). One
  helper decides fill and label colour, so no part of the view picks those by hand. Hover brightens
  the fill; the mouse button held on it adds `FILL_PRESS`; unavailable is drawn at `DISABLED` and
  is not a click target.
- **Icon button** (`icon_button`): a square ghost button for a row's menu and a sheet's close.
- **Tabs** (`tabs`): one track, the current choice on a raised key.
- **Text box** (`field`): a caption label, a dark box with a hairline that brightens on hover; with
  focus, an accent outline and a caret, and the text shifts so the typed end stays in view.
  Typing, Backspace, Ctrl+Backspace (clear), Ctrl+V, Tab to the next box, Enter to submit.
- **Checkbox** (`checkbox`): accent when on.
- **Status dot**: 4 DIP radius; accent for on, amber for in progress or needing a sign-in, red for
  failed, faint for off. In the deck: accent, dim (for information), amber, red.
- **Working dots**: three dots taking turns, wherever something takes time.
- **Menus** are Windows' own (`shell::tray`): the tray menu, a row's menu, and the settings menu.

## The tray

Closing the window hides it and leaves the icon in the tray; the first time, a notification says
so. Left-click opens the window. Right-click lists every profile with a tick while it is on
(choosing one connects or disconnects it), then **Disconnect all**, **Open Rinci Gate**, and
**Quit**. The icon's tooltip is the headline.

With "Keep Gate in the tray when its window is closed" off there is no tray icon, and closing the
window ends Gate. Started by Windows at sign-in (`--startup`), Gate goes straight to the tray if it
is set to stay there, and opens its window if it is not.

## The administrator question

Before an administrator step changes anything, the elevated copy asks in a window of its own
(`shell::prompt`): a sheet 440 DIP wide on the sheet colour, with the question in the title size,
what will change as short labelled lines, and two buttons, Cancel first. The reasons for each of
its guards are in [SECURITY.md](SECURITY.md).

## The icon

The RINCI mark on an ink tile: a stem, a bar, and the accent square, laid out on whole pixels at
each size from 16 to 256 px by `packaging/icon.mjs`.
