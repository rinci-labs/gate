//! Cloudflare WARP through `warp-cli`.
//!
//! Several Zero Trust organizations live in `mdm.xml`, Cloudflare's documented way to switch
//! between them; each keeps its own saved sign-in.
//! <https://developers.cloudflare.com/cloudflare-one/team-and-resources/devices/cloudflare-one-client/deployment/mdm-deployment/switch-organizations/>

use std::path::{Path, PathBuf};

use super::{ACTION, Kind, Profile, QUERY, State, argument};
use crate::system::json::{self, Json};
use crate::system::proc::run;
use crate::system::{Res, program_data};

/// Limit documented by Cloudflare.
const MAX_ORGS: usize = 25;

/// The saved accounts change only through an action, so they are read less often than the
/// connection state.
#[derive(Clone, Default, Debug)]
pub struct Accounts {
    org: Option<String>,
    active: Option<String>,
    labels: Vec<String>,
}

impl Accounts {
    /// The organization in use before any `mdm.xml` existed.
    pub fn unlisted_org(&self) -> Option<&str> {
        if self.labels.is_empty() { self.org.as_deref() } else { None }
    }
}

fn ask(exe: &Path, args: &[&str]) -> Res<Json> {
    let answer = run(exe, args, QUERY)?.into_result()?;
    json::parse(&answer).ok_or_else(|| "Could not read WARP's answer".into())
}

/// A configuration's display name, whether it is listed as plain text or as an object.
fn label_of(item: &Json) -> Option<String> {
    item.text().or_else(|| item.get("display_name").text()).or_else(|| item.get("name").text())
}

pub fn accounts(exe: &Path) -> Accounts {
    // Two questions to the daemon, asked side by side.
    let (org, configs) = std::thread::scope(|scope| {
        let org = scope.spawn(|| ask(exe, &["-j", "registration", "organization"]).ok()?.get("organization").text());
        let configs = ask(exe, &["-j", "mdm", "get-configs"]).ok();
        (org.join().ok().flatten(), configs)
    });
    Accounts {
        org,
        active: configs.as_ref().and_then(|c| label_of(&c.get("active"))),
        labels: configs.map(|c| c.get("available").items().iter().filter_map(label_of).collect()).unwrap_or_default(),
    }
}

fn state_of(status: &Json) -> State {
    let reason = status.get("reason").display().unwrap_or_default();
    match status.get("status").text().as_deref() {
        Some("Connected") => State::On,
        Some("Connecting" | "Disconnecting") => State::Busy,
        Some("Disconnected") => State::Off,
        _ if reason.contains("Registration") => State::Login,
        other => State::Failed(if reason.is_empty() { other.unwrap_or("No status").to_owned() } else { reason }),
    }
}

pub fn profiles(exe: &Path, accounts: &Accounts) -> Vec<Profile> {
    let state = match ask(exe, &["-j", "status"]) {
        Ok(status) => state_of(&status),
        Err(e) => State::Failed(e),
    };
    build(accounts, state)
}

fn build(accounts: &Accounts, state: State) -> Vec<Profile> {
    let profile = |id: &str, name: &str, detail: &str, state| Profile {
        kind: Kind::Warp,
        id: id.to_owned(),
        name: name.to_owned(),
        detail: detail.to_owned(),
        state,
        locked: false,
    };
    if accounts.labels.is_empty() {
        return vec![match &accounts.org {
            Some(org) => profile("", org, "Zero Trust", state),
            None => profile("", "WARP", "Personal", state),
        }];
    }
    let mut out: Vec<_> = accounts
        .labels
        .iter()
        .map(|label| {
            let current = accounts.active.as_ref() == Some(label);
            profile(label, label, "Zero Trust", if current { state.clone() } else { State::Off })
        })
        .collect();
    // Connected, yet to none of the listed accounts: say so rather than show everything as off.
    if accounts.active.is_none() && state != State::Off {
        let org = accounts.org.as_deref().unwrap_or("WARP");
        out.insert(0, profile("", org, "Not in the account list", state));
    }
    out
}

pub fn connect(exe: &Path, accounts: &Accounts, id: &str) -> Res<()> {
    if !id.is_empty() && accounts.active.as_deref() != Some(id) {
        run(exe, &["mdm", "set-config", argument(id)?], ACTION)?.into_result()?;
    }
    run(exe, &["connect"], ACTION)?.into_result().map(drop)
}

pub fn disconnect(exe: &Path) -> Res<()> {
    run(exe, &["disconnect"], ACTION)?.into_result().map(drop)
}

/// Starts enrollment for the selected account; the client opens the browser.
pub fn login(exe: &Path) -> Res<()> {
    run(exe, &["registration", "new"], ACTION)?.into_result().map(drop)
}

/// Makes the daemon read `mdm.xml` again.
pub fn reload(exe: &Path) -> Res<()> {
    run(exe, &["mdm", "refresh"], ACTION)?.into_result().map(drop)
}

// --- mdm.xml -------------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub org: String,
    pub label: String,
}

