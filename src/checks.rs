//! Turns what was read from the system into findings a person can act on. Each one states only
//! what was observed.

use std::time::Duration;

use crate::shell::install;
use crate::system::net::Net;
use crate::system::proc::run;
use crate::system::trust::Client;
use crate::system::{self, Res};
use crate::vpn::{Profile, State};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Ok,
    Info,
    Warn,
    Bad,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Check {
    pub level: Level,
    pub title: &'static str,
    pub detail: String,
}

fn check(level: Level, title: &'static str, detail: impl Into<String>) -> Check {
    Check { level, title, detail: detail.into() }
}

/// Where internet traffic goes, as one line for the top of the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Internet traffic leaves through a VPN and nothing was seen going around it.
    Covered,
    /// Through a VPN, with something going around it.
    Leaking,
    /// A VPN is on but carries only its own networks.
    Split,
    Open,
}

impl Verdict {
    pub fn headline(self) -> &'static str {
        match self {
            Self::Covered => "Internet goes through a VPN",
            Self::Leaking => "Some traffic goes around the VPN",
            Self::Split => "A VPN is on, internet stays direct",
            Self::Open => "No VPN on internet traffic",
        }
    }
}

pub fn verdict(net: &Net, profiles: &[Profile]) -> Verdict {
    if net.v4().is_some_and(|a| a.vpn.is_some()) {
        let bypass = ipv6(net).level == Level::Bad || dns(net).level == Level::Bad;
        if bypass { Verdict::Leaking } else { Verdict::Covered }
    } else if profiles.iter().any(|p| p.state == State::On) {
        Verdict::Split
    } else {
        Verdict::Open
    }
}

pub fn all(net: &Net, profiles: &[Profile], clients: &[&Client]) -> Vec<Check> {
    let mut out = vec![route(net, profiles), ipv6(net), dns(net), conflicts(profiles)];
    out.extend(clients.iter().filter(|c| c.installed()).map(|c| match c.verdict() {
        Ok(()) => check(Level::Ok, c.name, format!("Signed by {}", c.publisher())),
        Err(why) => check(Level::Bad, c.name, format!("{why}. It will not be run")),
    }));
    out.extend([firewall(), tunnel_scripts(), app_location()]);
    out
}

fn route(net: &Net, profiles: &[Profile]) -> Check {
    const TITLE: &str = "Internet route";
    match net.v4() {
        None => check(Level::Info, TITLE, "No IPv4 internet connection"),
        Some(a) if a.vpn.is_some() => check(Level::Ok, TITLE, format!("Through {}", a.name)),
        Some(a) if profiles.iter().any(|p| p.state == State::On) => {
            check(Level::Info, TITLE, format!("Through {}. The VPN that is on carries only its own networks", a.name))
        }
        Some(a) => check(Level::Warn, TITLE, format!("Through {}, with no VPN", a.name)),
    }
}

fn ipv6(net: &Net) -> Check {
    const TITLE: &str = "IPv6";
    let covered = net.v4().is_some_and(|a| a.vpn.is_some());
    match net.v6() {
        None => check(Level::Ok, TITLE, "No IPv6 route out"),
        Some(a) if a.vpn.is_some() => check(Level::Ok, TITLE, format!("Through {}", a.name)),
        Some(a) if covered => check(Level::Bad, TITLE, format!("Leaves through {}, outside the VPN", a.name)),
        Some(a) => check(Level::Info, TITLE, format!("Through {}", a.name)),
    }
}

fn dns(net: &Net) -> Check {
    const TITLE: &str = "DNS";
    let outside: Vec<String> = net.dns.iter().filter(|d| !d.private).map(|d| format!("{} ({})", d.server, d.adapter)).collect();
    let covered = net.v4().is_some_and(|a| a.vpn.is_some());
    if net.dns.is_empty() {
        check(Level::Info, TITLE, "No DNS server found")
    } else if outside.is_empty() {
        let list: Vec<_> = net.dns.iter().map(|d| d.server.to_string()).collect();
        check(Level::Ok, TITLE, format!("Through a VPN or a resolver on this PC: {}", list.join(", ")))
    } else if covered {
        check(Level::Bad, TITLE, format!("Can leave outside the VPN: {}", outside.join(", ")))
    } else {
        check(Level::Info, TITLE, format!("Outside any VPN: {}", outside.join(", ")))
    }
}

fn conflicts(profiles: &[Profile]) -> Check {
    const TITLE: &str = "Conflicts";
    let on: Vec<_> = profiles.iter().filter(|p| p.active()).map(|p| p.name.as_str()).collect();
    let failed: Vec<_> = profiles
        .iter()
        .filter_map(|p| match &p.state {
            State::Failed(why) => Some(format!("{}: {why}", p.kind.label())),
            _ => None,
        })
        .collect();
    if !failed.is_empty() {
        check(Level::Warn, TITLE, failed.join(". "))
    } else if on.len() > 1 {
        check(Level::Info, TITLE, format!("{} are on together. If something stops working, keep one", on.join(", ")))
    } else {
        check(Level::Ok, TITLE, "None")
    }
}

