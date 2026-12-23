/**
 * Every sentence on the page. Each one restates something README.md or
 * SECURITY.md in this repository already says about the app; when the app
 * changes, change it there first and here second.
 */

export const site = {
  name: "Rinci Gate",
  studio: "RINCI",
  studioUrl: "https://rin.ci",
  domain: "gate.rin.ci",
  email: "hello@rin.ci",
  repo: "rinci-labs/gate",
  title: "Rinci Gate - One window for every VPN on your PC",
  /** Kept under about 155 characters so search results show it whole. */
  description:
    "Rinci Gate puts Cloudflare WARP, WireGuard, Tailscale and Windows VPNs in one window. Connect, switch account, and see where your traffic leaves.",
  ogImage: "/og.png",
  ogImageAlt: "Rinci Gate. Every VPN on your PC, in one window.",
  themeColor: "#0a0b0a",
} as const

export const hero = {
  title: "One window for every VPN on your PC.",
  description:
    "Cloudflare WARP, WireGuard, Tailscale and the VPNs built into Windows, in one list. Connect, switch account, and see where your traffic actually leaves.",
  /** What the download is, in the order someone deciding would ask. */
  facts: ["Windows 10 and 11, 64-bit", "One file, under 1 MB"],
} as const

/**
 * One row per VPN: what Gate can do with it, how, and when Windows will ask
 * for an administrator. The last two are the questions a careful person asks
 * before letting one program touch four others.
 */
export const vpns = [
  {
    label: "WARP",
    description:
      "Connect, disconnect, and switch between Zero Trust organizations. Each one keeps its own sign-in.",
    facts: ["Through warp-cli", "Administrator: to change the list of organizations"],
  },
  {
    label: "WireGuard",
    description:
      "Start and stop tunnels, and add one from a .conf file. Script lines in the file are left out.",
    facts: [
      "Through each tunnel's Windows service",
      "Administrator: once, then to add or remove a tunnel",
    ],
  },
  {
    label: "Tailscale",
    description: "Connect, disconnect, and switch between the accounts signed in on this PC.",
    facts: ["Through tailscale", "Administrator: never"],
  },
  {
    label: "Windows VPN",
    description: "Connect and disconnect the VPN entries set up in Windows Settings.",
    facts: ["Through rasdial", "Administrator: never"],
  },
] as const

export const glance = [
  {
    title: "One list",
    description:
      "Every organization, tunnel, account and VPN entry, each with its state, or the reason it failed in plain words.",
  },
  {
    title: "One at a time, if you want",
    description:
      "A switch can turn the others off first and put them back if the new connection fails. Off by default.",
  },
  {
    title: "From the tray",
    description:
      "Closing the window leaves Gate in the tray, where the same list switches without opening it.",
  },
  {
    title: "Statistics",
    description:
      "For each connected VPN: its speed now and over the last two minutes, how much went through, and the tunnel's address and DNS. Nothing is saved or sent.",
  },
  {
    title: "Off means off",
    description:
      "Turn the tray off and closing the window ends Gate. It starts with Windows only if you ask it to.",
  },
  {
    title: "Quiet in the background",
    description:
      "In the tray it reads nothing on a timer. It waits for Windows to say that a route changed.",
  },
] as const

export const requirements = {
  windows: "Windows 10 version 2004 or later, or Windows 11, 64-bit.",
  /** Gate drives these; it does not include them. */
  apps: [
    {
      name: "Cloudflare WARP",
      url: "https://developers.cloudflare.com/cloudflare-one/team-and-resources/devices/cloudflare-one-client/download/",
    },
    { name: "WireGuard", url: "https://www.wireguard.com/install/" },
    { name: "Tailscale", url: "https://tailscale.com/download/windows" },
  ],
} as const

export const security = [
  {
    title: "It never runs as administrator",
    description:
      "For six fixed steps it starts a second copy through the Windows administrator prompt. That copy checks every argument again and asks you to confirm, in a window other programs cannot answer for you.",
  },
  {
    title: "It runs only the real VPN apps",
    description:
      "A VPN app is started only if its file carries a valid signature from that app's publisher.",
  },
  {
    title: "It keeps no secrets",
    description:
      "No keys, tokens or passwords. A WireGuard config is read to show you what it would do, then wiped from memory.",
  },
  {
    title: "It sends nothing",
    description:
      "No account, no telemetry, no update check. One request leaves the PC, and only when you press Check public IP: to cloudflare.com, which then sees your address.",
  },
] as const

/** Shown only while the code can actually be read without signing in. */
export const openSource = {
  title: "It is small enough to read",
  description: "Open source under MIT. Its only dependencies are Microsoft's own windows-rs crates.",
  license: "MIT",
} as const

/** Said as plainly as the features, because a VPN tool that hides these is the dangerous kind. */
export const limits = [
  {
    title: "No kill switch",
    description:
      "While you switch from one VPN to another, traffic uses your normal connection for a few seconds. Gate adds no firewall rules.",
  },
  {
    title: "It observes, it does not test",
    description:
      "The Security page reads Windows' routing table and DNS settings. Green means nothing was seen going around the VPN, not a guarantee.",
  },
  {
    title: "Not code-signed yet",
    description:
      "Windows shows “Unknown publisher” when Gate asks for administrator rights, so check a download before you open it.",
  },
  {
    title: "Your programs share what you were given",
    description:
      "Once you let your account start and stop WireGuard tunnels, any program running as you can do the same.",
  },
] as const
