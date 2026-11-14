//! `tether-desktop`: the Windows and Mac host (Decisions/0022).
//!
//! GPUI owns the window. `tether-ui` paints the chrome; each tab's terminal
//! is `tether-render` drawing into a child surface laid over the terminal
//! rect. Sessions run on a tokio runtime and are `tether-ffi` objects, so
//! input encoding and frame deltas are the SDK's. What only a platform has
//! is `platform/`; the Apple services are `apple/`, reached from there.

mod access_sign_in;
mod apple;
mod askpass_server;
mod builtins;
mod canvas;
mod close;
mod commands;
mod connect;
#[cfg(target_os = "macos")]
mod file_edit;
mod files_shelf;
mod host_library;
mod hosting;
mod ime;
mod menu_bar;
mod menus;
mod open_path;
mod palette;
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
    // First, before anything is opened: `ssh` asking a question through
    // this executable is a relay, not the app (`askpass`).
    if let Some(status) = tether_desktop::askpass::from_environment() {
        std::process::exit(status);
    }
    match tether_desktop::web_plugins::from_command_line() {
        Ok(true) => return,
        Ok(false) => {}
        Err(error) => {
            eprintln!("tether-desktop: {error}");
            std::process::exit(1);
        }
    }
    #[cfg(feature = "snapshot")]
    if let Some(out) = std::env::var_os("TETHER_SNAPSHOT_DIR") {
        return snapshot::pages(out.into());
    }
    #[cfg(target_os = "macos")]
    platform::mac_notifications::install();
    let open = open_argument(std::env::args().skip(1));
    if let Err(error) = workspace::run(open) {
        eprintln!("tether-desktop: {error}");
        std::process::exit(1);
    }
}

/// `Tether.app --open lab`: the saved host to connect to at launch, by its
/// name or address. The command line wins over opening this machine.
fn open_argument(mut args: impl Iterator<Item = String>) -> Option<String> {
    args.by_ref().find(|arg| arg == "--open")?;
    args.next().filter(|name| !name.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::open_argument;

    fn args(text: &[&str]) -> impl Iterator<Item = String> {
        text.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn open_names_the_next_argument() {
        assert_eq!(open_argument(args(&["--open", "lab"])), Some("lab".into()));
        assert_eq!(open_argument(args(&["-psn_0_1", "--open", "Lab GPU"])), Some("Lab GPU".into()));
        assert_eq!(open_argument(args(&["--open"])), None);
        assert_eq!(open_argument(args(&["--open", " "])), None);
        assert_eq!(open_argument(args(&["lab"])), None);
    }
}
