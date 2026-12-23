//! Reads Windows' own routing table and adapters. Sends no traffic.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use std::ffi::c_void;

use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::{
    CancelMibChangeNotify2, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, GetBestRoute2, GetIfEntry2,
    IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2, MIB_IPFORWARD_ROW2, MIB_NOTIFICATION_TYPE,
    NotifyRouteChange2,
};
use windows::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_INET};

use crate::vpn::Kind;

/// Public addresses used only as lookup keys for "where would internet traffic go". Two
/// unrelated networks, so one split-tunnel exception does not decide the answer.
const PROBES_V4: [Ipv4Addr; 2] = [Ipv4Addr::new(9, 9, 9, 9), Ipv4Addr::new(198, 41, 0, 4)];
const PROBE_V6: Ipv6Addr = Ipv6Addr::new(0x2620, 0xfe, 0, 0, 0, 0, 0, 0xfe);
/// PPPoE shares its driver names with the built-in VPNs, but it is an internet connection.
const IF_TYPE_PPP_OVER_ETHERNET: u32 = 237;

#[derive(Clone, Debug)]
pub struct Adapter {
    pub name: String,
    pub vpn: Option<Kind>,
    pub dns: Vec<IpAddr>,
    /// The adapter's own addresses, without the link-local ones every adapter has.
    pub addresses: Vec<IpAddr>,
    /// The largest packet it carries, in bytes.
    pub mtu: u32,
    /// Windows' own number for the adapter, for [`octets`].
    pub luid: u64,
    index_v4: u32,
    index_v6: u32,
}

/// What the network looked like at one moment.
#[derive(Clone, Default, Debug)]
pub struct Net {
    pub adapters: Vec<Adapter>,
    /// Positions in `adapters` that internet traffic leaves through.
    pub internet_v4: Option<usize>,
    pub internet_v6: Option<usize>,
    /// DNS servers in use, with whether each is reached inside a VPN.
    pub dns: Vec<Dns>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Dns {
    pub server: IpAddr,
    pub adapter: String,
    /// On this PC or reached through a VPN.
    pub private: bool,
}

impl Net {
    pub fn read() -> Self {
        let adapters = adapters();
        let find = |ip: IpAddr| -> Option<usize> {
            let index = best_interface(ip)?;
            adapters.iter().position(|a| match ip {
                IpAddr::V4(_) => a.index_v4 == index,
                IpAddr::V6(_) => a.index_v6 == index,
            })
        };
        let routes = PROBES_V4.map(|ip| find(ip.into()));
        // When the probes disagree, report the one outside a VPN.
        let outside = |i: &Option<usize>| i.is_some_and(|i| adapters[i].vpn.is_none());
        let internet_v4 = routes.iter().copied().find(outside).unwrap_or(routes[0]);
        let internet_v6 = find(PROBE_V6.into());

        let mut dns: Vec<Dns> = Vec::new();
        for adapter in &adapters {
            for &server in adapter.dns.iter().filter(|ip| !is_placeholder(ip)) {
                if dns.iter().any(|d| d.server == server) {
                    continue;
                }
                let private =
                    server.is_loopback() || adapter.vpn.is_some() || find(server).is_some_and(|i| adapters[i].vpn.is_some());
                dns.push(Dns { server, adapter: adapter.name.clone(), private });
            }
        }
        Self { internet_v4, internet_v6, dns, adapters }
    }

    pub fn v4(&self) -> Option<&Adapter> {
        self.internet_v4.map(|i| &self.adapters[i])
    }

    pub fn v6(&self) -> Option<&Adapter> {
        self.internet_v6.map(|i| &self.adapters[i])
    }
}

/// Site-local addresses Windows lists when an adapter has no IPv6 DNS of its own.
fn is_placeholder(ip: &IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if v6.segments()[0] == 0xfec0)
}

