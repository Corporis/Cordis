//! The desktop host's own logic, which draws nothing.
//!
//! The window, the chrome view and the terminal surface are the binary.
//! What is here is what a host decides — which tab is selected, which key
//! is which — tested without a window.

pub mod activity;
pub mod appearance;
pub mod appearance_menu;
pub mod askpass;
pub mod background;
pub mod cloudflare;
pub mod config_import;
pub mod destination;
pub mod dialog;
pub mod dropped;
pub mod folder_grants;
pub mod foreground;
pub mod handoff;
pub mod handoff_relay;
pub mod history;
pub mod home;
pub mod hosts;
pub mod intents;
pub mod keys;
pub mod known_hosts;
pub mod labels;
pub mod library;
pub mod links;
pub mod live;
pub mod locale;
pub mod login;
pub mod network;
pub mod openssh;
pub mod option_key;
pub mod plugin_return;
pub mod plugins;
pub mod public_address;
pub mod quick;
pub mod sandbox;
pub mod settings;
pub mod shared_hosts;
pub mod shell_tty;
pub mod split;
pub mod ssh_command;
pub mod ssh_config;
pub mod stall;
pub mod status_bar;
pub mod storage;
pub mod sync;
pub mod synced_settings;
pub mod tab_menu;
#[cfg(target_os = "macos")]
pub mod terminal_ssh;
pub mod tokens;
pub mod totp;
pub mod user_style;
pub mod web_plugins;
#[cfg(windows)]
pub mod windows_shell;
pub mod working_directory;
pub mod workspaces;
