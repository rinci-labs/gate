//! The few steps that need an administrator.
//!
//! Gate itself never runs elevated. It starts its own exe again through the UAC prompt for
//! exactly one of these steps, and that copy trusts nothing it was started with: every argument
//! is checked again, and whatever changes how the PC connects is described in a question the
//! elevated copy asks itself. A program without administrator rights can start this exe with
//! any arguments, but it can neither answer that question nor change what it says.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{install, prompt};
use crate::system::proc::run;
use crate::system::trust::Client;
use crate::system::{self, Res, Secret, service};
use crate::ui::{Prompt, Tone};
use crate::vpn::{warp, wireguard};

pub const FLAG: &str = "--elevated";

pub enum Op<'a> {
    /// Let this Windows account start and stop every stored tunnel.
    WgGrant,
    WgImport { name: &'a str, path: &'a str },
    WgRemove { name: &'a str },
    /// Replace the list of WARP organizations.
    WarpOrgs(&'a [warp::Entry]),
    Install,
    Uninstall,
}

/// What the user is told after declining, whether at the UAC prompt or at Gate's own question.
pub const CANCELLED: &str = "Cancelled. Nothing was changed";

/// Exit codes of the elevated copy: the only thing it reports back. Deliberately coarse, so
/// that they say nothing about files the caller could not read itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Fail {
    Arguments = 2,
    NotAdmin,
    Declined,
    Account,
    Client,
    Conf,
    Folder,
    NameTaken,
    NotEncrypted,
    Service,
    Managed,
    Write,
    Install,
}

impl Fail {
    const ALL: [Self; 13] = [
        Self::Arguments,
        Self::NotAdmin,
        Self::Declined,
        Self::Account,
        Self::Client,
        Self::Conf,
        Self::Folder,
        Self::NameTaken,
        Self::NotEncrypted,
        Self::Service,
        Self::Managed,
        Self::Write,
        Self::Install,
    ];

    fn message(self) -> &'static str {
        match self {
            Self::Arguments => "The request to the administrator step was not valid",
            Self::NotAdmin => "Windows did not grant administrator rights",
            Self::Declined => CANCELLED,
            Self::Account => "Only a personal Windows account can be given control of tunnels",
            Self::Client => "The VPN app is not installed, or its signature does not match",
            Self::Conf => "The config file is not on this PC's disk, could not be read, or is not valid",
            Self::Folder => "The VPN app's folder is not owned by Windows or its administrators, so nothing was written to it",
            Self::NameTaken => "A tunnel with that name already exists",
            Self::NotEncrypted => "WireGuard did not encrypt the config, so the import was undone",
            Self::Service => "The tunnel's service could not be set up",
            Self::Managed => "WARP's mdm.xml on this PC is managed by an administrator, so it was left alone",
            Self::Write => "A file could not be written",
            Self::Install => "Rinci Gate could not be installed or removed completely",
        }
    }
}