/// Bytes an adapter has received and sent since Windows made it. A counter read, not traffic.
pub fn octets(luid: u64) -> Option<(u64, u64)> {
    let mut row = MIB_IF_ROW2 { InterfaceLuid: NET_LUID_LH { Value: luid }, ..Default::default() };
    // SAFETY: the row is a local of the type the call fills in.
    unsafe { GetIfEntry2(&mut row) }.is_ok().then_some((row.InOctets, row.OutOctets))
}

fn vpn_of(description: &str, if_type: u32) -> Option<Kind> {
    let d = description.to_ascii_lowercase();
    if d.contains("cloudflare warp") {
        Some(Kind::Warp)
    } else if d.contains("tailscale") {
        Some(Kind::Tailscale)
    } else if d.contains("wireguard") {
        Some(Kind::WireGuard)
    } else if d.starts_with("wan miniport") && if_type != IF_TYPE_PPP_OVER_ETHERNET {
        Some(Kind::Windows)
    } else {
        None
    }
}

fn adapters() -> Vec<Adapter> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    // u64 keeps the buffer aligned for the structs Windows writes into it.
    let mut buf: Vec<u64> = vec![0; 4 * 1024];
    for _ in 0..4 {
        let mut bytes = (buf.len() * 8) as u32;
        let head = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        match unsafe { GetAdaptersAddresses(AF_UNSPEC.0.into(), flags, None, Some(head), &mut bytes) } {
            0 => return unsafe { walk(head) },
            code if code == ERROR_BUFFER_OVERFLOW.0 => buf.resize(bytes as usize / 8 + 512, 0),
            _ => break,
        }
    }
    Vec::new()
}

/// # Safety
/// `next` heads a list filled in by `GetAdaptersAddresses`.
unsafe fn walk(mut next: *const IP_ADAPTER_ADDRESSES_LH) -> Vec<Adapter> {
    let mut out = Vec::new();
    unsafe {
        while let Some(a) = next.as_ref() {
            next = a.Next;
            if a.OperStatus != IfOperStatusUp || a.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                continue;
            }
            let mut dns = Vec::new();
            let mut server = a.FirstDnsServerAddress;
            while let Some(s) = server.as_ref() {
                dns.extend(ip_of(s.Address.lpSockaddr));
                server = s.Next;
            }
            let mut addresses = Vec::new();
            let mut own = a.FirstUnicastAddress;
            while let Some(address) = own.as_ref() {
                let link_local = |ip: &IpAddr| matches!(ip, IpAddr::V6(v6) if v6.segments()[0] & 0xffc0 == 0xfe80);
                addresses.extend(ip_of(address.Address.lpSockaddr).filter(|ip| !link_local(ip)));
                own = address.Next;
            }
            out.push(Adapter {
                name: a.FriendlyName.to_string().unwrap_or_default(),
                vpn: vpn_of(&a.Description.to_string().unwrap_or_default(), a.IfType),
                dns,
                addresses,
                mtu: a.Mtu,
                luid: a.Luid.Value,
                index_v4: a.Anonymous1.Anonymous.IfIndex,
                index_v6: a.Ipv6IfIndex,
            });
        }
    }
    out
}

/// # Safety
/// `addr` is null or points to a socket address of the family it names.
unsafe fn ip_of(addr: *const SOCKADDR) -> Option<IpAddr> {
    unsafe {
        match addr.as_ref()?.sa_family {
            AF_INET => {
                let v4 = &*addr.cast::<SOCKADDR_IN>();
                Some(Ipv4Addr::from(u32::from_be(v4.sin_addr.S_un.S_addr)).into())
            }
            AF_INET6 => {
                let v6 = &*addr.cast::<SOCKADDR_IN6>();
                // Windows reports IPv4 servers on a dual-stack adapter as ::ffff:a.b.c.d, which
                // would hide a resolver on this PC.
                Some(IpAddr::V6(Ipv6Addr::from(v6.sin6_addr.u.Byte)).to_canonical())
            }
            _ => None,
        }
    }
}

