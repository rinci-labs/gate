//! WireGuard tunnels, one Windows service each.
//!
//! The configs are encrypted for the system account and stay unreadable to this app. What it
//! holds, once granted, is permission to start and stop the services.
//! <https://github.com/WireGuard/wireguard-windows/blob/master/docs/enterprise.md>

use std::path::PathBuf;
use std::time::Duration;

use super::{Kind, Profile, State};
use crate::system::service::{self, Status};
use crate::system::{Res, Secret, program_files};

pub const SERVICE_PREFIX: &str = "WireGuardTunnel$";
/// Far more than a real config; bounds what the elevated copy will read.
pub const MAX_CONF: u64 = 64 * 1024;

pub fn service_name(tunnel: &str) -> String {
    format!("{SERVICE_PREFIX}{tunnel}")
}

pub fn config_dir() -> PathBuf {
    program_files().join(r"WireGuard\Data\Configurations")
}

/// `known` are tunnels seen before: WireGuard's own app deletes the service of a tunnel it
/// turns off, and its config folder cannot be listed without administrator rights.
pub fn profiles(known: &[String]) -> Vec<Profile> {
    let mut found = service::list(SERVICE_PREFIX).unwrap_or_default();
    for name in known {
        if !found.iter().any(|(n, _)| n == name) {
            found.push((name.clone(), Status::Stopped));
        }
    }
    found.sort_by_key(|(name, _)| name.to_lowercase());
    found
        .into_iter()
        .map(|(name, status)| Profile {
            kind: Kind::WireGuard,
            locked: !service::can_control(&service_name(&name)),
            state: match status {
                Status::Running => State::On,
                Status::Stopped => State::Off,
                Status::Changing => State::Busy,
            },
            detail: "Tunnel".into(),
            id: name.clone(),
            name,
        })
        .collect()
}

pub fn connect(name: &str) -> Res<()> {
    service::start(&service_name(name))
}

pub fn disconnect(name: &str) -> Res<()> {
    service::stop(&service_name(name), Duration::from_secs(15))
}

/// WireGuard's own rules for tunnel names (`conf/name.go`).
pub fn valid_name(name: &str) -> bool {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let stem = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let numbered = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9'));
    (1..=32).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_=+.-".contains(&b))
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !RESERVED.contains(&stem.as_str())
        && !numbered("COM")
        && !numbered("LPT")
}

/// A checked config. Everything but `text` is safe to show.
pub struct Conf {
    /// The config to store, without its script lines.
    pub text: Secret,
    pub endpoints: Vec<String>,
    pub dns: Vec<String>,
    /// Every network the tunnel would carry (the peers' AllowedIPs).
    pub routes: Vec<String>,
    /// Script lines left out. They would run as the system account.
    pub scripts: usize,
}

/// Longest a value from the file is shown, and how many of a list.
const SHOWN_CHARS: usize = 64;
const SHOWN_ITEMS: usize = 4;

/// A value from the file, made safe to put in front of the user: plain printable ASCII only, so
/// it cannot start a new line, reverse the text around it, or run on forever.
fn shown(value: &str) -> String {
    // No spaces either: a run of them could push the rest of a value onto a line of its own.
    let mut out: String = value.chars().take(SHOWN_CHARS).map(|c| if c.is_ascii_graphic() { c } else { '?' }).collect();
    if value.chars().nth(SHOWN_CHARS).is_some() {
        out.push('…');
    }
    out
}

fn listed(items: &[String], none: &str) -> String {
    match items {
        [] => none.to_owned(),
        _ if items.len() > SHOWN_ITEMS => format!("{}, and {} more", items[..SHOWN_ITEMS].join(", "), items.len() - SHOWN_ITEMS),
        _ => items.join(", "),
    }
}

/// The share of all IPv4 or all IPv6 addresses from which a tunnel's routes count as a large
/// part of the internet: as much as one /6. Every private range together is a third of that for
/// IPv4 and half of it for IPv6; a default route, whole or cut into pieces, is far more.
const WIDE_SHARE: f64 = 1.0 / 64.0;

