//! The one thread that talks to the VPN clients. The window sends commands and reads snapshots,
//! so it never blocks and two actions never overlap.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::checks::{self, Check, Outside, Verdict};
use crate::shell::elevated::{self, Op};
use crate::shell::install;
use crate::shell::settings::Settings;
use crate::system::net::{self, Net, RouteWatch};
use crate::system::trust::Client;
use crate::system::{self, Res, service};
use crate::vpn::{Kind, Profile, State, ras, tailscale, warp, wireguard};

/// Windows reports every change to the routing table, which covers a VPN going up or down. This
/// is only for what changes without touching a route, such as a sign-in that expired: how often
/// the state is read again while the window is open. In the tray it is not read on a timer.
const POLL: Duration = Duration::from_secs(20);
/// How often the byte counters of the connected VPNs are read while the window is open. Only
/// those counters: a tick starts no process and reads no route.
const TICK: Duration = Duration::from_secs(2);
/// Shortest stretch a speed is worked out over; two readings closer than this are one.
const RATE_SPAN: f64 = 0.5;
/// How many readings the chart of a connection keeps: two minutes of them.
pub const HISTORY: usize = 60;
/// Readings further apart than this are not one stretch of time, as when the window was in the
/// tray, so the chart starts over rather than draw a minute as if it were two seconds.
const HISTORY_GAP: f64 = 8.0;
/// A connection changes hundreds of routes in a burst; the state is read once after it settles.
const SETTLE: Duration = Duration::from_millis(300);
/// Accounts change rarely outside this app.
const POLL_ACCOUNTS: Duration = Duration::from_secs(60);
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
/// Longest a name, and a reason for failing, from a VPN app is kept. They are that app's words,
/// drawn on every frame, and nothing bounds them but this.
const NAME_MAX: usize = 96;
const REASON_MAX: usize = 240;
/// Longest message the bar at the bottom of the window is given.
const NOTICE_MAX: usize = 400;
/// An ID longer than this is not one any of the VPN apps hands out; the profile is left out.
const ID_MAX: usize = 256;

/// Cuts text to `max` characters, marking the cut.
fn clip(text: &mut String, max: usize) {
    if let Some((at, _)) = text.char_indices().nth(max) {
        text.truncate(at);
        text.push('…');
    }
}

pub enum Cmd {
    Refresh,
    /// Sent by Windows' route-change notification, possibly hundreds of times in a row.
    NetworkChanged,
    Connect(String),
    Disconnect(String),
    DisconnectAll,
    AddWarp(warp::Entry),
    ImportTunnel { name: String, path: PathBuf, delete_source: bool },
    LoginTailscale,
    Remove(String),
    CheckOutside,
    Install,
    Exclusive(bool),
    /// Whether closing the window leaves Gate in the tray.
    Tray(bool),
    /// Whether the panel beside the list is shown.
    Panel(bool),
    /// Whether Windows starts Gate at sign-in.
    Autostart(bool),
    Together(String, bool),
    DismissNotice,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Notice {
    pub text: String,
    pub error: bool,
}

/// What a connected profile has carried since Gate began watching it. Every number is rounded
/// to what the window shows, so a reading that would look the same redraws nothing. All of it
/// lives in memory only: nothing here is written to disk or sent anywhere.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Traffic {
    /// Bytes per second received and sent, over the last few seconds.
    pub down: u64,
    pub up: u64,
    /// The highest those two have been.
    pub peak_down: u64,
    pub peak_up: u64,
    /// Bytes each way since Gate first saw this connection up.
    pub received: u64,
    pub sent: u64,
    /// Whole minutes since then.
    pub minutes: u64,
    /// The speeds of the last two minutes, oldest first: bytes per second received and sent.
    pub history: Vec<(u32, u32)>,
    /// The tunnel's own addresses and DNS servers, each as one line, and its largest packet.
    pub address: String,
    pub dns: String,
    pub mtu: u32,
}

/// Follows one connected adapter's byte counters.
struct Meter {
    /// The profile it belongs to.
    key: String,
    luid: u64,
    since: Instant,
    /// The counters when watching began, and at the last reading.
    base: (u64, u64),
    last: (Instant, u64, u64),
    /// Bytes per second at the last reading, and the most they have been.
    rate: (f64, f64),
    peak: (f64, f64),
    history: std::collections::VecDeque<(u32, u32)>,
    /// The adapter's addresses, DNS servers, and largest packet, as of the last full read.
    address: String,
    dns: String,
    mtu: u32,
}

