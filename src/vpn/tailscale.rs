//! Tailscale through its command line, including its own multi-account switching.

use std::path::Path;
use std::time::Duration;

use super::{ACTION, Kind, Profile, QUERY, State, argument};
use crate::system::Res;
use crate::system::json::{self, Json};
use crate::system::proc::run;

#[derive(Clone, Debug)]
pub struct Account {
    id: String,
    nickname: String,
    tailnet: String,
    account: String,
    selected: bool,
}

pub fn accounts(exe: &Path) -> Vec<Account> {
    let listed = run(exe, &["switch", "--list", "--json"], QUERY).and_then(|o| o.into_result()).ok();
    listed.and_then(|text| json::parse(&text)).map(|list| read_accounts(&list)).unwrap_or_default()
}

fn read_accounts(list: &Json) -> Vec<Account> {
    let text = |item: &Json, key| item.get(key).text().unwrap_or_default();
    list.items()
        .iter()
        .map(|item| Account {
            id: text(item, "id"),
            nickname: text(item, "nickname"),
            tailnet: text(item, "tailnet"),
            account: text(item, "account"),
            selected: item.get("selected").flag(),
        })
        .filter(|account| !account.id.is_empty())
        .collect()
}

fn status(exe: &Path) -> Res<Json> {
    // The command exits with an error while Tailscale is stopped, yet still prints the state.
    let out = run(exe, &["status", "--json", "--peers=false"], QUERY)?;
    match json::parse(&out.stdout) {
        Some(status) => Ok(status),
        None => Err(out.into_result().err().unwrap_or_else(|| "Could not read Tailscale's answer".into())),
    }
}

/// Whether Tailscale is meant to be connected, whatever state it has reached. Asked only when
/// its state does not say, since it costs one more run of the command line.
fn wanted(exe: &Path) -> Option<bool> {
    let prefs = run(exe, &["debug", "prefs"], QUERY).and_then(|o| o.into_result()).ok()?;
    wanted_in(&json::parse(&prefs)?)
}

