//! Device-local credentials protected by the current Windows user's DPAPI.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use cordis_desktop_core::storage::write_atomically;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use zeroize::{Zeroize, Zeroizing};

pub const PASSWORDS: &str = "host-password";
pub const CREDENTIALS: &str = "device-credentials";

#[derive(Serialize, Deserialize)]
struct Stored {
    service: String,
    account: String,
    label: String,
    value: String,
}

impl Drop for Stored {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

fn directory(service: &str) -> io::Result<PathBuf> {
    if !matches!(service, PASSWORDS | CREDENTIALS) {
        return Err(io::Error::other("Unknown credential service."));
    }
    let data = dirs::data_local_dir()
        .ok_or_else(|| io::Error::other("Local application data is unavailable."))?;
    Ok(data.join("Cordis").join("Credentials").join(service))
}

fn filename(account: &str) -> String {
    format!("{}.dpapi", cordis_desktop_core::library::hex(&Sha256::digest(account.as_bytes())))
}

fn crypt(bytes: &[u8], protect: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    let size = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    let input = CRYPT_INTEGER_BLOB { cbData: size, pbData: bytes.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI reads the input for the duration of this call and
    // allocates the successful output with LocalAlloc.
    unsafe {
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        let ok = if protect {
            CryptProtectData(&input, null(), null(), null(), null(), flags, &mut output)
        } else {
            CryptUnprotectData(&input, null_mut(), null(), null(), null(), flags, &mut output)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.pbData.is_null() {
            return Ok(Zeroizing::new(Vec::new()));
        }
        let data = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(data.to_vec());
        data.zeroize();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

fn load(path: &Path) -> io::Result<Option<Stored>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let plaintext = crypt(&bytes, false)?;
    serde_json::from_slice(&plaintext).map(Some).map_err(io::Error::other)
}

pub fn read(service: &str, account: &str) -> Result<Option<String>, String> {
    let result = (|| {
        let path = directory(service)?.join(filename(account));
        let Some(mut item) = load(&path)? else { return Ok(None) };
        if item.service != service || item.account != account {
            return Err(io::Error::other("The credential belongs to a different account."));
        }
        Ok(Some(std::mem::take(&mut item.value)))
    })();
    result.map_err(|error| error.to_string())
}

pub fn write(service: &str, account: &str, label: &str, value: &str) -> Result<(), String> {
    let result = (|| {
        let path = directory(service)?.join(filename(account));
        let item = Stored {
            service: service.to_owned(),
            account: account.to_owned(),
            label: label.to_owned(),
            value: value.to_owned(),
        };
        let plaintext = Zeroizing::new(serde_json::to_vec(&item)?);
        write_atomically(&path, &crypt(&plaintext, true)?)
    })();
    result.map_err(|error| error.to_string())
}

pub fn forget(service: &str, account: &str) -> Result<(), String> {
    let directory = directory(service).map_err(|error| error.to_string())?;
    match fs::remove_file(directory.join(filename(account))) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

pub fn saved(service: &str) -> Result<Vec<(String, String)>, String> {
    saved_in(service).map_err(|error| error.to_string())
}

fn saved_in(service: &str) -> io::Result<Vec<(String, String)>> {
    let entries = match fs::read_dir(directory(service)?) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "dpapi")
            && let Some(mut item) = load(&path)?
            && item.service == service
            && uuid::Uuid::parse_str(&item.account).is_ok()
            && entry.file_name() == std::ffi::OsStr::new(&filename(&item.account))
        {
            found.push((std::mem::take(&mut item.account), std::mem::take(&mut item.label)));
        }
    }
    found.sort_unstable();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trips_a_secret_larger_than_a_credential_manager_blob() {
        let secret = "é".repeat(4096);
        let encrypted = crypt(secret.as_bytes(), true).unwrap();
        assert!(!encrypted.windows(secret.len()).any(|bytes| bytes == secret.as_bytes()));
        assert_eq!(crypt(&encrypted, false).unwrap().as_slice(), secret.as_bytes());
    }
}
