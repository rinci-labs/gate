//! What every VPN looks like to the rest of the app.

pub mod ras;
pub mod tailscale;
pub mod warp;
pub mod wireguard;

use std::time::Duration;

use crate::system::Res;

/// Status queries answer in milliseconds; this only bounds a daemon that hangs.
const QUERY: Duration = Duration::from_secs(6);
const ACTION: Duration = Duration::from_secs(25);

/// A profile name or ID about to become a command-line argument. The clients report these
/// themselves, but one that reads as an option would turn "connect X" into something else.
fn argument(value: &str) -> Res<&str> {
    if value.is_empty() || value.starts_with(['-', '/']) {
        return Err("This profile's name cannot be passed to its VPN client safely".into());
    }
    Ok(value)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Kind {
    Warp,
    WireGuard,
    Tailscale,
    Windows,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Warp, Self::WireGuard, Self::Tailscale, Self::Windows];

    pub fn label(self) -> &'static str {
        match self {
            Self::Warp => "WARP",
            Self::WireGuard => "WireGuard",
            Self::Tailscale => "Tailscale",
            Self::Windows => "Windows VPN",
        }
    }

    /// One daemon holds one session at a time, so switching profiles replaces the running one.
    pub fn single_session(self) -> bool {
        matches!(self, Self::Warp | Self::Tailscale)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    Off,
    Busy,
    On,
    /// The account has to sign in through the browser.
    Login,
    Failed(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Profile {
    pub kind: Kind,
    /// The name or ID the VPN client knows this profile by.
    pub id: String,
    pub name: String,
    pub detail: String,
    pub state: State,
    /// Starting or stopping it still needs an administrator once.
    pub locked: bool,
}

impl Profile {
    /// Identifies the profile in commands and settings.
    pub fn key(&self) -> String {
        format!("{}/{}", self.kind.label(), self.id)
    }

    pub fn active(&self) -> bool {
        matches!(self.state, State::On | State::Busy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_read_as_options_are_refused() {
        for bad in ["", "/disconnect", "--accept-tos", "-j"] {
            assert!(argument(bad).is_err(), "{bad}");
        }
        assert_eq!(argument("Office VPN"), Ok("Office VPN"));
    }
}
