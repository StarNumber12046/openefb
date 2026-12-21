use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::PathBuf;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The installation-bound identity that the efbX backend associates with
/// this Windows installation.
///
/// The original connector derives the identity from the Windows
/// `MachineGuid`, stores it under `%LOCALAPPDATA%\efbX\DeviceIdentity.json`
/// and refuses to accept a server-registered identity that does not match.
#[derive(Debug, Clone)]
pub(crate) struct DeviceIdentity {
    identity: String,
    installation: String,
    committed: bool,
}

impl DeviceIdentity {
    pub(crate) fn identity(&self) -> &str {
        &self.identity
    }
}

/// Reads and writes the original `DeviceIdentity.json` file.
pub(crate) struct DeviceIdentityStore {
    path: PathBuf,
    installation: Option<String>,
}

impl DeviceIdentityStore {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            installation: None,
        }
    }

    /// Uses a caller-provided installation key instead of the Windows
    /// `MachineGuid` derived key.
    pub(crate) fn with_installation(path: PathBuf, installation: String) -> Self {
        Self {
            path,
            installation: Some(installation),
        }
    }

    /// Resolves the identity for this installation.
    ///
    /// A saved identity is only reused when it was created for the current
    /// Windows installation. Otherwise the installation key is used, unless
    /// the saved access token still carries a legacy MAC-derived identity.
    pub(crate) fn resolve(
        &self,
        access_token: Option<&str>,
    ) -> Result<DeviceIdentity, std::io::Error> {
        let installation = match &self.installation {
            Some(installation) => installation.clone(),
            None => installation_key()?,
        };

        if let Some(saved) = self.read_saved()? {
            if saved.installation == installation && is_device_identity(&saved.identity) {
                return Ok(DeviceIdentity {
                    identity: saved.identity,
                    installation,
                    committed: true,
                });
            }
        }

        let mut identity = installation.clone();
        if let Some(claim) = access_token.and_then(|token| jwt_claim(token, "macent")) {
            if is_device_identity(&claim) && legacy_device_identities().contains(&claim) {
                identity = claim;
            }
        }

        Ok(DeviceIdentity {
            identity,
            installation,
            committed: false,
        })
    }

    /// Accepts the identity registered by the efbX backend.
    ///
    /// Returns `false` when the backend reports a different identity that
    /// this installation cannot legitimately claim. An empty registered
    /// identity means the backend does not bind devices (for example a local
    /// OpenEFB Instance), and is accepted without device binding.
    pub(crate) fn accept(
        &self,
        identity: &mut DeviceIdentity,
        registered: &str,
    ) -> Result<bool, std::io::Error> {
        if registered.is_empty() {
            return Ok(true);
        }
        if !is_device_identity(registered) {
            return Ok(false);
        }

        if registered != identity.identity {
            if identity.committed || !legacy_device_identities().contains(registered) {
                return Ok(false);
            }
            identity.identity = registered.to_owned();
        }

        if !identity.committed {
            self.write(identity)?;
            identity.committed = true;
        }

        Ok(true)
    }

    fn read_saved(&self) -> Result<Option<SavedIdentity>, std::io::Error> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };

        let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("the saved efbX device identity is invalid: {error}"),
            )
        })?;

        Ok(Some(SavedIdentity {
            installation: value
                .get("installation")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            identity: value
                .get("identity")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }))
    }

    fn write(&self, identity: &DeviceIdentity) -> Result<(), std::io::Error> {
        let parent = self.path.parent().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the device identity path has no parent directory",
            )
        })?;
        std::fs::create_dir_all(parent)?;

        let document = serde_json::json!({
            "installation": identity.installation,
            "identity": identity.identity,
        });
        let bytes = serde_json::to_vec(&document).map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("could not serialize the device identity: {error}"),
            )
        })?;

        let temporary = self.path.with_extension("json.tmp");
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        std::fs::rename(&temporary, &self.path)?;
        Ok(())
    }
}

#[derive(Debug)]
struct SavedIdentity {
    installation: String,
    identity: String,
}

/// The original connector only accepts lowercase 64 character SHA-256 values.
pub(crate) fn is_device_identity(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn hash_identity(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
}

#[cfg(windows)]
fn installation_key() -> Result<String, std::io::Error> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
    use winreg::RegKey;

    let guid = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(
            r"SOFTWARE\Microsoft\Cryptography",
            KEY_READ | KEY_WOW64_64KEY,
        )
        .ok()
        .and_then(|key| key.get_value::<String, _>("MachineGuid").ok())
        .map(|guid| guid.trim().to_ascii_lowercase())
        .filter(|guid| !guid.is_empty())
        .ok_or_else(|| {
            std::io::Error::other("Unable to read this Windows installation's device identity.")
        })?;

    Ok(hash_identity(&format!("efbX-device-v2|{guid}")))
}

#[cfg(not(windows))]
fn installation_key() -> Result<String, std::io::Error> {
    let guid = std::fs::read_to_string("/etc/machine-id")
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .ok_or_else(|| {
            std::io::Error::other("Unable to determine the installation device identity.")
        })?;

    Ok(hash_identity(&format!("efbX-device-v2|{guid}")))
}