/// The interface Windows would send a packet for `ip` through.
fn best_interface(ip: IpAddr) -> Option<u32> {
    let mut target = SOCKADDR_INET::default();
    match ip {
        IpAddr::V4(v4) => {
            target.Ipv4.sin_family = AF_INET;
            target.Ipv4.sin_addr.S_un.S_addr = u32::from(v4).to_be();
        }
        IpAddr::V6(v6) => {
            target.Ipv6.sin6_family = AF_INET6;
            target.Ipv6.sin6_addr.u.Byte = v6.octets();
        }
    }
    let mut route = MIB_IPFORWARD_ROW2::default();
    let mut source = SOCKADDR_INET::default();
    let found = unsafe { GetBestRoute2(None, 0, None, &target, 0, &mut route, &mut source) };
    found.is_ok().then_some(route.InterfaceIndex)
}

type Changed = Box<dyn Fn() + Send + Sync>;

/// Keeps a callback registered with Windows for as long as it lives.
pub struct RouteWatch {
    handle: HANDLE,
    changed: *mut Changed,
}

/// Calls `changed` on a system thread whenever the routing table changes, which every VPN going
/// up or down does. One connection can change hundreds of routes, so `changed` must be cheap.
pub fn watch_routes(changed: impl Fn() + Send + Sync + 'static) -> Option<RouteWatch> {
    unsafe extern "system" fn relay(context: *const c_void, _row: *const MIB_IPFORWARD_ROW2, _kind: MIB_NOTIFICATION_TYPE) {
        // `context` is the box `watch_routes` leaked, alive until the watch is dropped.
        let changed = unsafe { &*context.cast::<Changed>() };
        changed();
    }
    let changed: *mut Changed = Box::into_raw(Box::new(Box::new(changed)));
    let mut handle = HANDLE::default();
    let registered = unsafe { NotifyRouteChange2(AF_UNSPEC, Some(relay), changed.cast(), false, &mut handle) };
    if registered.is_ok() {
        Some(RouteWatch { handle, changed })
    } else {
        drop(unsafe { Box::from_raw(changed) });
        None
    }
}

impl Drop for RouteWatch {
    fn drop(&mut self) {
        unsafe {
            // Returns only once no callback is running any more, so the box can go.
            let _ = CancelMibChangeNotify2(self.handle);
            drop(Box::from_raw(self.changed));
        }
    }
}

#[cfg(test)]
impl Adapter {
    pub fn fake(vpn: Option<Kind>) -> Self {
        Self { name: "fake".into(), vpn, dns: Vec::new(), addresses: Vec::new(), mtu: 0, luid: 0, index_v4: 0, index_v6: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapters_are_matched_to_their_vpn() {
        assert_eq!(vpn_of("Cloudflare WARP Interface Tunnel", 53), Some(Kind::Warp));
        assert_eq!(vpn_of("WireGuard Tunnel", 53), Some(Kind::WireGuard));
        assert_eq!(vpn_of("Tailscale Tunnel", 53), Some(Kind::Tailscale));
        assert_eq!(vpn_of("WAN Miniport (IKEv2)", 23), Some(Kind::Windows));
        assert_eq!(vpn_of("WAN Miniport (PPPOE)", IF_TYPE_PPP_OVER_ETHERNET), None);
        assert_eq!(vpn_of("Intel(R) Wi-Fi 6 AX201", 71), None);
    }

    #[test]
    fn mapped_ipv4_dns_server_is_read_as_ipv4() {
        let mut addr = SOCKADDR_IN6 { sin6_family: AF_INET6, ..Default::default() };
        addr.sin6_addr.u.Byte = Ipv4Addr::new(127, 0, 2, 2).to_ipv6_mapped().octets();
        let ip = unsafe { ip_of((&raw const addr).cast()) }.unwrap();
        assert_eq!(ip, IpAddr::V4(Ipv4Addr::new(127, 0, 2, 2)));
        assert!(ip.is_loopback());
    }

    #[test]
    fn loopback_routes_to_an_interface() {
        assert!(best_interface(Ipv4Addr::LOCALHOST.into()).is_some());
    }
}
