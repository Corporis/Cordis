//! The pages Settings shows, each built from what it shows.

mod general;
mod host;
mod hosts;
pub(super) mod keys;
mod network;
mod security;

pub(super) use self::general::{
    HANDOFF_TUNNEL, STYLE_EDIT, STYLE_SHOW, close_label, general_page, history_limit_label,
    history_page, last_tab_label,
};
pub(crate) use self::host::jump_choices;
pub(super) use self::host::{authorize_page, host_page};
pub(crate) use self::hosts::page;
pub(super) use self::keys::{KeyEntry, KeysForm, key_bindings_page};
#[cfg(feature = "snapshot")]
pub(super) use self::network::network_sample;
pub(super) use self::network::{
    ADOPT, Cloudflare, DROP, Known, REVOKE, cloudflare_page, in_use, network_page, ssh_group,
};
pub(super) use self::security::{DELETE_PASSWORD, FORGET_PIN, saved_password_name, security_page};
