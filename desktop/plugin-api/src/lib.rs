//! The desktop host's plugin contract (Decisions/0023).
//!
//! Every plugin — the built-in ones included — is a [`Plugin`] registered
//! with the host, and reaches the host only through what this crate names:
//!
//! - **What a plugin contributes.** An [`Accessory`] that opens its panel in
//!   the inspector, the panel itself ([`Attachment::inspector`]), and rows
//!   in Settings ▸ Extensions ([`Plugin::settings`]).
//! - **What it may ask.** [`Host`]: run work, wait, ask to be redrawn, open
//!   a web address, keep a few strings. [`Lease`]: the session a tab runs
//!   on — a command, a forwarded port.
//!
//! The interface is data. A plugin returns a [`Panel`] or [`Row`]s and the
//! host draws them; what was clicked comes back as an event. Nothing here is
//! a UI toolkit's type, an async runtime's, or the SDK's, so a plugin links
//! none of them. Extension points arrive with the plugin that needs them
//! (spec §22): this is what Ports uses.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

/// What a panel and a settings row are made of.
pub mod ui {
    pub use tether_ui::panel::{Empty, Item, Panel, PanelEvent, TextStyle};
    pub use tether_ui::{Row, SettingsEvent, Tone};
}

pub use ui::{Panel, PanelEvent, Row, SettingsEvent};

/// Work the host runs to completion, on whatever thread it chooses.
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Who a plugin is. `symbol` is an SF Symbol name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    /// Reverse-DNS, unique among registered plugins.
    pub id: String,
    pub name: String,
    pub symbol: String,
    pub summary: String,
}

/// A toggle on the status bar for the plugin's panel in the inspector,
/// beside the terminal (`TabAccessory`, `.inspector`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accessory {
    pub symbol: String,
    pub name: String,
}

pub trait Plugin: Send + Sync + 'static {
    fn metadata(&self) -> Metadata;

    fn accessory(&self) -> Option<Accessory> {
        None
    }

    /// One attachment per terminal, for as long as it is open and the
    /// plugin is enabled.
    fn attach(&self, tab: Tab) -> Box<dyn Attachment>;

    /// Rows under the plugin's switch in Settings ▸ Extensions, shown
    /// while it is enabled.
    fn settings(&self, _host: &dyn Host) -> Vec<Row> {
        Vec::new()
    }

    /// A row of [`Plugin::settings`] changed, by the id the row carried.
    fn setting(&self, _host: &dyn Host, _event: &SettingsEvent) {}
}

/// A plugin on one terminal. Called on the host's UI thread.
pub trait Attachment: Send {
    /// What the inspector shows for this terminal.
    fn inspector(&self) -> Panel {
        Panel::default()
    }

    /// A click on the panel, by the id the item carried.
    fn event(&mut self, _event: PanelEvent) {}

    /// The panel came on screen, or left it.
    fn shown(&mut self, _on: bool) {}

    /// The terminal's session changed: a redial, or a lease gone.
    fn connection_changed(&mut self, _lease: Option<Arc<dyn Lease>>) {}

    /// The terminal closed, or the plugin was turned off.
    fn close(&mut self) {}
}

/// The terminal an attachment is for.
#[derive(Clone)]
pub struct Tab {
    /// The host library's id for the machine; equal for every terminal on it.
    pub host_id: String,
    pub host_label: String,
    /// The session, once there is one.
    pub lease: Option<Arc<dyn Lease>>,
    pub host: Arc<dyn Host>,
}

/// What a plugin may ask of the host. One per plugin: its storage is its own.
pub trait Host: Send + Sync {
    /// Runs `task` to completion.
    fn spawn(&self, task: BoxFuture<()>);

    fn sleep(&self, duration: Duration) -> BoxFuture<()>;

    /// Something a panel shows changed: the host asks for it again.
    fn refresh(&self);

    /// Opens an `http` or `https` address in the browser. Anything else is refused.
    fn open_url(&self, url: &str) -> Result<(), String>;

    /// A string the plugin kept, by key.
    fn get(&self, key: &str) -> Option<String>;

    fn set(&self, key: &str, value: &str);
}

/// A command's bounded output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Where a forwarded port listens on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Forwarded {
    pub local_port: u16,
    /// The shell is on this machine: the program's own port, nothing bound.
    pub already_local: bool,
}

/// The session a terminal runs on: another command where its shell is,
/// and that machine's loopback ports brought here.
pub trait Lease: Send + Sync {
    /// Equal for every terminal on one session; different after a redial.
    fn id(&self) -> u64;

    /// Runs `command` without a terminal. Output and time are bounded.
    fn execute(&self, command: String) -> BoxFuture<Result<Output, String>>;

    /// Listens on `127.0.0.1` here for `port` there. Again for the same
    /// port is the same listener.
    fn forward(&self, port: u16) -> BoxFuture<Result<Forwarded, String>>;

    /// Closes the listener for `port`, and what it accepted.
    fn stop(&self, port: u16);
}