/// Runs `op` behind the UAC prompt.
pub fn request(op: &Op) -> Res<()> {
    let sid = system::user_sid()?;
    let mut args = vec![FLAG];
    match op {
        Op::WgGrant => args.extend(["wg-grant", &sid]),
        Op::WgImport { name, path } => args.extend(["wg-import", &sid, name, path]),
        Op::WgRemove { name } => args.extend(["wg-remove", name]),
        Op::WarpOrgs(entries) => {
            args.push("warp-orgs");
            args.extend(entries.iter().flat_map(|e| [e.org.as_str(), e.label.as_str()]));
        }
        Op::Install => args.push("install"),
        Op::Uninstall => args.extend(["uninstall", &sid]),
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    match system::run_as_admin(&exe, &args)? {
        Some(0) => Ok(()),
        Some(code) => Err(match Fail::ALL.into_iter().find(|f| *f as u32 == code) {
            Some(fail) => fail.message().to_owned(),
            None => format!("The administrator step stopped with code {code}"),
        }),
        None => Err(CANCELLED.to_owned()),
    }
}

/// Entry point of the elevated copy.
pub fn main(args: &[String]) -> u8 {
    // `main` has already made an elevated process load DLLs from System32 only and leave the
    // folder it was started in (`system::harden`). Without that nothing here is safe to do.
    if !system::hardened() {
        return Fail::NotAdmin as u8;
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match dispatch(&args) {
        Ok(()) => 0,
        Err(fail) => fail as u8,
    }
}

fn dispatch(args: &[&str]) -> Result<(), Fail> {
    if !system::is_elevated() {
        return Err(Fail::NotAdmin);
    }
    match args {
        ["wg-grant", sid] => wg_grant(sid, &account(sid)?),
        ["wg-import", sid, name, path] if wireguard::valid_name(name) => wg_import(sid, &account(sid)?, name, Path::new(path)),
        ["wg-remove", name] if wireguard::valid_name(name) => wg_remove(name),
        ["warp-orgs", rest @ ..] if rest.len() % 2 == 0 => {
            let entries: Vec<_> =
                rest.as_chunks::<2>().0.iter().map(|&[org, label]| warp::Entry { org: org.into(), label: label.into() }).collect();
            if !warp::validate(&entries) {
                return Err(Fail::Arguments);
            }
            warp_orgs(&entries)
        }
        ["install"] => install::install().map_err(|_| Fail::Install),
        ["uninstall", sid] if valid_sid(sid) => {
            // The account may be gone by now, and Gate must still come off: then its number is
            // shown instead of its name.
            let who = system::user_account(sid).unwrap_or_else(|| (*sid).to_owned());
            confirm(Prompt {
                title: "Uninstall Rinci Gate?".into(),
                lead: "Your VPN apps and their profiles stay as they are.".into(),
                items: Vec::new(),
                note: format!("The permission of {who} to start and stop WireGuard tunnels is taken back, and Gate's settings are deleted."),
                action: "Uninstall",
                tone: Tone::Danger,
            })?;
            install::remove(sid)
        }
        _ => Err(Fail::Arguments),
    }
}

/// An ordinary local, domain, or Entra account by its shape, written the one way Windows writes
/// it (no leading zeros), so the same account always gives the same access entry. Never a
/// well-known group, and never a built-in account such as Administrator or Guest: those have
/// numbers below 1000.
fn valid_sid(s: &str) -> bool {
    let number = |n: &str| (1..=10).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()) && (n == "0" || !n.starts_with('0'));
    let parts = |rest: &str| rest.split('-').count() == 4 && rest.split('-').all(number);
    if let Some(rest) = s.strip_prefix("S-1-5-21-") {
        return parts(rest) && rest.rsplit('-').next().and_then(|rid| rid.parse::<u32>().ok()).is_some_and(|rid| rid >= 1000);
    }
    s.strip_prefix("S-1-12-1-").is_some_and(parts)
}

/// The name of the account about to be given control. Refuses anything that is not one person's
/// account, so the permission can never go to a group such as Domain Users.
fn account(sid: &str) -> Result<String, Fail> {
    valid_sid(sid).then(|| system::user_account(sid)).flatten().ok_or(Fail::Account)
}

/// Asks the person at the PC, from the elevated side.
fn confirm(question: Prompt) -> Result<(), Fail> {
    if prompt::ask(question) { Ok(()) } else { Err(Fail::Declined) }
}

fn wireguard_exe() -> Result<PathBuf, Fail> {
    let mut client = Client::wireguard();
    client.refresh();
    client.trusted().map(Path::to_owned).map_err(|_| Fail::Client)
}

/// Where WireGuard keeps the tunnel's config, in a folder already checked with [`config_dir`].
fn stored(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.conf.dpapi"))
}

/// WireGuard's config folder, once it is known to be a real folder that an administrator or
/// Windows itself owns.
fn config_dir() -> Result<PathBuf, Fail> {
    let dir = wireguard::config_dir();
    system::admin_owned_dir(&dir).then_some(dir).ok_or(Fail::Folder)
}

/// Tunnels WireGuard has a stored config for.
fn stored_tunnels() -> Result<Vec<String>, Fail> {
    let mut names: Vec<String> = std::fs::read_dir(config_dir()?)
        .map_err(|_| Fail::Folder)?
        .flatten()
        .filter_map(|item| item.file_name().to_str()?.strip_suffix(".conf.dpapi").map(str::to_owned))
        .filter(|name| wireguard::valid_name(name))
        .collect();
    names.sort();
    Ok(names)
}

/// Registers the tunnel's service if WireGuard's own app removed it, then lets the account
/// control it.
fn prepare(exe: &Path, folder: &Path, name: &str, sid: &str) -> Result<(), Fail> {
    let svc = wireguard::service_name(name);
    if !service::exists(&svc) {
        let command = format!("\"{}\" /tunnelservice \"{}\"", exe.display(), stored(folder, name).display());
        service::create_tunnel(&svc, &format!("WireGuard Tunnel: {name}"), &command).map_err(|_| Fail::Service)?;
    }
    service::grant_control(&svc, sid).map_err(|_| Fail::Service)
}

fn wg_grant(sid: &str, account: &str) -> Result<(), Fail> {
    let exe = wireguard_exe()?;
    let folder = config_dir()?;
    let tunnels = stored_tunnels()?;
    if tunnels.is_empty() {
        return Ok(());
    }
    confirm(Prompt {
        title: "Let this account control WireGuard tunnels?".into(),
        lead: format!("{account} will start and stop these tunnels without an administrator prompt:"),
        items: tunnels.iter().map(|name| ("", name.clone())).collect(),
        note: format!("Any program running as {account} can then do the same. None of them can read or change a tunnel."),
        action: "Allow",
        tone: Tone::Plain,
    })?;
    tunnels.iter().try_for_each(|name| prepare(&exe, &folder, name, sid))
}

fn wg_import(sid: &str, account: &str, name: &str, source: &Path) -> Result<(), Fail> {
    let exe = wireguard_exe()?;
    let folder = config_dir()?;
    // The path comes from the caller: a share would make this account sign in to a server of
    // the caller's choosing, and a device path is not a file at all.
    let raw = Secret::read_local(source, wireguard::MAX_CONF).map_err(|_| Fail::Conf)?;
    let conf = wireguard::parse_conf(&raw).map_err(|_| Fail::Conf)?;

    let target = stored(&folder, name);
    if target.exists() || service::exists(&wireguard::service_name(name)) {
        return Err(Fail::NameTaken);
    }
    let control = format!("{account} will be able to start and stop it without an administrator prompt.");
    let (note, tone) = match conf.takes_internet() {
        true => (format!("While it is on, this tunnel carries all or most of this PC's internet traffic. {control}"), Tone::Caution),
        false => (control, Tone::Plain),
    };
    confirm(Prompt {
        title: format!("Add the WireGuard tunnel \"{name}\"?"),
        lead: "This is what its file sets up:".into(),
        items: conf.summary(),
        note,
        action: "Add tunnel",
        tone,
    })?;

    // Only the system account can encrypt for itself. WireGuard's manager does that for any
    // .conf that appears in its folder, which only administrators can open.
    if service::status("WireGuardManager") != Some(service::Status::Running) {
        run(&exe, &["/installmanagerservice"], Duration::from_secs(20)).map_err(|_| Fail::Client)?;
    }
    let plain = folder.join(format!("{name}.conf"));
    write_atomic(&plain, conf.text.as_bytes())?;

    let deadline = Instant::now() + Duration::from_secs(12);
    while !target.exists() || plain.exists() {
        if Instant::now() >= deadline {
            let _ = std::fs::remove_file(&plain);
            return Err(Fail::NotEncrypted);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    prepare(&exe, &folder, name, sid)
}

fn wg_remove(name: &str) -> Result<(), Fail> {
    let folder = config_dir()?;
    confirm(Prompt {
        title: format!("Remove the WireGuard tunnel \"{name}\"?"),
        lead: "Its service and its stored config are deleted from this PC.".into(),
        items: Vec::new(),
        note: "This cannot be undone.".into(),
        action: "Remove",
        tone: Tone::Danger,
    })?;
    let svc = wireguard::service_name(name);
    if service::exists(&svc) {
        service::stop(&svc, Duration::from_secs(15)).map_err(|_| Fail::Service)?;
        service::delete(&svc).map_err(|_| Fail::Service)?;
    }
    match std::fs::remove_file(stored(&folder, name)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Fail::Write),
        _ => Ok(()),
    }
}

fn warp_orgs(entries: &[warp::Entry]) -> Result<(), Fail> {
    let mut client = Client::warp();
    client.refresh();
    client.trusted().map_err(|_| Fail::Client)?;
    let path = warp::mdm_path();
    // WARP's installer makes this folder. If it is missing, or a user made it, it could be a link
    // that sends the write below to any file on the PC.
    if !path.parent().is_some_and(system::admin_owned_dir) {
        return Err(Fail::Folder);
    }
    match std::fs::read_to_string(&path) {
        Ok(text) if warp::parse(&text).is_none() => return Err(Fail::Managed),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Fail::Managed),
        _ => {}
    }
    if entries.is_empty() {
        confirm(Prompt {
            title: "Remove Gate's list of Cloudflare WARP accounts?".into(),
            lead: "The file that names them to WARP is deleted from this PC.".into(),
            items: Vec::new(),
            note: String::new(),
            action: "Remove",
            tone: Tone::Danger,
        })?;
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Fail::Write),
            _ => Ok(()),
        };
    }
    confirm(Prompt {
        title: "Set the Cloudflare WARP accounts on this PC?".into(),
        lead: "WARP will offer these accounts, and no others:".into(),
        items: entries.iter().map(|e| ("", format!("{}  ({}.cloudflareaccess.com)", e.label, e.org))).collect(),
        note: "WARP will treat this PC as managed by this list, and may ask you to sign in again.".into(),
        action: "Set accounts",
        tone: Tone::Plain,
    })?;
    write_atomic(&path, warp::render(entries).as_bytes())
}

