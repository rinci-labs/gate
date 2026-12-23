//! VPNs built into Windows: the IKEv2, SSTP, L2TP, and PPTP entries from Settings. Windows keeps
//! their credentials; this app never sees them.

use std::time::Duration;

use windows::Win32::NetworkManagement::Rras::{
    RASCONNW, RASENTRYNAMEW, RASENTRYW, RASET_Vpn, RasEnumConnectionsW, RasEnumEntriesW, RasGetEntryPropertiesW,
};
use windows::core::{HSTRING, PCWSTR};

use super::{Kind, Profile, State, argument};
use crate::system::proc::run;
use crate::system::{Res, from_buf, system32};

const ERROR_BUFFER_TOO_SMALL: u32 = 603;
/// rasdial's exit codes for "wrong or missing user name and password".
const NO_CREDENTIALS: [i32; 2] = [691, 703];

fn entries() -> Vec<String> {
    let item = RASENTRYNAMEW { dwSize: size_of::<RASENTRYNAMEW>() as u32, ..Default::default() };
    let mut buf = vec![item; 1];
    loop {
        let mut bytes = (buf.len() * size_of::<RASENTRYNAMEW>()) as u32;
        let mut count = 0;
        match unsafe { RasEnumEntriesW(PCWSTR::null(), PCWSTR::null(), Some(buf.as_mut_ptr()), &mut bytes, &mut count) } {
            0 => {
                buf.truncate(count as usize);
                // Copied out first: the struct is packed.
                return buf.iter().map(|e| from_buf(&{ e.szEntryName })).collect();
            }
            // `bytes` now holds the size Windows needs.
            ERROR_BUFFER_TOO_SMALL if needed(bytes, size_of::<RASENTRYNAMEW>()) > buf.len() => {
                buf.resize(needed(bytes, size_of::<RASENTRYNAMEW>()), item);
            }
            _ => return Vec::new(),
        }
    }
}

/// How many items of `size` bytes a buffer of `bytes` holds, rounded up.
fn needed(bytes: u32, size: usize) -> usize {
    (bytes as usize).div_ceil(size)
}

/// Dial-up and PPPoE share the phonebook. Those are internet connections, and treating one as a
/// VPN would cut the user off when another VPN connects.
fn is_vpn(name: &str) -> bool {
    let name = HSTRING::from(name);
    let mut bytes = 0;
    unsafe {
        RasGetEntryPropertiesW(PCWSTR::null(), &name, None, &mut bytes, None, None);
        if (bytes as usize) < size_of::<RASENTRYW>() {
            return false;
        }
        // u64 keeps the buffer aligned for the struct Windows writes into it.
        let mut buf = vec![0u64; bytes as usize / 8 + 1];
        let entry = buf.as_mut_ptr().cast::<RASENTRYW>();
        (*entry).dwSize = size_of::<RASENTRYW>() as u32;
        RasGetEntryPropertiesW(PCWSTR::null(), &name, Some(entry), &mut bytes, None, None) == 0 && (*entry).dwType == RASET_Vpn
    }
}

fn connected() -> Vec<String> {
    let item = RASCONNW { dwSize: size_of::<RASCONNW>() as u32, ..Default::default() };
    let mut buf = vec![item; 4];
    loop {
        let mut bytes = (buf.len() * size_of::<RASCONNW>()) as u32;
        let mut count = 0;
        match unsafe { RasEnumConnectionsW(Some(buf.as_mut_ptr()), &mut bytes, &mut count) } {
            0 => {
                buf.truncate(count as usize);
                return buf.iter().map(|c| from_buf(&{ c.szEntryName })).collect();
            }
            // More connections than fit: an empty answer here would show them all as off.
            ERROR_BUFFER_TOO_SMALL if needed(bytes, size_of::<RASCONNW>()) > buf.len() => {
                buf.resize(needed(bytes, size_of::<RASCONNW>()), item);
            }
            _ => return Vec::new(),
        }
    }
}

pub fn profiles() -> Vec<Profile> {
    let names: Vec<_> = entries().into_iter().filter(|name| is_vpn(name)).collect();
    if names.is_empty() {
        return Vec::new();
    }
    let up = connected();
    names
        .into_iter()
        .map(|name| Profile {
            kind: Kind::Windows,
            state: if up.contains(&name) { State::On } else { State::Off },
            detail: "Built into Windows".into(),
            locked: false,
            id: name.clone(),
            name,
        })
        .collect()
}

/// Dials with the credentials Windows saved for the entry.
pub fn connect(name: &str) -> Res<()> {
    let out = run(&system32().join("rasdial.exe"), &[argument(name)?], Duration::from_secs(45))?;
    if NO_CREDENTIALS.contains(&out.code) {
        return Err("No saved sign-in. Connect once from Windows Settings first".into());
    }
    out.into_result().map(drop)
}

pub fn disconnect(name: &str) -> Res<()> {
    run(&system32().join("rasdial.exe"), &[argument(name)?, "/disconnect"], Duration::from_secs(15))?.into_result().map(drop)
}
