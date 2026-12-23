//! Finds the VPN clients and checks who signed them. A client whose signature is broken, or
//! belongs to someone else, is never run.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::Win32::Foundation::{HWND, INVALID_HANDLE_VALUE};
use windows::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL,
    WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::core::{HSTRING, PCWSTR};

use super::{Res, from_buf, program_files};

pub struct Client {
    pub name: &'static str,
    pub exe: PathBuf,
    publisher: &'static str,
    /// The exe's modification time at the last check; `None` while it is not installed.
    checked: Option<SystemTime>,
    verdict: Res<()>,
}

impl Client {
    fn new(name: &'static str, path: &str, publisher: &'static str) -> Self {
        Self { name, exe: program_files().join(path), publisher, checked: None, verdict: Err(String::new()) }
    }

    pub fn warp() -> Self {
        Self::new("Cloudflare WARP", r"Cloudflare\Cloudflare WARP\warp-cli.exe", "Cloudflare, Inc.")
    }

    pub fn wireguard() -> Self {
        Self::new("WireGuard", r"WireGuard\wireguard.exe", "WireGuard LLC")
    }

    pub fn tailscale() -> Self {
        Self::new("Tailscale", r"Tailscale\tailscale.exe", "Tailscale Inc.")
    }

    /// Verifies again only when the file changed, so polling stays cheap.
    pub fn refresh(&mut self) {
        let stamp = std::fs::metadata(&self.exe).and_then(|m| m.modified()).ok();
        if stamp == self.checked {
            return;
        }
        self.checked = stamp;
        if stamp.is_some() {
            self.verdict = signer(&self.exe).and_then(|found| {
                (found == self.publisher).then_some(()).ok_or_else(|| format!("Signed by \"{found}\", not {}", self.publisher))
            });
        }
    }

    pub fn installed(&self) -> bool {
        self.checked.is_some()
    }

    pub fn publisher(&self) -> &'static str {
        self.publisher
    }

    pub fn verdict(&self) -> &Res<()> {
        &self.verdict
    }

    /// The executable, once it is known to be the real one.
    pub fn trusted(&self) -> Res<&Path> {
        if !self.installed() {
            return Err(format!("{} is not installed", self.name));
        }
        match &self.verdict {
            Ok(()) => Ok(&self.exe),
            Err(why) => Err(format!("{} was not run. {why}", self.name)),
        }
    }
}

/// The publisher named on a valid Authenticode signature.
pub fn signer(path: &Path) -> Res<String> {
    let file = HSTRING::from(path.as_os_str());
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(file.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        // No network access: the check has to work while a VPN is half up.
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let nobody = HWND(INVALID_HANDLE_VALUE.0);
    unsafe {
        let status = WinVerifyTrust(nobody, &mut action, (&raw mut data).cast());
        let name = if status == 0 { signer_name(&data) } else { None };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(nobody, &mut action, (&raw mut data).cast());
        name.ok_or_else(|| "The digital signature is not valid".into())
    }
}

/// # Safety
/// `data` holds the state of a verification that has not been closed yet.
unsafe fn signer_name(data: &WINTRUST_DATA) -> Option<String> {
    unsafe {
        let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0);
        if signer.is_null() || (*signer).csCertChain == 0 {
            return None;
        }
        let certificate = (*(*signer).pasCertChain).pCert;
        let mut name = [0u16; 256];
        CertGetNameStringW(certificate, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut name));
        Some(from_buf(&name)).filter(|n| !n.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsigned_file_is_rejected() {
        assert!(signer(&std::env::current_exe().unwrap()).is_err());
    }
}
