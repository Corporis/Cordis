//! This device's keychain items, on a Mac and on an iPhone: generic
//! passwords in the data-protection keychain, this device only, never
//! synchronized. The app is the only writer. On a Mac reading them needs
//! the app's keychain access group, which a team-signed bundle carries
//! (`scripts/build-desktop-app.sh`); an iPhone's keychain is the app's own.

use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
use security_framework::passwords::{
    PasswordOptions, delete_generic_password_options, generic_password,
    set_generic_password_options,
};

/// Saved passwords, one item per host. Only the desktop reads or writes
/// them (Decisions/0029), so this is their one name: fixed rather than
/// derived from the bundle identifier, so a build signed under another
/// (`TETHER_BUNDLE_ID`) still finds the passwords already saved.
pub const PASSWORDS: &str = "Roy-Kid.Tether.host-password";
/// Keys, one-time-code seeds and this device's identity. The Apple services
/// read device credentials under the name the desktop hands them.
pub const CREDENTIALS: &str = "dev.tether.device-credentials";

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

/// The item's text; `None` when there is none.
pub fn read(service: &str, account: &str) -> Result<Option<String>, String> {
    let mut options = PasswordOptions::new_generic_password(service, account);
    options.use_protected_keychain();
    match generic_password(options) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|error| error.to_string()),
        // A password saved before the data-protection keychain is still read.
        Err(error) if error.code() == NOT_FOUND && service == PASSWORDS => {
            match generic_password(PasswordOptions::new_generic_password(service, account)) {
                Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|error| error.to_string()),
                Err(error) if error.code() == NOT_FOUND => Ok(None),
                Err(error) => Err(error.to_string()),
            }
        }
        Err(error) if error.code() == NOT_FOUND => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Creates or replaces the item, labelled as the Mac app labels it.
pub fn write(service: &str, account: &str, label: &str, value: &str) -> Result<(), String> {
    let mut options = PasswordOptions::new_generic_password(service, account);
    options.use_protected_keychain();
    options.set_label(label);
    options.set_access_synchronized(Some(false));
    let access = SecAccessControl::create_with_protection(
        Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
        Default::default(),
    )
    .map_err(|error| error.to_string())?;
    options.set_access_control(access);
    set_generic_password_options(value.as_bytes(), options).map_err(|error| error.to_string())
}

/// Removes the item, and a password's copy in the legacy keychain too.
pub fn forget(service: &str, account: &str) -> Result<(), String> {
    let gone = |result: security_framework::base::Result<()>| match result {
        Ok(()) => Ok(()),
        Err(error) if error.code() == NOT_FOUND => Ok(()),
        Err(error) => Err(error.to_string()),
    };
    let mut options = PasswordOptions::new_generic_password(service, account);
    options.use_protected_keychain();
    gone(delete_generic_password_options(options))?;
    if service == PASSWORDS {
        gone(delete_generic_password_options(PasswordOptions::new_generic_password(
            service, account,
        )))?;
    }
    Ok(())
}

/// Every item of `service`, as its account and label: what Settings ▸
/// Security lists. Never the data — this reads no password. The
/// data-protection keychain first, then the legacy one older items are in
/// — a Mac's alone; an iPhone has the one keychain.
pub fn saved(service: &str) -> Result<Vec<(String, String)>, String> {
    let mut found: Vec<(String, String)> = Vec::new();
    let keychains: &[bool] = if cfg!(target_os = "macos") { &[true, false] } else { &[true] };
    for &protected in keychains {
        let mut options = ItemSearchOptions::new();
        options
            .class(ItemClass::generic_password())
            .service(service)
            .load_attributes(true)
            .limit(Limit::All);
        #[cfg(target_os = "macos")]
        if protected {
            options.ignore_legacy_keychains();
        }
        #[cfg(not(target_os = "macos"))]
        let _ = protected;
        let results = match options.search() {
            Ok(results) => results,
            Err(error) if error.code() == NOT_FOUND => continue,
            Err(error) => return Err(error.to_string()),
        };
        for attributes in results.iter().filter_map(|result| result.simplify_dict()) {
            let Some(account) = attributes.get("acct").filter(|a| uuid::Uuid::parse_str(a).is_ok())
            else {
                continue;
            };
            if !found.iter().any(|(known, _)| known == account) {
                let label = attributes.get("labl").cloned().unwrap_or_else(|| account.clone());
                found.push((account.clone(), label));
            }
        }
    }
    Ok(found)
}
