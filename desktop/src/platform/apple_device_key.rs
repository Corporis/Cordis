//! This device's own SSH key (Decisions/0035): P-256, made in the Secure
//! Enclave the first time it is asked for, Touch ID or the passcode to
//! sign, and never exported, synced or backed up. Only its public half
//! leaves, in the authorizations the library keeps. Like the passwords
//! (`apple_keychain`), it needs the team-signed bundle's keychain group: an
//! ad-hoc build is told no, and says so.

use std::sync::{Arc, Mutex};

use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::item::{
    ItemClass, ItemSearchOptions, KeyClass, Limit, Reference, SearchResult,
};
use security_framework::key::{Algorithm, SecKey};
use security_framework_sys::access_control::{
    kSecAccessControlPrivateKeyUsage, kSecAccessControlUserPresence,
};
use security_framework_sys::item::{
    kSecAttrAccessControl, kSecAttrIsPermanent, kSecAttrKeySizeInBits, kSecAttrKeyType,
    kSecAttrKeyTypeECSECPrimeRandom, kSecAttrLabel, kSecAttrTokenID, kSecAttrTokenIDSecureEnclave,
    kSecPrivateKeyAttrs,
};
use tether_core::ssh::{DeviceKey, KeyError};

/// The key's one name in this device's keychain, fixed as the passwords'
/// is, so a build signed under another bundle identifier finds it.
const LABEL: &str = "Roy-Kid.Tether.device-key";
/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;
/// `errSecUserCanceled`: the Touch ID or passcode sheet dismissed.
const CANCELLED: isize = -128;

/// The Enclave key, and its public half as an OpenSSH line.
struct EnclaveKey {
    key: SecKey,
    public: String,
}

/// Found once, then remembered for the run: a login asks on every dial.
static KNOWN: Mutex<Option<Arc<EnclaveKey>>> = Mutex::new(None);

/// This device's key, if it has made one. Asking never makes it.
pub fn existing() -> Option<Arc<dyn DeviceKey>> {
    if let Some(known) = KNOWN.lock().ok()?.clone() {
        return Some(known);
    }
    let key = match find() {
        Ok(key) => key?,
        Err(error) => {
            eprintln!("tether-desktop: device key: {error}");
            return None;
        }
    };
    remembered(key).ok().map(|key| key as Arc<dyn DeviceKey>)
}

/// This device's key, made now if it has none: what installing it on a
/// host asks for.
pub fn made() -> Result<Arc<dyn DeviceKey>, String> {
    if let Some(key) = existing() {
        return Ok(key);
    }
    Ok(remembered(make()?)?)
}

fn remembered(key: SecKey) -> Result<Arc<EnclaveKey>, String> {
    let public = key.public_key().ok_or("the Secure Enclave key has no public half")?;
    let point = public.external_representation().ok_or("its public half could not be read")?;
    let public = tether_core::ssh::p256_public_key(point.bytes(), "").map_err(|e| e.to_string())?;
    let known = Arc::new(EnclaveKey { key, public });
    if let Ok(mut slot) = KNOWN.lock() {
        *slot = Some(Arc::clone(&known));
    }
    Ok(known)
}

fn find() -> Result<Option<SecKey>, String> {
    let mut options = ItemSearchOptions::new();
    options
        .class(ItemClass::key())
        .key_class(KeyClass::private())
        .label(LABEL)
        .load_refs(true)
        .limit(Limit::Max(1));
    #[cfg(target_os = "macos")]
    options.ignore_legacy_keychains();
    let results = match options.search() {
        Ok(results) => results,
        Err(error) if error.code() == NOT_FOUND => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    Ok(results.into_iter().find_map(|result| match result {
        SearchResult::Ref(Reference::Key(key)) => Some(key),
        _ => None,
    }))
}

fn make() -> Result<SecKey, String> {
    let flags = kSecAccessControlPrivateKeyUsage | kSecAccessControlUserPresence;
    let access = SecAccessControl::create_with_protection(
        Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
        flags,
    )
    .map_err(|error| error.to_string())?;
    let name = |constant| unsafe { CFString::wrap_under_get_rule(constant) };
    let private: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[
        (name(unsafe { kSecAttrIsPermanent }), CFBoolean::true_value().as_CFType()),
        (name(unsafe { kSecAttrLabel }), CFString::new(LABEL).as_CFType()),
        (name(unsafe { kSecAttrAccessControl }), access.as_CFType()),
    ]);
    #[allow(unused_mut)]
    let mut attributes = vec![
        (
            name(unsafe { kSecAttrKeyType }),
            name(unsafe { kSecAttrKeyTypeECSECPrimeRandom }).as_CFType(),
        ),
        (name(unsafe { kSecAttrKeySizeInBits }), CFNumber::from(256).as_CFType()),
        (
            name(unsafe { kSecAttrTokenID }),
            name(unsafe { kSecAttrTokenIDSecureEnclave }).as_CFType(),
        ),
        (name(unsafe { kSecPrivateKeyAttrs }), private.as_CFType()),
    ];
    #[cfg(target_os = "macos")]
    attributes.push((
        name(unsafe { security_framework_sys::item::kSecUseDataProtectionKeychain }),
        CFBoolean::true_value().as_CFType(),
    ));
    let attributes = CFDictionary::from_CFType_pairs(&attributes);
    // `SecKey::new` sets the private key's attributes only on a Mac: on an
    // iPhone its key would be neither kept nor guarded by Touch ID.
    #[allow(deprecated)]
    SecKey::generate(attributes.to_untyped()).map_err(|error| error.to_string())
}

#[async_trait::async_trait]
impl DeviceKey for EnclaveKey {
    fn public_key(&self) -> String {
        self.public.clone()
    }

    /// Asks the Enclave, off the async threads: the system may show its
    /// Touch ID or passcode sheet and wait for the person.
    async fn sign(&self, data: &[u8]) -> Result<Vec<u8>, KeyError> {
        let (key, data) = (self.key.clone(), data.to_vec());
        let signed = tokio::task::spawn_blocking(move || {
            key.create_signature(Algorithm::ECDSASignatureMessageX962SHA256, &data)
                .map_err(|error| (error.code(), error.description().to_string()))
        })
        .await
        .map_err(|error| KeyError::Unreadable { cause: error.to_string() })?;
        signed.map_err(|(code, description)| match code {
            CANCELLED => KeyError::Locked,
            _ => KeyError::Unreadable {
                cause: format!("the Secure Enclave would not sign: {description}"),
            },
        })
    }
}
