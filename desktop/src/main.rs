#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

//! `cordis-desktop`: the Windows and Mac host (Decisions/0022).
//!
//! GPUI owns the window. `cordis-ui` paints the chrome; each terminal is a
//! `cordis_view::TerminalView`, which draws into a child surface of its own
//! where the workspace lays it out. Sessions run on a tokio runtime and are `cordis-core`'s, so input
//! encoding and frame deltas are the SDK's. What only a platform has
//! is `platform/`; the Apple services are `apple/`, reached from there.

mod access_sign_in;
mod apple;
#[cfg(unix)]
mod askpass_server;
mod builtins;
mod cache;
mod canvas;
#[cfg(any(windows, target_os = "macos"))]
mod choice_menu;
mod close;
mod commands;
mod connect;
#[cfg(any(windows, target_os = "macos"))]
mod dialog;
#[cfg(any(target_os = "macos", windows))]
mod file_edit;
mod files_shelf;
mod handoff;
mod home_access;
mod host_library;
mod hosting;
mod intents;
mod menu_bar;
mod menus;
mod open_path;
mod palette;
mod pane;
#[cfg(any(windows, target_os = "macos"))]
mod picker_window;
mod platform;
mod plugin_host;
#[cfg(target_os = "macos")]
mod remote_login;
mod settings_extensions;
mod settings_window;
mod shared_hosts;
#[cfg(feature = "snapshot")]
mod snapshot;
mod stall_watch;
mod theme;
mod workspace;

fn main() {
    // First, before anything is opened: `ssh` asking a question through
    // this executable is a relay, not the app (`askpass`).
    if let Some(status) = cordis_desktop_core::askpass::from_environment() {
        std::process::exit(status);
    }
    settle_locale();
    #[cfg(windows)]
    let ssh_link = match platform::ssh_link_argument(std::env::args().skip(1)) {
        Ok(link) => link,
        Err(error) => {
            eprintln!("cordis-desktop: {error}");
            std::process::exit(1);
        }
    };
    #[cfg(windows)]
    let check_plugin_arguments = ssh_link.is_none();
    #[cfg(not(windows))]
    let check_plugin_arguments = true;
    // Before anything reads or makes the support folder.
    #[cfg(target_os = "macos")]
    platform::adopt_container();
    // Before anything reads `~/.ssh` or a chosen folder — a package folder
    // the command line installs from included.
    platform::reach_kept_folders();
    if check_plugin_arguments {
        match cordis_desktop_core::web_plugins::from_command_line() {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => {
                eprintln!("cordis-desktop: {error}");
                std::process::exit(1);
            }
        }
    }
    #[cfg(feature = "snapshot")]
    if let Some(out) = std::env::var_os("CORDIS_SNAPSHOT_DIR") {
        return snapshot::pages(out.into());
    }
    let open = open_argument(std::env::args().skip(1));
    #[cfg(target_os = "macos")]
    let _instance = match platform::mac_instance::claim(open.as_deref()) {
        Ok(Some(instance)) => instance,
        Ok(None) => return,
        Err(error) => {
            eprintln!("cordis-desktop: {error}");
            std::process::exit(1);
        }
    };
    // The plugins the app ships, in place before any is read.
    #[cfg(target_os = "macos")]
    if let (Some(bundled), Some(root)) =
        (platform::bundled_plugins(), cordis_desktop_core::web_plugins::directory())
    {
        let store = cordis_desktop_core::plugins::store_path();
        cordis_desktop_core::web_plugins::align_bundled(&bundled, &root, store.as_deref());
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    platform::load_apple_services();
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    platform::notifications::install();
    // A launch by a password manager's export: before the scene connects.
    platform::catch_activities();
    #[cfg(windows)]
    let launch = ssh_link.as_ref().map_or_else(
        || platform::Launch::Workspace(open.as_deref()),
        |(url, _)| platform::Launch::SshLink(url),
    );
    #[cfg(windows)]
    let _instance = match platform::claim_instance(launch) {
        Ok(Some(instance)) => instance,
        Ok(None) => return,
        Err(error) => {
            eprintln!("cordis-desktop: {error}");
            std::process::exit(1);
        }
    };
    if let Err(error) = workspace::run(
        open,
        #[cfg(windows)]
        ssh_link.map(|(_, destination)| destination),
    ) {
        eprintln!("cordis-desktop: {error}");
        std::process::exit(1);
    }
}

/// Makes this process's locale the one every shell is given
/// (`cordis_desktop_core::locale::settled`): `LANG` set to it, and `LC_ALL`
/// and any category a host cannot use taken out. Everything started from
/// here inherits the process's environment — the local shell, `ssh` and the
/// commands beside them — and an inherited `LC_ALL=C` or `LC_CTYPE=UTF-8`
/// would outrank the `LANG` they are handed.
fn settle_locale() {
    let Some(settled) = cordis_desktop_core::locale::settled() else { return };
    // SAFETY: called first thing in `main`, before anything that could start
    // a thread — no runtime, no window, no plugin — so no other thread can
    // be reading the environment while it changes.
    unsafe {
        std::env::set_var("LANG", &settled.lang);
        for name in &settled.remove {
            std::env::remove_var(name);
        }
    }
}

/// `Cordis.app --open lab`: the saved host to connect to at launch, by its
/// name or address. The command line wins over opening this machine.
fn open_argument(mut args: impl Iterator<Item = String>) -> Option<String> {
    args.by_ref().find(|arg| arg == "--open")?;
    args.next().filter(|name| !name.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::open_argument;

    /// Each Windows GPUI compositor needs a fresh process. Rerun just the
    /// current libtest case there, then report its exit status in the parent.
    #[cfg(windows)]
    pub(crate) fn in_compositor_process() -> bool {
        const CHILD_TEST: &str = "CORDIS_COMPOSITOR_TEST";
        let thread = std::thread::current();
        let name = thread.name().expect("named libtest thread");
        assert!(name.contains("::"), "expected the full libtest name, got {name}");
        if std::env::var(CHILD_TEST).as_deref() == Ok(name) {
            return true;
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--ignored", "--test-threads=1"])
            .env(CHILD_TEST, name)
            .status()
            .expect("start the compositor test process");
        assert!(status.success(), "{name} exited with {status}");
        false
    }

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