/// A Zero Trust team name. Like `valid_label`, it stays in an alphabet that needs no XML
/// escaping and can never be taken for a command-line option.
pub fn valid_org(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

pub fn valid_label(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !s.ends_with(' ')
}

pub fn mdm_path() -> PathBuf {
    program_data().join(r"Cloudflare\mdm.xml")
}

const HEAD: &str = "<dict>\n  <key>configs</key>\n  <array>\n";
const TAIL: &str = "  </array>\n</dict>\n";

pub fn render(entries: &[Entry]) -> String {
    let mut out = String::from(HEAD);
    for e in entries {
        out.push_str(&format!(
            "    <dict>\n      <key>organization</key>\n      <string>{}</string>\n      \
             <key>display_name</key>\n      <string>{}</string>\n    </dict>\n",
            e.org, e.label
        ));
    }
    out + TAIL
}

/// Reads back what [`render`] wrote. A file with anything else in it belongs to an
/// administrator and yields `None`, so it is never overwritten.
pub fn parse(text: &str) -> Option<Vec<Entry>> {
    let strings: Vec<&str> =
        text.lines().filter_map(|l| l.trim().strip_prefix("<string>")?.strip_suffix("</string>")).collect();
    let entries: Vec<Entry> =
        strings.as_chunks::<2>().0.iter().map(|&[org, label]| Entry { org: org.to_owned(), label: label.to_owned() }).collect();
    (validate(&entries) && render(&entries) == text).then_some(entries)
}

pub fn validate(entries: &[Entry]) -> bool {
    entries.len() <= MAX_ORGS
        && entries.iter().all(|e| valid_org(&e.org) && valid_label(&e.label))
        && entries.iter().enumerate().all(|(i, e)| entries[..i].iter().all(|p| !p.label.eq_ignore_ascii_case(&e.label)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(org: &str, label: &str) -> Entry {
        Entry { org: org.into(), label: label.into() }
    }

    #[test]
    fn own_file_round_trips_and_foreign_files_are_left_alone() {
        let entries = [entry("northwind", "Northwind"), entry("rinci", "Rinci work")];
        let text = render(&entries);
        assert_eq!(parse(&text).unwrap(), entries);

        let managed = text.replace(
            "    </dict>\n  </array>",
            "      <key>auth_client_id</key>\n      <string>x</string>\n    </dict>\n  </array>",
        );
        assert_ne!(managed, text);
        assert_eq!(parse(&managed), None);
        assert_eq!(parse("<dict><key>organization</key><string>a</string></dict>"), None);
    }

    #[test]
    fn names_cannot_inject_xml_or_options() {
        for bad in ["", "-x", "a<b", "a&b", "a\nb", "x ", "a\"b", &"a".repeat(41)] {
            assert!(!valid_label(bad), "{bad:?}");
        }
        for bad in ["", "-a", "a-", "Org", "a b", "a.b", "a/b"] {
            assert!(!valid_org(bad), "{bad:?}");
        }
        assert!(valid_org("northwind") && valid_label("Northwind 2"));
        assert!(!validate(&[entry("a", "Same"), entry("b", "same")]));
    }

    #[test]
    fn status_maps_to_state() {
        let state = |s: &str| state_of(&json::parse(s).unwrap());
        assert_eq!(state(r#"{"status":"Connected","reason":"NetworkHealthy"}"#), State::On);
        assert_eq!(state(r#"{"status":"Disconnected","reason":{"Manual":1}}"#), State::Off);
        assert_eq!(state(r#"{"status":"Unable","reason":"RegistrationMissing"}"#), State::Login);
        assert_eq!(state(r#"{"status":"Unable","reason":"X"}"#), State::Failed("X".into()));
        assert_eq!(state(r#"{"status":"Odd","reason":null}"#), State::Failed("Odd".into()));
    }

    #[test]
    fn account_labels_are_read_in_either_shape() {
        let configs = json::parse(r#"{"active":{"display_name":"Northwind"},"available":["Northwind",{"name":"Rinci"},7]}"#).unwrap();
        assert_eq!(label_of(&configs.get("active")).as_deref(), Some("Northwind"));
        let labels: Vec<_> = configs.get("available").items().iter().filter_map(label_of).collect();
        assert_eq!(labels, ["Northwind", "Rinci"]);
        let empty = json::parse(r#"{"active":null,"available":[]}"#).unwrap();
        assert_eq!(label_of(&empty.get("active")), None);
    }

    #[test]
    fn only_the_active_account_shows_the_connection() {
        let accounts =
            Accounts { org: Some("northwind".into()), active: Some("Northwind".into()), labels: vec!["Northwind".into(), "Rinci".into()] };
        let states: Vec<_> = build(&accounts, State::On).into_iter().map(|p| p.state).collect();
        assert_eq!(states, [State::On, State::Off]);

        let unknown = Accounts { active: None, ..accounts };
        assert!(build(&unknown, State::On)[0].active());
    }
}
