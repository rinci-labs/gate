# Security

Found a security issue in Rinci Gate? Report it by email to **hello@rin.ci** with "security" in
the subject, instead of opening a public issue, so it can be fixed before it becomes widely known.
Include the Gate version, your Windows version, which VPN apps are installed, and steps to
reproduce.

## What Gate is trusted with

Gate connects and disconnects VPNs that are already installed. To do that it:

- runs `warp-cli.exe`, `tailscale.exe`, `wireguard.exe`, and Windows' own `rasdial.exe`,
  `curl.exe`, `ping.exe`, and `cmd.exe`, each by its full path, never through a shell (except the
  one `cmd.exe` line that waits with `ping.exe` and then deletes the install folder on uninstall);
- starts and stops the Windows services of WireGuard tunnels;
- reads the byte counters, addresses, and DNS servers Windows keeps for the adapters of connected
  VPNs, for the Statistics page. They stay in memory, are never written down or sent, and are gone
  when Gate closes;
- if you turn on "Start Gate when I sign in to Windows", adds one value under your account's
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` that names the installed `gate.exe`. Only
  the installed copy can be registered, and uninstalling removes it for the account that
  uninstalls. Turning it on in Gate also clears Windows' own "disabled" note for the entry
  (`Explorer\StartupApproved\Run`), since that is what turning it on means;
- for six fixed steps, starts a copy of itself as administrator.

It holds no VPN credentials. WARP, Tailscale, and Windows keep their own; WireGuard configs are
encrypted by WireGuard for the system account and Gate cannot read them back.

## The administrator steps

The window never runs elevated. The elevated surface is `gate.exe --elevated <step>`, started
through the UAC prompt: `src/shell/elevated.rs` holds the steps, `src/shell/prompt.rs` the window
that asks before each, and the renderer in `src/ui/` draws that window.

| Step | What it does | Asks you to confirm |
|---|---|---|
| `wg-grant` | Lets your Windows account start and stop the stored WireGuard tunnels. A stored tunnel whose service WireGuard's own app removed gets its service back | Yes, naming the account and the tunnels |
| `wg-import` | Stores a `.conf` as a new encrypted tunnel, without its script lines. Starts WireGuard's manager service if it is not running, since that is what encrypts the file | Yes, showing its servers, DNS, the networks it carries, and whether they add up to a large part of the internet. Of each list the first four are named and the rest counted |
| `wg-remove` | Deletes a tunnel's service and its stored config | Yes |
| `warp-orgs` | Writes the list of WARP organizations to `mdm.xml` | Yes, showing the list |
| `install` | Copies `gate.exe` to Program Files, adds the shortcut and the Settings > Apps entry | No (the UAC prompt is the question) |
| `uninstall` | Takes back the tunnel permission and removes what `install` added | Yes |

Any program running as you can start `gate.exe --elevated` with whatever arguments it likes, and
you might approve the UAC prompt without knowing who asked. So the elevated copy:

- trusts none of its arguments: tunnel names, team names, and account SIDs are checked against
  fixed alphabets and shapes again, and anything else exits without doing anything;
- gives tunnel control only to one person's account, never a group or a built-in account such as
  Administrator or Guest, and names it in the question;
- states what it is about to change in a window of its own. Windows drops the clicks and key
  presses that a program without administrator rights sends to an elevated window, so nothing
  can answer for you. The few messages Windows does let through (a resize, for one) are not
  believed: the window asks Windows for its real size and scale, so what is drawn always sits
  where a click lands. The keyboard starts on Cancel, and a question too tall for the screen is
  refused instead of shown in part. The button that says yes takes no input until the window has
  been on top with nothing over it for 0.7 seconds, and loses that again the moment another
  window covers it, so a click aimed at something else that the question appears under, or that
  an overlay invites, does not confirm. The cost: a program that keeps a window over the question
  can keep you from saying yes (never from saying no), and so can a screen overlay you run
  yourself; close it and the button works;
- shows values taken from a `.conf` only as plain printable ASCII without spaces, cut to
  length, so they cannot fake a line of that window;
- draws that window with fonts from Windows' own folder only and with no fallback to other
  fonts, so it never reads a font file a user installed. A question with a character those fonts
  lack (an account name in another script) is asked in a plain Windows message box instead, which
  is protected from other programs' input in the same way;
- reads a `.conf` only from a drive-letter path on a disk of this PC that passes through no link
  or junction, checks again on the opened file where it really is, reads it once into memory,
  validates it, and writes only what it validated;
- writes only into a VPN app's own folder, and only if that folder is a real folder owned by the
  system or by Administrators. One that a user could have created (and made a link to somewhere
  else) is refused;
- writes a file under a temporary name it creates itself, never into one that is already there,
  and renames it into place;
- refuses to touch a WARP `mdm.xml` it did not write itself, and does nothing for WARP unless the
  signed WARP app is installed;
- leaves the folder it was started in at once, loads DLLs from System32 only, and names every
  program it runs by its full path.

The permission `wg-grant` gives is "start" and "stop" on each tunnel's service, nothing else. It
does not allow reading a config, changing the service's command line, or adding a tunnel.

## What Gate checks before running a VPN app

A VPN app's exe is run only from its install folder under Program Files, and only if it carries a
valid Authenticode signature whose signer is that app's publisher (Cloudflare, Inc.; WireGuard LLC;
Tailscale Inc.). The check is repeated when the file's modified time changes. Three limits, each
of which takes an administrator to exploit, since the file sits in Program Files: the publisher is
matched by the name on the certificate, not by a pinned key; a file replaced with its modified
time put back is not checked again until Gate restarts; and revocation is not checked online,
because the check has to work while a VPN is half up.

Names and IDs that a VPN app reports, and that Gate hands back to it as arguments, are refused if
they could be read as a command-line option. A sign-in link is opened only if it is `https` and,
for Tailscale, on `login.tailscale.com`.

## What Gate does not protect against

- **No kill switch.** During a switch, and whenever no VPN is on, traffic uses your normal
  connection. Gate does not add firewall rules.
- **The Security page observes, it does not test.** It reads the routing table, adapters, and DNS
  settings. An application that binds to a specific adapter, or a DNS setting inside a browser, is
  not visible to it.
- **Programs running as you can use what you were given.** After `wg-grant`, any of your programs
  can start and stop the tunnels, as Gate does. They can also start and stop WARP and Tailscale,
  which never needed Gate for that.
- **An uninstalled copy can be replaced.** Run from Downloads, `gate.exe` is a file any of your
  programs can overwrite before it asks for administrator rights. Installing moves it to Program
  Files; the Security page warns until then.
- **Your programs can change Gate's own settings.** `settings.txt` and the Run value belong to
  your account, so a program running as you can flip "one at a time", the tray setting, or the
  start at sign-in. None of them holds a secret or reaches the administrator steps.
- **Gate is not code-signed yet**, so the UAC prompt shows "Unknown publisher" and cannot tell you
  the file is the real one. Verify a download against `SHA256SUMS.txt`.
- **An administrator, or malware running as one,** is outside what Gate can defend against.

## In scope

- anything that makes the elevated copy do something other than the six steps above, or do one of
  them without the confirmation;
- a `.conf` file, a profile name, or VPN app output that leads to code running, a file written
  outside the places named here, or a key leaving WireGuard's store;
- a VPN app being run although its signature does not match;
- the installer and uninstaller (`src/shell/install.rs`).
