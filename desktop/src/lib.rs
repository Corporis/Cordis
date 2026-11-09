//! The desktop host's own logic, free of any toolkit.
//!
//! The window, the chrome view and the terminal surface are the binary
//! (`--features gui`). What is here is what a host decides — which tab is
//! selected, which key is which — so the commit gate tests it without
//! compiling GPUI.

pub mod activity;
pub mod config_import;
pub mod dialog;
pub mod foreground;
pub mod hosts;
pub mod keys;
pub mod known_hosts;
pub mod labels;
pub mod library;
pub mod links;
pub mod login;
pub mod plugins;
pub mod selection;
pub mod settings;
pub mod split;
pub mod ssh_config;
pub mod tab_menu;
pub mod totp;
pub mod workspaces;