impl Meter {
    fn start(key: String, luid: u64, now: Instant, (down, up): (u64, u64)) -> Self {
        Self {
            key,
            luid,
            since: now,
            base: (down, up),
            last: (now, down, up),
            rate: (0.0, 0.0),
            peak: (0.0, 0.0),
            history: std::collections::VecDeque::with_capacity(HISTORY),
            address: String::new(),
            dns: String::new(),
            mtu: 0,
        }
    }

    fn sample(&mut self, now: Instant, (down, up): (u64, u64)) {
        // Counters that went backwards belong to a new adapter under the old number: start
        // counting over. What was read of the adapter itself still stands until the next read.
        if down < self.last.1 || up < self.last.2 {
            let (address, dns, mtu) = (std::mem::take(&mut self.address), std::mem::take(&mut self.dns), self.mtu);
            *self = Self { address, dns, mtu, ..Self::start(std::mem::take(&mut self.key), self.luid, now, (down, up)) };
            return;
        }
        let seconds = now.duration_since(self.last.0).as_secs_f64();
        if seconds >= RATE_SPAN {
            self.rate = ((down - self.last.1) as f64 / seconds, (up - self.last.2) as f64 / seconds);
            self.peak = (self.peak.0.max(self.rate.0), self.peak.1.max(self.rate.1));
            if seconds > HISTORY_GAP {
                self.history.clear();
            }
            if self.history.len() == HISTORY {
                self.history.pop_front();
            }
            self.history.push_back((self.rate.0 as u32, self.rate.1 as u32));
            self.last = (now, down, up);
        }
    }

    fn traffic(&self, now: Instant) -> Traffic {
        Traffic {
            down: coarse(self.rate.0 as u64),
            up: coarse(self.rate.1 as u64),
            peak_down: coarse(self.peak.0 as u64),
            peak_up: coarse(self.peak.1 as u64),
            received: coarse(self.last.1 - self.base.0),
            sent: coarse(self.last.2 - self.base.1),
            minutes: now.duration_since(self.since).as_secs() / 60,
            history: self.history.iter().copied().collect(),
            address: self.address.clone(),
            dns: self.dns.clone(),
            mtu: self.mtu,
        }
    }
}

/// `n` with only its two leading digits kept, which is all the window shows of it.
fn coarse(n: u64) -> u64 {
    let mut unit = 1;
    while n / unit >= 100 {
        unit *= 10;
    }
    (n + unit / 2) / unit * unit
}

#[derive(Clone, PartialEq)]
pub struct Snapshot {
    /// False until the first read finishes.
    pub ready: bool,
    pub profiles: Vec<Profile>,
    /// For each profile, in the same order: what it has carried, if it is connected and its
    /// adapter was found.
    pub traffic: Vec<Option<Traffic>>,
    pub installed: Vec<Kind>,
    pub checks: Vec<Check>,
    pub verdict: Verdict,
    /// The adapter internet traffic leaves through.
    pub via: Option<String>,
    /// What is being done right now; while set, nothing else can be started.
    pub busy: Option<String>,
    pub notice: Option<Notice>,
    pub outside: Option<Outside>,
    pub settings: Settings,
    /// Windows starts Gate when this account signs in.
    pub autostart: bool,
    /// The installed copy was started in place of this one, which should now close.
    pub replaced: bool,
}

pub struct Engine {
    commands: Sender<Cmd>,
    snapshot: Arc<Mutex<Snapshot>>,
    /// Whether the window is on screen; in the tray the state is read less often.
    pub visible: Arc<AtomicBool>,
    /// Kept only so the notification stays registered.
    _routes: Option<RouteWatch>,
}

impl Engine {
    /// `changed` is called from the worker thread after every new snapshot.
    pub fn start(changed: impl Fn() + Send + Sync + 'static) -> Self {
        let (commands, inbox) = channel();
        let visible = Arc::new(AtomicBool::new(true));
        let mut worker = Worker::new(Box::new(changed));
        let snapshot = worker.shared.clone();
        let shown = visible.clone();
        std::thread::spawn(move || worker.serve(&inbox, &shown));
        let notify = commands.clone();
        let routes = net::watch_routes(move || drop(notify.send(Cmd::NetworkChanged)));
        Self { commands, snapshot, visible, _routes: routes }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.commands.send(cmd);
    }

