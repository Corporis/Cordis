//! The pages Settings shows, each built from what it shows.

mod general;
mod host;
mod hosts;
pub(super) mod keys;
mod network;
mod security;

pub(super) use self::general::{general_page, history_limit_label, history_page, last_tab_label};
pub(super) use self::host::host_page;
pub(crate) use self::hosts::{jump_choices, page};
pub(super) use self::keys::{KeyEntry, KeysForm, key_bindings_page};
#[cfg(feature = "snapshot")]
pub(super) use self::network::network_sample;
pub(super) use self::network::{ADOPT, Cloudflare, DROP, Known, REVOKE, in_use, network_page};
pub(super) use self::security::{DELETE_PASSWORD, FORGET_PIN, security_page};
