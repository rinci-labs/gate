//! Preferences, as a plain text file in `%LOCALAPPDATA%\Rinci Gate` that can be read in Notepad.
//! Holds no key, token, or password.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::system::{Res, local_app_data};
use crate::vpn::wireguard;

const FILE: &str = "settings.txt";
/// Longest a profile key is taken from the file; real ones are far shorter.
const MAX_KEY: usize = 256;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Settings {
    /// Connecting one VPN turns the others off. Off at first: many setups run a split tunnel
    /// beside another VPN, and the first click should not take those down unasked.
    pub exclusive: bool,
    /// Closing the window leaves Gate in the tray. When off, closing the window ends Gate and
    /// nothing of it keeps running.
    pub tray: bool,
    /// The Security and Statistics panel is shown beside the list.
    pub panel: bool,
    /// Profiles (by `Profile::key`) that may stay on beside any other.
    pub together: BTreeSet<String>,
    /// Tunnel names seen before. See `wireguard::profiles`.
    pub tunnels: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { exclusive: false, tray: true, panel: true, together: BTreeSet::new(), tunnels: Vec::new() }
    }
}

/// Gate's data folder.
pub fn dir() -> PathBuf {
    local_app_data().join("Rinci Gate")
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read_to_string(dir().join(FILE)).map(|text| Self::parse(&text)).unwrap_or_default()
    }

    /// Writes to a temporary file first and then swaps it in, so the old file survives a crash
    /// mid-write.
    pub fn save(&self) -> Res<()> {
        let dir = dir();
        let temp = dir.join(format!("{FILE}.tmp"));
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&temp, self.text()))
            .and_then(|()| std::fs::rename(&temp, dir.join(FILE)))
            .map_err(|e| format!("Could not save settings: {e}"))
    }

    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else { continue };
            match key {
                "exclusive" => settings.exclusive = value == "yes",
                "tray" => settings.tray = value != "no",
                "panel" => settings.panel = value != "no",
                // The file is the user's to edit, and what it names is shown in the window.
                "together" if value.len() <= MAX_KEY => drop(settings.together.insert(value.to_owned())),
                "tunnel" if wireguard::valid_name(value) && !settings.tunnels.iter().any(|t| t == value) => {
                    settings.tunnels.push(value.to_owned());
                }
                _ => {}
            }
        }
        settings
    }

    fn text(&self) -> String {
        let yes_no = |on| if on { "yes" } else { "no" };
        let mut out =
            format!("exclusive = {}\ntray = {}\npanel = {}\n", yes_no(self.exclusive), yes_no(self.tray), yes_no(self.panel));
        for key in &self.together {
            out.push_str(&format!("together = {key}\n"));
        }
        for tunnel in &self.tunnels {
            out.push_str(&format!("tunnel = {tunnel}\n"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_stays_in_the_tray_unless_told_not_to() {
        assert!(Settings::default().tray && Settings::parse("").tray && Settings::parse("tray = yes").tray);
        let off = Settings::parse("tray = no\npanel = no");
        assert!(!off.tray && !off.panel && Settings::default().panel);
        assert_eq!(Settings::parse(&off.text()), off);
    }

    #[test]
    fn round_trip_and_defaults() {
        let mut settings = Settings { exclusive: true, ..Default::default() };
        settings.together.insert("WARP/Office = main".into());
        settings.tunnels = vec!["home".into(), "office".into()];
        assert_eq!(Settings::parse(&settings.text()), settings);

        assert_eq!(Settings::parse(""), Settings::default());
        assert!(!Settings::parse("exclusive = maybe\nnoise\nunknown = 1\n").exclusive);
        assert!(Settings::parse("exclusive = yes\n").exclusive);
        assert_eq!(Settings::parse("tunnel = a\ntunnel = a\n").tunnels, ["a"]);
    }
}