/// Readers see the old file or the whole new one, never a part. Every caller has checked the
/// folder with `admin_owned_dir` first.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Fail> {
    let temp = path.with_extension("rinci-tmp");
    // Never written into a file that is already there: one left by someone else would keep its
    // own owner and permissions, or be a link to another file.
    let _ = std::fs::remove_file(&temp);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
        .and_then(|()| std::fs::rename(&temp, path));
    written.map_err(|_| {
        let _ = std::fs::remove_file(&temp);
        Fail::Write
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_accounts_can_be_granted_control() {
        assert!(valid_sid("S-1-5-21-1111111111-222222222-3333333333-1001"));
        assert!(valid_sid("S-1-12-1-1111111111-222222222-3333333333-4444444444"));
        // The account running the tests, unless that is the built-in Administrator.
        let me = system::user_sid().unwrap();
        assert!(account(&me).is_ok() || me.ends_with("-500"), "{me}");
        let bad = [
            "S-1-1-0",
            "S-1-5-32-545",
            "S-1-5-21-1-2-3",
            "S-1-5-21-1-2-3-4)(A;;GA;;;WD",
            // Administrator, Guest, and Domain Users.
            "S-1-5-21-1-2-3-500",
            "S-1-5-21-1-2-3-501",
            "S-1-5-21-1-2-3-513",
            // The same account written another way would get a second access entry.
            "S-1-5-21-01-2-3-1001",
            "",
        ];
        for bad in bad {
            assert!(!valid_sid(bad), "{bad}");
            assert_eq!(account(bad), Err(Fail::Account), "{bad}");
        }
        // The right shape, but no such person on this PC.
        assert_eq!(account("S-1-5-21-1-2-3-1004"), Err(Fail::Account));
    }

    #[test]
    fn unelevated_copy_does_nothing() {
        if !system::is_elevated() {
            assert_eq!(main(&["install".into()]), Fail::NotAdmin as u8);
        }
    }

    #[test]
    fn exit_codes_are_distinct_and_clear_of_success_and_panic() {
        let codes: Vec<u8> = Fail::ALL.iter().map(|f| *f as u8).collect();
        assert!(codes.iter().all(|c| (2..101).contains(c)));
        assert!(codes.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
