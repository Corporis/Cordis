//! `tether-desktop`: the Windows and Mac host (Decisions/0022).
//!
//! GPUI owns the window. `tether-ui` paints the chrome; each tab's terminal
//! is `tether-render` drawing into a child surface laid over the terminal
//! rect. Sessions run on a tokio runtime and are the same `tether-ffi`
//! objects the Swift and C# hosts use, so input encoding and frame deltas
//! are one implementation. What only a platform has is `platform/`.

mod builtins;
mod canvas;
mod close;
mod connect;
mod host_library;
mod hosting;
mod ime;
mod menus;
mod pane;
mod platform;
mod plugin_host;
mod pointer;
mod settings_extensions;
mod settings_window;
#[cfg(feature = "snapshot")]
mod snapshot;
mod workspace;

fn main() {
    #[cfg(feature = "snapshot")]
    if let Some(out) = std::env::var_os("TETHER_SNAPSHOT_DIR") {
        return snapshot::pages(out.into());
    }
    if let Err(error) = workspace::run() {
        eprintln!("tether-desktop: {error}");
        std::process::exit(1);
    }
}