/// Whether a route is IPv6, and how many leading bits it fixes. None if it cannot be read.
fn prefix(route: &str) -> Option<(bool, i32)> {
    let (address, length) = route.split_once('/').map_or((route, None), |(address, length)| (address, Some(length)));
    let v6 = address.contains(':');
    let whole = if v6 { 128 } else { 32 };
    match length {
        None => Some((v6, whole)),
        Some(length) => length.parse::<i32>().ok().filter(|bits| (0..=whole).contains(bits)).map(|bits| (v6, bits)),
    }
}

impl Conf {
    /// Whether the tunnel would carry a large part of the PC's internet traffic: its routes add
    /// up to enough of the address space, however they are cut, or one of them cannot be read.
    pub fn takes_internet(&self) -> bool {
        let (mut v4, mut v6) = (0.0, 0.0);
        for route in &self.routes {
            match prefix(route) {
                None => return true,
                // Overlapping routes are counted twice, which only errs towards the warning.
                Some((false, bits)) => v4 += 0.5f64.powi(bits),
                Some((true, bits)) => v6 += 0.5f64.powi(bits),
            }
        }
        v4 >= WIDE_SHARE || v6 >= WIDE_SHARE
    }

    /// What the user is shown before the tunnel is added.
    pub fn summary(&self) -> Vec<(&'static str, String)> {
        let traffic = if self.takes_internet() {
            "All or a large part of internet traffic".to_owned()
        } else if self.routes.len() > SHOWN_ITEMS {
            // The line above names only the first few, so it must not read as the whole list.
            format!("Only the {} networks in the file, not all of them shown here", self.routes.len())
        } else {
            "Only the networks above".to_owned()
        };
        let mut out = vec![
            ("Server", listed(&self.endpoints, "Not named")),
            ("DNS", listed(&self.dns, "Same as the system")),
            ("Networks", listed(&self.routes, "None")),
            ("Traffic", traffic),
        ];
        if self.scripts > 0 {
            out.push(("Scripts", format!("{} lines left out; they will not run", self.scripts)));
        }
        out
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Section {
    None,
    Interface,
    Peer,
}

/// Checks a config and takes out its script lines. No part of the file is ever copied into an
/// error message or an ordinary string except the values `shown` cleans: the file holds a key.
pub fn parse_conf(raw: &str) -> Res<Conf> {
    const SCRIPTS: [&str; 4] = ["preup", "postup", "predown", "postdown"];
    let raw = raw.trim_start_matches('\u{feff}');
    let mut conf =
        Conf { text: Secret::with_capacity(raw.len() + 1), endpoints: Vec::new(), dns: Vec::new(), routes: Vec::new(), scripts: 0 };
    let (mut section, mut interfaces, mut peers) = (Section::None, 0, 0);
    let (mut private_key, mut public_keys) = (false, 0);
    // Where the current peer's server is in `conf.endpoints`: WireGuard uses the last Endpoint
    // line of a peer, so only that one is shown.
    let mut endpoint = None;

    for line in raw.lines() {
        // A carriage return on its own, or any other control character, would let what Gate
        // reads as one line be several lines to WireGuard.
        if line.chars().any(|c| c.is_control() && c != '\t') {
            return Err("A line is not in WireGuard's format".into());
        }
        let body = line.split('#').next().unwrap_or_default().trim();
        if body.starts_with('[') {
            section = if body.eq_ignore_ascii_case("[interface]") {
                interfaces += 1;
                Section::Interface
            } else if body.eq_ignore_ascii_case("[peer]") {
                peers += 1;
                endpoint = None;
                Section::Peer
            } else {
                return Err("The file has a section that is neither [Interface] nor [Peer]".into());
            };
        } else if let Some((key, value)) = body.split_once('=') {
            let (key, value) = (key.trim(), value.trim());
            let is = |name: &str| key.eq_ignore_ascii_case(name);
            let list = || value.split(',').map(str::trim).filter(|item| !item.is_empty()).map(shown);
            if section == Section::None {
                return Err("The file does not start with [Interface]".into());
            }
            if SCRIPTS.iter().any(|name| is(name)) {
                conf.scripts += 1;
                continue;
            }
            match section {
                Section::Interface if is("privatekey") => private_key = valid_key(value),
                Section::Interface if is("dns") => conf.dns.extend(list()),
                Section::Peer if is("publickey") && valid_key(value) => public_keys += 1,
                Section::Peer if is("endpoint") => match endpoint {
                    Some(at) => conf.endpoints[at] = shown(value),
                    None => {
                        endpoint = Some(conf.endpoints.len());
                        conf.endpoints.push(shown(value));
                    }
                },
                Section::Peer if is("allowedips") => conf.routes.extend(list()),
                _ => {}
            }
        } else if !body.is_empty() {
            return Err("A line is not in WireGuard's format".into());
        }
        // The buffer was sized for the whole file, so this always fits.
        conf.text.push_str(line);
        conf.text.push_str("\n");
    }

    if interfaces != 1 {
        return Err("There must be exactly one [Interface] section".into());
    }
    if !private_key {
        return Err("PrivateKey is missing or not valid".into());
    }
    if peers == 0 || public_keys != peers {
        return Err("Every [Peer] needs a valid PublicKey".into());
    }
    Ok(conf)
}

/// 32 bytes in base64: 43 characters and one `=`.
fn valid_key(s: &str) -> bool {
    s.len() == 44 && s.ends_with('=') && s.bytes().take(43).all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    fn conf(interface: &str, peer: &str) -> String {
        format!("[Interface]\nPrivateKey = {KEY}\n{interface}\n[Peer]\nPublicKey = {KEY}\n{peer}\n")
    }

    #[test]
    fn scripts_are_dropped_and_the_rest_is_kept() {
        let c = parse_conf(&conf(
            "DNS = 1.1.1.1, 1.0.0.1\nPostUp = calc.exe\n  predown=evil",
            "AllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = vpn.example:51820 # home",
        ))
        .unwrap();
        assert_eq!(c.scripts, 2);
        assert!(!c.text.contains("calc") && !c.text.contains("evil"));
        assert!(c.text.contains("PrivateKey") && c.text.contains("AllowedIPs"));
        assert!(c.text.ends_with("AllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = vpn.example:51820 # home\n"));
        assert_eq!(c.dns, ["1.1.1.1", "1.0.0.1"]);
        assert_eq!(c.endpoints, ["vpn.example:51820"]);
        assert_eq!(c.routes, ["0.0.0.0/0", "::/0"]);
    }

    #[test]
    fn a_tunnel_that_takes_the_internet_is_called_that_however_it_is_split() {
        let takes = |allowed: &str| parse_conf(&conf("", &format!("AllowedIPs = {allowed}"))).unwrap().takes_internet();
        for wide in ["0.0.0.0/0", "::/0", "0.0.0.0/1, 128.0.0.0/1", "0.0.0.0/2,64.0.0.0/2,128.0.0.0/1", "2000::/3", "10.0.0.0/x"] {
            assert!(takes(wide), "{wide}");
        }
        for narrow in ["10.0.0.0/8", "192.168.1.0/24, fd00::/64", "10.8.0.1", "fc00::/7, fe80::/10", ""] {
            assert!(!takes(narrow), "{narrow}");
        }
    }

    #[test]
    fn what_is_shown_cannot_carry_a_key_or_fake_a_line() {
        let c = parse_conf(&conf("PostUp = x", "Endpoint = vpn.example:51820")).unwrap();
        let text: String = c.summary().into_iter().map(|(k, v)| format!("{k}{v}")).collect();
        assert!(!text.contains(KEY) && text.contains("vpn.example") && text.contains("1 lines left out"));

        // Right-to-left override, a non-ASCII look-alike, and a value far too long.
        let odd = parse_conf(&conf("", &format!("Endpoint = a\u{202e}b\u{0430}:1\nAllowedIPs = {}", "1".repeat(200)))).unwrap();
        assert_eq!(odd.endpoints, ["a?b?:1"]);
        assert_eq!(odd.routes[0].chars().count(), SHOWN_CHARS + 1);
        let many = parse_conf(&conf("", "AllowedIPs = 1.1.1.1,2.2.2.2,3.3.3.3,4.4.4.4,5.5.5.5,6.6.6.6")).unwrap();
        assert!(many.summary()[2].1.ends_with("4.4.4.4, and 2 more"));
    }

    #[test]
    fn an_error_never_repeats_the_file() {
        // With only carriage returns the whole file is one "line", key included.
        let one_line = conf("", "").replace('\n', "\r");
        for bad in [one_line, format!("[{KEY}]\n"), format!("{KEY}\n"), format!("[Interface]\nPrivateKey = {KEY}\n[Peer]\n{KEY}\n")] {
            let error = parse_conf(&bad).err().expect("refused");
            assert!(!error.contains(KEY) && !error.contains("AAAA"), "{error}");
        }
    }

    #[test]
    fn broken_configs_are_refused() {
        let ok = conf("", "");
        assert!(parse_conf(&format!("\u{feff}{ok}")).is_ok());
        for bad in [
            "".to_owned(),
            "hello".to_owned(),
            format!("PrivateKey = {KEY}\n{ok}"),
            ok.replace("[Peer]", "[Pear]"),
            ok.replacen(KEY, "short", 1),
            format!("{ok}[Peer]\nEndpoint = a:1\n"),
            format!("[Interface]\nPrivateKey = {KEY}\n"),
        ] {
            assert!(parse_conf(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn many_small_routes_that_add_up_to_the_internet_are_called_that() {
        let slices: Vec<String> = (1..=255).map(|n| format!("{n}.0.0.0/8")).collect();
        let sliced = parse_conf(&conf("", &format!("AllowedIPs = 10.0.0.0/8, {}", slices.join(", ")))).unwrap();
        assert!(sliced.takes_internet(), "no one route is wide, together they are everything");
        assert!(sliced.summary().iter().any(|(name, value)| *name == "Traffic" && value.starts_with("All or a large part")));

        let office =
            parse_conf(&conf("", "AllowedIPs = 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 100.64.0.0/10, fd00::/8, 10.9.8.7")).unwrap();
        assert!(!office.takes_internet());
        // Six networks, four of them named: the line under them must not read as the whole list.
        let traffic = office.summary().into_iter().find(|(name, _)| *name == "Traffic").unwrap().1;
        assert_eq!(traffic, "Only the 6 networks in the file, not all of them shown here");

        for wide in ["0.0.0.0/1", "128.0.0.0/2, 64.0.0.0/2", "2000::/3", "::/0", "10.0.0.0/x", "10.0.0.0/33"] {
            assert!(parse_conf(&conf("", &format!("AllowedIPs = {wide}"))).unwrap().takes_internet(), "{wide}");
        }
    }

    #[test]
    fn a_peer_is_shown_with_the_server_wireguard_will_use() {
        let two = format!("Endpoint = decoy.example:1\nEndpoint = real.example:2\n[Peer]\nPublicKey = {KEY}\nEndpoint = other.example:3");
        assert_eq!(parse_conf(&conf("", &two)).unwrap().endpoints, ["real.example:2", "other.example:3"]);
        // Spaces inside a value cannot push part of it onto a line of its own.
        assert_eq!(parse_conf(&conf("DNS = a   b, 1.1.1.1", "")).unwrap().dns, ["a???b", "1.1.1.1"]);
    }

    #[test]
    fn tunnel_names_follow_wireguard_rules() {
        for good in ["office-2", "a", "home_2", "COM10", "v1.2"] {
            assert!(valid_name(good), "{good}");
        }
        for bad in ["", ".a", "a.", "con", "COM1", "nul.x", "a b", "a$b", r"..\x", &"a".repeat(33)] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