    pub fn read(&self) -> Snapshot {
        self.snapshot.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// One read of everything, for `--status`.
pub fn read_once() -> Snapshot {
    let mut worker = Worker::new(Box::new(|| {}));
    worker.refresh(true);
    worker.state
}

struct Worker {
    changed: Box<dyn Fn() + Send + Sync>,
    shared: Arc<Mutex<Snapshot>>,
    state: Snapshot,
    warp: Client,
    wireguard: Client,
    tailscale: Client,
    warp_accounts: warp::Accounts,
    tailscale_accounts: Vec<tailscale::Account>,
    accounts_read: Option<Instant>,
    /// One per connected profile whose adapter was found.
    meters: Vec<Meter>,
    /// When everything was last read.
    read_at: Instant,
}

/// Profiles to turn off before `target` connects.
fn to_stop<'a>(all: &'a [Profile], target: &Profile, settings: &Settings) -> Vec<&'a Profile> {
    if !settings.exclusive || settings.together.contains(&target.key()) {
        return Vec::new();
    }
    all.iter()
        .filter(|p| p.active() && p.key() != target.key())
        .filter(|p| !settings.together.contains(&p.key()))
        // The client replaces its own session as part of switching.
        .filter(|p| !(p.kind == target.kind && p.kind.single_session()))
        .collect()
}

enum Wait {
    Up,
    Login,
    Failed(String),
}

impl Worker {
    fn new(changed: Box<dyn Fn() + Send + Sync>) -> Self {
        let state = Snapshot {
            ready: false,
            profiles: Vec::new(),
            traffic: Vec::new(),
            installed: Vec::new(),
            checks: Vec::new(),
            verdict: Verdict::Open,
            via: None,
            busy: None,
            notice: None,
            outside: None,
            settings: Settings::load(),
            autostart: install::autostart(),
            replaced: false,
        };
        Self {
            changed,
            shared: Arc::new(Mutex::new(state.clone())),
            state,
            warp: Client::warp(),
            wireguard: Client::wireguard(),
            tailscale: Client::tailscale(),
            warp_accounts: warp::Accounts::default(),
            tailscale_accounts: Vec::new(),
            accounts_read: None,
            meters: Vec::new(),
            read_at: Instant::now(),
        }
    }

    /// Hands the state to the window. A read that found nothing new costs the window nothing.
    fn publish(&self) {
        let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        if *shared == self.state {
            return;
        }
        *shared = self.state.clone();
        drop(shared);
        (self.changed)();
    }