/// The legacy MAC-derived identities that the original connector still
/// accepts so that installations registered before the device-identity file
/// existed can migrate their account.
#[cfg(windows)]
fn legacy_device_identities() -> HashSet<String> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_ALL_INTERFACES, IP_ADAPTER_ADDRESSES_LH,
    };

    const AF_UNSPEC: u32 = 0;
    const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
    const IF_TYPE_TUNNEL: u32 = 131;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;

    let mut size: u32 = 16 * 1024;
    let mut buffer = vec![0_u64; (size as usize / 8) + 1];
    let mut addresses = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();

    let mut result = unsafe {
        GetAdaptersAddresses(
            AF_UNSPEC,
            GAA_FLAG_INCLUDE_ALL_INTERFACES,
            None,
            Some(addresses),
            &mut size,
        )
    };
    if result == ERROR_BUFFER_OVERFLOW {
        buffer = vec![0_u64; (size as usize / 8) + 1];
        addresses = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        result = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC,
                GAA_FLAG_INCLUDE_ALL_INTERFACES,
                None,
                Some(addresses),
                &mut size,
            )
        };
    }
    if result != 0 {
        return HashSet::new();
    }

    let machine_name = std::env::var("COMPUTERNAME").unwrap_or_default();
    let user_name = std::env::var("USERNAME").unwrap_or_default();

    let mut identities = HashSet::new();
    let mut current = addresses;
    while !current.is_null() {
        let adapter = unsafe { &*current };
        if adapter.IfType != IF_TYPE_SOFTWARE_LOOPBACK && adapter.IfType != IF_TYPE_TUNNEL {
            let length = adapter.PhysicalAddressLength as usize;
            if length > 0 && length <= adapter.PhysicalAddress.len() {
                let mut mac = String::with_capacity(length * 2);
                for byte in &adapter.PhysicalAddress[..length] {
                    write!(&mut mac, "{byte:02X}").expect("writing to a String cannot fail");
                }
                if !mac.trim().is_empty() {
                    identities.insert(hash_identity(&format!(
                        "efbX-2025-Entropy-Salt|{machine_name}:{user_name}:{mac}"
                    )));
                }
            }
        }
        current = adapter.Next;
    }

    identities
}

#[cfg(not(windows))]
fn legacy_device_identities() -> HashSet<String> {
    HashSet::new()
}

fn jwt_claim(access_token: &str, name: &str) -> Option<String> {
    let mut parts = access_token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let body = base64_url_decode(payload)?;
    let value: Value = serde_json::from_slice(&body).ok()?;
    value.get(name)?.as_str().map(str::to_owned)
}

fn base64_url_decode(input: &str) -> Option<Vec<u8>> {
    let mut body = input.replace('-', "+").replace('_', "/");
    let remainder = body.len() % 4;
    if remainder == 1 {
        return None;
    }
    if remainder > 0 {
        body.push_str(&"=".repeat(4 - remainder));
    }
    BASE64.decode(body).ok()
}

#[cfg(test)]
mod tests {
    use super::{
        hash_identity, is_device_identity, jwt_claim, DeviceIdentity, DeviceIdentityStore,
    };
    use base64::Engine;

    #[test]
    fn accepts_only_lowercase_sha256_identities() {
        assert!(is_device_identity(&"a".repeat(64)));
        assert!(!is_device_identity(&"A".repeat(64)));
        assert!(!is_device_identity(&"a".repeat(63)));
        assert!(!is_device_identity(&"g".repeat(64)));
    }

    #[test]
    fn hashes_identity_values_like_the_original_connector() {
        assert_eq!(
            hash_identity("efbX-device-v2|abc"),
            "a5a8ac6c6245b261e9c06c44da48076f506b46f33fc545627396889620abe492"
        );
    }

    #[test]
    fn reads_the_legacy_identity_claim_from_an_access_token() {
        let payload = serde_json::json!({ "macent": "b".repeat(64) });
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&payload).expect("serialize payload"));
        let token = format!("header.{encoded}.signature");
        assert_eq!(jwt_claim(&token, "macent"), Some("b".repeat(64)));
        assert_eq!(jwt_claim("not-a-token", "macent"), None);
    }

    #[test]
    fn rejects_identity_files_from_other_installations() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-device-identity-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock before the Unix epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).expect("create test directory");
        let path = directory.join("DeviceIdentity.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "installation": "a".repeat(64),
                "identity": "b".repeat(64),
            }))
            .expect("serialize identity"),
        )
        .expect("write identity file");

        let store = DeviceIdentityStore::new(path);
        let mut identity = DeviceIdentity {
            identity: "c".repeat(64),
            installation: "a".repeat(64),
            committed: true,
        };
        assert!(!store
            .accept(&mut identity, &"b".repeat(64))
            .expect("accept identity"));

        let _ = std::fs::remove_dir_all(directory);
    }
}