fn firewall() -> Check {
    const TITLE: &str = "Windows Firewall";
    const BASE: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy";
    let off: Vec<&str> = [("StandardProfile", "Private"), ("PublicProfile", "Public"), ("DomainProfile", "Domain")]
        .into_iter()
        .filter(|(key, _)| system::reg_dword(&format!(r"{BASE}\{key}"), "EnableFirewall") == Some(0))
        .map(|(_, name)| name)
        .collect();
    if off.is_empty() {
        check(Level::Ok, TITLE, "On")
    } else {
        check(Level::Warn, TITLE, format!("Off for these networks: {}", off.join(", ")))
    }
}

fn tunnel_scripts() -> Check {
    const TITLE: &str = "Tunnel scripts";
    match system::reg_dword(r"Software\WireGuard", "DangerousScriptExecution") {
        Some(1) => check(Level::Bad, TITLE, "Allowed: a WireGuard config can run commands as the system account"),
        _ => check(Level::Ok, TITLE, "Not allowed"),
    }
}

/// Gate asks for administrator rights now and then, so nothing without those rights should be
/// able to replace its file.
fn app_location() -> Check {
    const TITLE: &str = "Rinci Gate";
    if system::is_elevated() {
        check(Level::Warn, TITLE, "Running as administrator, which it does not need. Open it the normal way")
    } else if install::is_installed_copy() {
        check(Level::Ok, TITLE, "Installed in Program Files, running without administrator rights")
    } else {
        check(Level::Warn, TITLE, "Not installed, so another program could replace its file")
    }
}

/// How the connection looks to a server on the internet.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Outside {
    pub ip: String,
    pub country: String,
    pub warp: bool,
}

/// Asks Cloudflare which address this PC arrives from. Runs only on request, since it tells a
/// third party that the question was asked.
pub fn outside() -> Res<Outside> {
    let args = ["--disable", "--silent", "--show-error", "--fail", "--proto", "=https", "--max-time", "8", "https://www.cloudflare.com/cdn-cgi/trace"];
    let out = run(&system::system32().join("curl.exe"), &args, Duration::from_secs(10))?;
    parse_trace(&out.into_result()?).ok_or_else(|| "Could not read Cloudflare's answer".into())
}

/// Only an address that reads as one and a two-letter country go on screen: the answer comes
/// from the network.
fn parse_trace(text: &str) -> Option<Outside> {
    let get = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
    let ip = get("ip")?.parse::<std::net::IpAddr>().ok()?.to_string();
    let country = get("loc").filter(|loc| loc.len() == 2 && loc.bytes().all(|b| b.is_ascii_alphabetic()))?.to_ascii_uppercase();
    Some(Outside { ip, country, warp: get("warp").is_some_and(|w| w != "off") })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::net::{Adapter, Dns};
    use crate::vpn::Kind;

    fn net(v4: Option<Kind>, v6: Option<Option<Kind>>, dns_private: bool) -> Net {
        let mut n = Net::default();
        n.adapters.push(Adapter::fake(v4));
        n.internet_v4 = Some(0);
        if let Some(v6) = v6 {
            n.adapters.push(Adapter::fake(v6));
            n.internet_v6 = Some(1);
        }
        n.dns.push(Dns { server: [192, 168, 1, 1].into(), adapter: "Wi-Fi".into(), private: dns_private });
        n
    }

    fn one(state: State) -> Vec<Profile> {
        vec![Profile { kind: Kind::WireGuard, id: "t".into(), name: "t".into(), detail: String::new(), state, locked: false }]
    }

    #[test]
    fn covered_only_when_nothing_goes_around_the_vpn() {
        let warp = Some(Kind::Warp);
        assert_eq!(verdict(&net(warp, None, true), &[]), Verdict::Covered);
        assert_eq!(verdict(&net(warp, Some(warp), true), &[]), Verdict::Covered);
        assert_eq!(verdict(&net(warp, Some(None), true), &[]), Verdict::Leaking);
        assert_eq!(verdict(&net(warp, None, false), &[]), Verdict::Leaking);
    }

    #[test]
    fn a_vpn_that_carries_no_internet_is_not_called_protection() {
        let n = net(None, None, false);
        assert_eq!(verdict(&n, &one(State::On)), Verdict::Split);
        assert_eq!(verdict(&n, &one(State::Off)), Verdict::Open);
        assert_eq!(verdict(&n, &one(State::Failed("x".into()))), Verdict::Open);
    }

    #[test]
    fn trace_is_parsed() {
        let t = "fl=1\nip=203.0.113.7\nts=1\nloc=ID\nwarp=plus\ngateway=on\n";
        assert_eq!(parse_trace(t), Some(Outside { ip: "203.0.113.7".into(), country: "ID".into(), warp: true }));
        assert_eq!(parse_trace("<html>"), None);
    }
}