    fn serve(&mut self, inbox: &Receiver<Cmd>, visible: &AtomicBool) {
        self.refresh(true);
        self.publish();
        loop {
            let due = POLL.saturating_sub(self.read_at.elapsed());
            let pause = if self.meters.is_empty() { due } else { due.min(TICK) };
            // With the window out of sight nothing is read on a timer at all: Windows says when
            // the routes change, and the window asks when someone is about to look.
            let next = if visible.load(Ordering::Relaxed) {
                inbox.recv_timeout(pause)
            } else {
                inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match next {
                Ok(Cmd::NetworkChanged) => {
                    std::thread::sleep(SETTLE);
                    // The rest of the burst is answered by this one read; anything else that
                    // arrived meanwhile still runs, in order.
                    let burst: Vec<Cmd> = inbox.try_iter().collect();
                    debug_log!("routes changed ({} notifications)", burst.iter().filter(|c| matches!(c, Cmd::NetworkChanged)).count() + 1);
                    let waiting: Vec<Cmd> = burst.into_iter().filter(|cmd| !matches!(cmd, Cmd::NetworkChanged)).collect();
                    self.refresh(false);
                    self.publish();
                    waiting.into_iter().for_each(|cmd| self.handle(cmd));
                }
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) if self.read_at.elapsed() < POLL => {
                    self.sample();
                    self.publish();
                }
                Err(RecvTimeoutError::Timeout) => {
                    debug_log!("periodic read");
                    self.refresh(false);
                    self.publish();
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn busy(&mut self, text: impl Into<String>) {
        self.state.busy = Some(text.into());
        self.publish();
    }

    fn handle(&mut self, cmd: Cmd) {
        // One of Gate's own settings changes nothing about the VPNs: it is saved and shown at
        // once, without asking every VPN app for its state again.
        let setting = matches!(cmd, Cmd::Exclusive(_) | Cmd::Tray(_) | Cmd::Panel(_) | Cmd::Autostart(_));
        let reads = !setting && !matches!(cmd, Cmd::DismissNotice);
        // A plain refresh, as the window asks for when it comes back, keeps the last message up,
        // and so does a setting.
        let keeps_notice = setting || matches!(cmd, Cmd::Refresh | Cmd::NetworkChanged);
        let result = self.run(cmd);
        if reads {
            self.refresh(true);
        }
        self.state.busy = None;
        // What a VPN app printed may be any length; the window shows a sentence or two of it.
        let notice = |mut text: String, error| {
            clip(&mut text, NOTICE_MAX);
            Some(Notice { text, error })
        };
        match result {
            Ok(None) if keeps_notice => {}
            Ok(None) => self.state.notice = None,
            Ok(Some(text)) => self.state.notice = notice(text, false),
            Err(text) => self.state.notice = notice(text, true),
        }
        self.publish();
    }

    fn run(&mut self, cmd: Cmd) -> Res<Option<String>> {
        match cmd {
            Cmd::Refresh | Cmd::NetworkChanged | Cmd::DismissNotice => Ok(None),
            Cmd::Connect(key) => self.switch_to(&key),
            Cmd::Disconnect(key) => {
                let p = self.find(&key)?;
                self.busy(format!("Disconnecting {}", p.name));
                self.stop(&p).map(|()| None)
            }
            Cmd::DisconnectAll => {
                self.busy("Disconnecting every VPN");
                let active: Vec<_> = self.state.profiles.iter().filter(|p| p.active()).cloned().collect();
                let failed: Vec<_> =
                    active.iter().filter_map(|p| self.stop(p).err().map(|e| format!("{}: {e}", p.name))).collect();
                if failed.is_empty() { Ok(None) } else { Err(failed.join(". ")) }
            }
            Cmd::AddWarp(entry) => self.add_warp(entry),
            Cmd::ImportTunnel { name, path, delete_source } => {
                self.busy("Adding the tunnel. Approve the administrator prompt");
                self.wireguard.trusted()?;
                let source = path.to_str().ok_or("That file path is not supported")?;
                elevated::request(&Op::WgImport { name: &name, path: source })?;
                let kept = match delete_source.then(|| std::fs::remove_file(&path)) {
                    Some(Ok(())) => ". The original file was deleted",
                    Some(Err(_)) => ". The original file could not be deleted; remove it yourself",
                    None => "",
                };
                Ok(Some(format!("{name} is stored encrypted{kept}")))
            }
            Cmd::LoginTailscale => {
                self.busy("Asking Tailscale for a sign-in link");
                let url = tailscale::login(self.tailscale.trusted()?)?;
                system::open_url(&url)?;
                Ok(Some("Finish signing in in the browser; the account then appears here".into()))
            }
            Cmd::Remove(key) => self.remove(&key),
            Cmd::CheckOutside => {
                self.busy("Asking cloudflare.com which address it sees");
                self.state.outside = None;
                self.state.outside = Some(checks::outside()?);
                Ok(None)
            }
            Cmd::Install => {
                self.busy("Installing to Program Files. Approve the administrator prompt");
                elevated::request(&Op::Install)?;
                install::start_installed()?;
                self.state.replaced = true;
                Ok(None)
            }
            Cmd::Exclusive(on) => {
                self.state.settings.exclusive = on;
                self.state.settings.save().map(|()| None)
            }
            Cmd::Tray(on) => {
                self.state.settings.tray = on;
                self.state.settings.save().map(|()| None)
            }
            Cmd::Panel(on) => {
                self.state.settings.panel = on;
                self.state.settings.save().map(|()| None)
            }
            Cmd::Autostart(on) => {
                let changed = install::set_autostart(on);
                self.state.autostart = install::autostart();
                changed.map(|()| None)
            }
            Cmd::Together(key, on) => {
                let set = &mut self.state.settings.together;
                if on {
                    set.insert(key);
                } else {
                    set.remove(&key);
                }
                self.state.settings.save().map(|()| None)
            }
        }
    }

    fn find(&self, key: &str) -> Res<Profile> {
        let found = self.state.profiles.iter().find(|p| p.key() == key);
        found.cloned().ok_or_else(|| "That profile is gone".into())
    }

    // --- reading -------------------------------------------------------------------------

    // Each read below waits on another process or on the disk, so the independent ones run side
    // by side: a full read takes as long as its slowest part, not their sum.
    fn refresh(&mut self, accounts: bool) {
        std::thread::scope(|scope| {
            for client in [&mut self.warp, &mut self.wireguard, &mut self.tailscale] {
                scope.spawn(|| client.refresh());
            }
        });
        if accounts || self.accounts_read.is_none_or(|t| t.elapsed() > POLL_ACCOUNTS) {
            self.read_accounts();
        }
        self.read_profiles();

        let net = Net::read();
        self.meter(&net);
        let clients = [&self.warp, &self.wireguard, &self.tailscale];
        self.state.checks = checks::all(&net, &self.state.profiles, &clients);
        self.state.verdict = checks::verdict(&net, &self.state.profiles);
        let via = net.v4().map(|a| a.name.clone());
        // The address seen from outside was seen over the route of that moment.
        if via != self.state.via {
            self.state.outside = None;
        }
        self.state.via = via;
        self.state.installed = Kind::ALL
            .into_iter()
            .filter(|kind| match kind {
                Kind::Warp => self.warp.installed(),
                Kind::WireGuard => self.wireguard.installed(),
                Kind::Tailscale => self.tailscale.installed(),
                Kind::Windows => true,
            })
            .collect();
        self.state.autostart = install::autostart();
        self.state.ready = true;
        self.read_at = Instant::now();
    }

    /// Matches every connected profile to its adapter and reads its counters. A profile that
    /// stays connected keeps its meter, and so its totals.
    fn meter(&mut self, net: &Net) {
        let now = Instant::now();
        let mut meters = Vec::new();
        for p in self.state.profiles.iter().filter(|p| p.state == State::On) {
            // WARP and Tailscale have one adapter each; a tunnel's adapter carries its name.
            let adapter = net.adapters.iter().find(|a| a.vpn == Some(p.kind) && (p.kind.single_session() || a.name == p.id));
            let Some((adapter, counters)) = adapter.and_then(|a| Some((a, net::octets(a.luid)?))) else { continue };
            let key = p.key();
            let kept = self.meters.iter().position(|m| m.key == key && m.luid == adapter.luid).map(|at| self.meters.swap_remove(at));
            let mut meter = kept.unwrap_or_else(|| Meter::start(key, adapter.luid, now, counters));
            let lines = |list: &[std::net::IpAddr]| list.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            (meter.address, meter.dns, meter.mtu) = (lines(&adapter.addresses), lines(&adapter.dns), adapter.mtu);
            meter.sample(now, counters);
            meters.push(meter);
        }
        self.meters = meters;
        self.show_traffic(now);
    }

    /// Reads the counters again, and nothing else.
    fn sample(&mut self) {
        let now = Instant::now();
        for meter in &mut self.meters {
            if let Some(counters) = net::octets(meter.luid) {
                meter.sample(now, counters);
            }
        }
        self.show_traffic(now);
    }

    fn show_traffic(&mut self, now: Instant) {
        let meters = &self.meters;
        self.state.traffic = self
            .state
            .profiles
            .iter()
            .map(|p| {
                let key = p.key();
                meters.iter().find(|m| m.key == key).map(|m| m.traffic(now))
            })
            .collect();
    }

    fn read_accounts(&mut self) {
        self.accounts_read = Some(Instant::now());
        let (warp, tailscale) = (&self.warp, &self.tailscale);
        (self.warp_accounts, self.tailscale_accounts) = std::thread::scope(|scope| {
            let warp = scope.spawn(|| warp.trusted().map(warp::accounts).unwrap_or_default());
            let tailscale = tailscale.trusted().map(tailscale::accounts).unwrap_or_default();
            (warp.join().unwrap_or_default(), tailscale)
        });
    }

    fn read_profiles(&mut self) {
        let this = &*self;
        self.state.profiles = std::thread::scope(|scope| {
            let reads = Kind::ALL.map(|kind| scope.spawn(move || this.read_kind(kind)));
            reads.into_iter().flat_map(|read| read.join().unwrap_or_default()).collect()
        });
        self.state.profiles.retain(|p| p.id.len() <= ID_MAX);
        for p in &mut self.state.profiles {
            clip(&mut p.name, NAME_MAX);
            clip(&mut p.detail, NAME_MAX);
            if let State::Failed(why) = &mut p.state {
                clip(why, REASON_MAX);
            }
        }
        // Statistics are matched to profiles by position, so they follow every new list.
        self.show_traffic(Instant::now());

        let known = &mut self.state.settings.tunnels;
        let before = known.len();
        for p in self.state.profiles.iter().filter(|p| p.kind == Kind::WireGuard) {
            if !known.contains(&p.id) {
                known.push(p.id.clone());
            }
        }
        if known.len() != before {
            // Only a convenience: the next read finds running tunnels again.
            let _ = self.state.settings.save();
        }
    }

    fn read_kind(&self, kind: Kind) -> Vec<Profile> {
        match kind {
            Kind::Warp => self.warp.trusted().map(|exe| warp::profiles(exe, &self.warp_accounts)).unwrap_or_default(),
            Kind::WireGuard if self.wireguard.installed() => wireguard::profiles(&self.state.settings.tunnels),
            Kind::WireGuard => Vec::new(),
            Kind::Tailscale => {
                self.tailscale.trusted().map(|exe| tailscale::profiles(exe, &self.tailscale_accounts)).unwrap_or_default()
            }
            Kind::Windows => ras::profiles(),
        }
    }

    // --- acting --------------------------------------------------------------------------

    fn start(&mut self, p: &Profile) -> Res<()> {
        match p.kind {
            Kind::Warp => warp::connect(self.warp.trusted()?, &self.warp_accounts, &p.id),
            Kind::WireGuard => wireguard::connect(&p.id),
            Kind::Tailscale => tailscale::connect(self.tailscale.trusted()?, &self.tailscale_accounts, &p.id),
            Kind::Windows => ras::connect(&p.id),
        }
    }

    fn stop(&mut self, p: &Profile) -> Res<()> {
        match p.kind {
            Kind::Warp => warp::disconnect(self.warp.trusted()?),
            Kind::WireGuard => {
                self.unlock(p)?;
                wireguard::disconnect(&p.id)
            }
            Kind::Tailscale => tailscale::disconnect(self.tailscale.trusted()?),
            Kind::Windows => ras::disconnect(&p.id),
        }
    }

    /// Asks once for permission to control the tunnels. Later switches need no prompt.
    fn unlock(&mut self, p: &Profile) -> Res<()> {
        let svc = wireguard::service_name(&p.id);
        if p.kind != Kind::WireGuard || service::can_control(&svc) {
            return Ok(());
        }
        self.wireguard.trusted()?;
        self.busy("Setting up WireGuard tunnels. Approve the administrator prompt; it is asked once");
        elevated::request(&Op::WgGrant)?;
        if service::can_control(&svc) {
            return Ok(());
        }
        // Granting covers every stored tunnel, so this one is gone.
        self.state.settings.tunnels.retain(|t| *t != p.id);
        let _ = self.state.settings.save();
        Err(format!("WireGuard no longer has a tunnel named {}", p.name))
    }

    fn wait(&mut self, target: &Profile) -> Wait {
        let deadline = Instant::now() + CONNECT_LIMIT;
        loop {
            let now = self.read_kind(target.kind).into_iter().find(|p| p.id == target.id);
            match now.map_or(State::Off, |p| p.state) {
                State::On => return Wait::Up,
                State::Login => return Wait::Login,
                _ if Instant::now() < deadline => {}
                State::Failed(why) => return Wait::Failed(why),
                State::Busy | State::Off => return Wait::Failed("It did not connect within 30 seconds".into()),
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    fn switch_to(&mut self, key: &str) -> Res<Option<String>> {
        // Decide on the current state, not on what the window last showed.
        self.busy("Checking the current state");
        self.read_accounts();
        self.read_profiles();
        let target = self.find(key)?;
        if target.state == State::On {
            return Ok(None);
        }
        let stopping: Vec<Profile> = to_stop(&self.state.profiles, &target, &self.state.settings).into_iter().cloned().collect();
        // Restored when the switch fails, including the session it replaces.
        let before: Vec<Profile> = self
            .state
            .profiles
            .iter()
            .filter(|p| p.active())
            .filter(|p| stopping.contains(p) || (p.kind == target.kind && p.kind.single_session()))
            .cloned()
            .collect();

        // Whatever can be refused is asked before anything goes down.
        for p in stopping.iter().chain([&target]) {
            self.unlock(p)?;
        }
        let mut stopped = Ok(());
        for p in &stopping {
            self.busy(format!("Disconnecting {}", p.name));
            stopped = self.stop(p).map_err(|e| format!("{} could not be disconnected: {e}", p.name));
            if stopped.is_err() {
                break;
            }
        }
        self.busy(format!("Connecting to {}", target.name));
        let outcome = match stopped.and_then(|()| self.start(&target)) {
            Err(e) => Wait::Failed(e),
            Ok(()) => {
                self.read_accounts();
                self.wait(&target)
            }
        };
        match outcome {
            Wait::Up => Ok(None),
            Wait::Login => self.sign_in(&target).map(Some),
            Wait::Failed(why) => Err(self.roll_back(&target, &before, &why)),
        }
    }

    fn sign_in(&mut self, target: &Profile) -> Res<String> {
        if target.kind == Kind::Warp {
            warp::login(self.warp.trusted()?)?;
        } else {
            let url = tailscale::login(self.tailscale.trusted()?)?;
            system::open_url(&url)?;
        }
        Ok(format!("Finish signing in to {} in the browser, then connect again", target.name))
    }

    fn roll_back(&mut self, target: &Profile, before: &[Profile], why: &str) -> String {
        self.busy("That failed. Restoring the previous connection");
        if !target.kind.single_session() || !before.iter().any(|p| p.kind == target.kind) {
            // Leave no half-open attempt behind.
            let _ = self.stop(target);
        }
        self.read_accounts();
        let lost: Vec<&str> = before
            .iter()
            .filter(|p| self.start(p).is_err() || !matches!(self.wait(p), Wait::Up))
            .map(|p| p.name.as_str())
            .collect();
        let tail = if !lost.is_empty() {
            format!(". {} did not come back either", lost.join(", "))
        } else if !before.is_empty() {
            ". The previous connection is back".into()
        } else {
            String::new()
        };
        format!("{} failed: {why}{tail}", target.name)
    }

    // --- profiles ------------------------------------------------------------------------

    fn warp_entries(&self) -> Res<Vec<warp::Entry>> {
        match std::fs::read_to_string(warp::mdm_path()) {
            Ok(text) => warp::parse(&text)
                .ok_or_else(|| "WARP's mdm.xml on this PC is managed by an administrator, so it was left alone".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("Could not read WARP's mdm.xml: {e}")),
        }
    }

    fn add_warp(&mut self, entry: warp::Entry) -> Res<Option<String>> {
        self.warp.trusted()?;
        self.read_accounts();
        let mut entries = self.warp_entries()?;
        // The account in use so far is not in any list yet; keep it switchable.
        if entries.is_empty()
            && let Some(org) = self.warp_accounts.unlisted_org().filter(|org| warp::valid_org(org))
            && !(org == entry.org && org.eq_ignore_ascii_case(&entry.label))
        {
            entries.push(warp::Entry { org: org.into(), label: org.into() });
        }
        entries.push(entry);
        if !warp::validate(&entries) {
            return Err("Another WARP account already uses that name".into());
        }
        self.busy("Saving the WARP account. Approve the administrator prompt");
        elevated::request(&Op::WarpOrgs(&entries))?;
        warp::reload(self.warp.trusted()?)?;
        Ok(Some("WARP account added. It asks you to sign in the first time you connect".into()))
    }

    fn remove(&mut self, key: &str) -> Res<Option<String>> {
        let p = self.find(key)?;
        if p.active() {
            return Err(format!("Disconnect {} before removing it", p.name));
        }
        self.busy(format!("Removing {}", p.name));
        match p.kind {
            Kind::Warp => {
                let mut entries = self.warp_entries()?;
                let before = entries.len();
                entries.retain(|e| e.label != p.id);
                if entries.len() == before {
                    return Err("That account is not in the list Rinci Gate keeps".into());
                }
                elevated::request(&Op::WarpOrgs(&entries))?;
                warp::reload(self.warp.trusted()?)?;
            }
            Kind::WireGuard => {
                elevated::request(&Op::WgRemove { name: &p.id })?;
                self.state.settings.tunnels.retain(|t| *t != p.id);
            }
            Kind::Tailscale => tailscale::remove(self.tailscale.trusted()?, &p.id)?,
            Kind::Windows => return Err("Remove it in Windows Settings".into()),
        }
        self.state.settings.together.remove(key);
        self.state.settings.save()?;
        Ok(Some(format!("{} was removed", p.name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(kind: Kind, id: &str, state: State) -> Profile {
        Profile { kind, id: id.into(), name: id.into(), detail: String::new(), state, locked: false }
    }

    fn stopped(all: &[Profile], target: usize, settings: &Settings) -> Vec<String> {
        to_stop(all, &all[target], settings).iter().map(|p| p.id.clone()).collect()
    }

    #[test]
    fn a_meter_reports_speed_and_what_passed_since_it_began() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut meter = Meter::start("WARP/".into(), 7, start, (1_000_000, 500_000));
        assert_eq!(meter.traffic(start), Traffic::default());

        meter.sample(at(2), (1_000_000 + 4_800_000, 500_000 + 620_000));
        let first = meter.traffic(at(2));
        assert_eq!((first.down, first.up, first.received, first.sent, first.minutes), (2_400_000, 310_000, 4_800_000, 620_000, 0));
        assert_eq!((first.received + first.sent, first.history.as_slice()), (5_420_000, [(2_400_000, 310_000)].as_slice()));

        // A second reading right behind the first changes nothing: too short to be a speed.
        meter.sample(at(2) + Duration::from_millis(100), (9_999_999, 9_999_999));
        assert_eq!(meter.traffic(at(2)).down, 2_400_000);

        // A steady stretch fills the chart, which keeps only the last two minutes of it.
        for step in 2..=70 {
            meter.sample(at(2 * step), (5_800_000 + 1000 * step, 1_120_000));
        }
        let steady = meter.traffic(at(140));
        assert_eq!((steady.history.len(), steady.history[0], steady.down, steady.peak_down), (HISTORY, (500, 0), 500, 2_400_000));

        // Nothing is read for a while, as in the tray: the speed is an average over the gap, the
        // totals stay, and the chart starts over instead of drawing the gap as one reading.
        meter.sample(at(300), (5_800_000 + 70_000, 1_120_000));
        let later = meter.traffic(at(300));
        assert_eq!((later.down, later.up, later.received, later.minutes, later.history.as_slice()), (0, 0, 4_900_000, 5, [(0, 0)].as_slice()));

        // The adapter was made again and counts from zero: so does the meter.
        meter.sample(at(140), (10, 10));
        assert_eq!((meter.key.as_str(), meter.traffic(at(140))), ("WARP/", Traffic::default()));
    }

    #[test]
    fn numbers_are_rounded_to_the_two_digits_the_window_shows() {
        assert_eq!([coarse(0), coarse(7), coarse(99), coarse(104), coarse(105)], [0, 7, 99, 100, 110]);
        assert_eq!([coarse(2_449_999), coarse(2_450_000), coarse(999_999)], [2_400_000, 2_500_000, 1_000_000]);
    }

    #[test]
    fn exclusive_switch_stops_other_active_vpns() {
        let all = [
            profile(Kind::Warp, "work", State::On),
            profile(Kind::Warp, "rinci", State::Off),
            profile(Kind::WireGuard, "home", State::On),
            profile(Kind::WireGuard, "work", State::Off),
            profile(Kind::Tailscale, "ts", State::Busy),
        ];
        let mut settings = Settings { exclusive: true, ..Default::default() };
        // WARP swaps its own session, two tunnels do not.
        assert_eq!(stopped(&all, 1, &settings), ["home", "ts"]);
        assert_eq!(stopped(&all, 3, &settings), ["work", "home", "ts"]);

        settings.together.insert(all[2].key());
        assert_eq!(stopped(&all, 1, &settings), ["ts"]);
        assert!(stopped(&all, 2, &settings).is_empty());

        settings.exclusive = false;
        assert!(stopped(&all, 3, &settings).is_empty());
    }
}