/// Nothing unless the answer is there and is a plain yes or no: a reply this cannot read must
/// not turn "connecting" into "off".
fn wanted_in(prefs: &Json) -> Option<bool> {
    match prefs.get("WantRunning").display()?.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// `wanted` answers whether Tailscale is meant to be connected, and is asked only if needed.
fn state_of(status: &Json, wanted: impl FnOnce() -> Option<bool>) -> State {
    let health: Vec<String> = status.get("Health").items().iter().filter_map(Json::text).collect();
    match status.get("BackendState").text().as_deref() {
        Some("Running") => State::On,
        Some("Stopped") => State::Off,
        Some("Starting") => State::Busy,
        Some("NeedsLogin") => State::Login,
        Some("NeedsMachineAuth") => State::Failed("Waiting for the tailnet admin to approve this device".into()),
        Some("InUseOtherUser") => State::Failed("In use by another Windows account".into()),
        // No state yet: Tailscale's service has not finished starting, which it also says while
        // it is switched off and something keeps it from its servers. Switched off is off,
        // whatever else is wrong; only one that is meant to be on is connecting, or failing.
        _ if wanted() == Some(false) => State::Off,
        _ if health.iter().any(|h| h.contains("forbidden by its access permissions")) => {
            State::Failed("A firewall blocks the connection to Tailscale's servers".into())
        }
        // Tailscale's own word for "not up yet" is not a failure.
        _ => match health.into_iter().next() {
            Some(first) if !first.contains("is starting") => State::Failed(first),
            _ => State::Busy,
        },
    }
}

pub fn profiles(exe: &Path, accounts: &[Account]) -> Vec<Profile> {
    let state = status(exe).map_or_else(State::Failed, |s| state_of(&s, || wanted(exe)));
    accounts
        .iter()
        .map(|a| Profile {
            kind: Kind::Tailscale,
            id: a.id.clone(),
            name: if a.nickname.is_empty() { &a.account } else { &a.nickname }.clone(),
            detail: a.tailnet.clone(),
            state: if a.selected { state.clone() } else { State::Off },
            locked: false,
        })
        .collect()
}

pub fn connect(exe: &Path, accounts: &[Account], id: &str) -> Res<()> {
    if !accounts.iter().any(|a| a.id == id && a.selected) {
        run(exe, &["switch", argument(id)?], ACTION)?.into_result()?;
    }
    // A bare `up` and nothing else: with any flag at all, even one that sets no preference,
    // Tailscale refuses unless every setting that differs from its default is named again (an
    // exit node, advertised routes). It waits for the control server as long as it is let, so
    // the limit is the one this call runs under.
    run(exe, &["up"], ACTION)?.into_result().map(drop)
}

pub fn disconnect(exe: &Path) -> Res<()> {
    run(exe, &["down"], ACTION)?.into_result().map(drop)
}

pub fn remove(exe: &Path, id: &str) -> Res<()> {
    run(exe, &["switch", "remove", argument(id)?], ACTION)?.into_result().map(drop)
}

/// Begins signing in a new account and returns the page to finish it on.
pub fn login(exe: &Path) -> Res<String> {
    // The command itself waits for the sign-in to complete. The daemon carries on without it, so
    // only the link matters here.
    let printed = match run(exe, &["login", "--timeout=8s"], Duration::from_secs(12)) {
        Ok(out) => find_login_url(&out.stderr).or_else(|| find_login_url(&out.stdout)),
        Err(_) => None,
    };
    printed
        .or_else(|| find_login_url(&status(exe).ok()?.get("AuthURL").text()?))
        .ok_or_else(|| "Tailscale gave no sign-in link. Check the internet connection".into())
}

fn find_login_url(text: &str) -> Option<String> {
    text.split_whitespace().find(|word| word.starts_with("https://login.tailscale.com/")).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state when Tailscale is meant to be connected.
    fn state(text: &str) -> State {
        state_of(&json::parse(text).unwrap(), || Some(true))
    }

    #[test]
    fn switched_off_is_off_even_while_tailscale_says_it_is_starting() {
        let starting = json::parse(r#"{"BackendState":"NoState","Health":["Tailscale is starting. Please wait."]}"#).unwrap();
        assert_eq!(state_of(&starting, || Some(false)), State::Off);
        // Off stays off when the reason it could not start anyway is known.
        let blocked = json::parse(r#"{"BackendState":"NoState","Health":["connectex: forbidden by its access permissions."]}"#).unwrap();
        assert_eq!(state_of(&blocked, || Some(false)), State::Off);
        assert!(matches!(state_of(&blocked, || None), State::Failed(_)));
        assert_eq!(state_of(&starting, || Some(true)), State::Busy);
        // With no answer, it stays what Tailscale itself reported.
        assert_eq!(state_of(&starting, || None), State::Busy);
        // A state that already says enough is not asked about.
        let running = json::parse(r#"{"BackendState":"Running"}"#).unwrap();
        assert_eq!(state_of(&running, || panic!("asked without need")), State::On);

        let prefs = |text| wanted_in(&json::parse(text).unwrap());
        assert_eq!(prefs(r#"{"ControlURL":"https://controlplane.tailscale.com","WantRunning":false}"#), Some(false));
        assert_eq!(prefs(r#"{"WantRunning":true}"#), Some(true));
        assert_eq!(prefs(r#"{"WantRunning":null}"#), None);
        assert_eq!(prefs(r#"{"Hostname":"pc"}"#), None);
    }

    #[test]
    fn firewall_block_is_reported_as_a_failure() {
        let blocked = state(
            r#"{"BackendState":"NoState","Health":["dial tcp: connectex: An attempt was made to access a socket in a way forbidden by its access permissions."]}"#,
        );
        assert!(matches!(blocked, State::Failed(m) if m.contains("firewall")));
        assert_eq!(state(r#"{"BackendState":"NoState","Health":null}"#), State::Busy);
        assert_eq!(state(r#"{"BackendState":"NoState","Health":["Tailscale is starting. Please wait."]}"#), State::Busy);
        assert_eq!(state(r#"{"BackendState":"Running","AuthURL":""}"#), State::On);
    }

    #[test]
    fn accounts_are_read_from_the_switch_list() {
        let list = json::parse(
            r#"[{"id":"a1","nickname":"","tailnet":"example.ts.net","account":"me@github","selected":true},{"nickname":"no id"}]"#,
        )
        .unwrap();
        let accounts = read_accounts(&list);
        assert_eq!(accounts.len(), 1);
        assert!(accounts[0].selected && accounts[0].account == "me@github");
    }

    #[test]
    fn only_tailscale_login_links_are_accepted() {
        let text = "To authenticate, visit:\n\n\thttps://login.tailscale.com/a/abc123\n";
        assert_eq!(find_login_url(text).unwrap(), "https://login.tailscale.com/a/abc123");
        assert_eq!(find_login_url("https://login.tailscale.com.evil.example/a"), None);
    }
}
