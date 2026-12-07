//! Accept SSH protocol launches and offer Cordis in Windows Default apps.

use std::ffi::OsString;
use std::path::Path;
use std::ptr::null;

use cordis_desktop_core::destination::{Destination, split};
use windows::core::HSTRING;
use windows_registry::{CURRENT_USER, Key};
use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

use super::open_with_shell;

const ARGUMENT: &str = "--ssh-link";
const APP: &str = "Cordis";
const HANDLER: &str = "Cordis.SSH";
const CAPABILITIES: &str = r"Software\Cordis\SSHLinks\Capabilities";

pub(super) fn destination(url: &str) -> Option<Destination> {
    let (scheme, address) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("ssh")
        || address.contains(['?', '#', '"', '\\'])
        || address.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let destination = split(&format!("ssh://{address}"))?;
    let safe = |part: &str| {
        !part.contains(['?', '#', '"', '\\', '\u{fffd}']) && !part.chars().any(char::is_control)
    };
    (safe(&destination.host)
        && !destination.host.starts_with('-')
        && destination.port != Some(0)
        && destination
            .user
            .as_deref()
            .is_none_or(|user| safe(user) && !user.contains([':', '@', '/'])))
    .then_some(destination)
}

/// Shell activations accept exactly one argument and cannot select another CLI verb.
pub(crate) fn ssh_link_argument(
    mut args: impl Iterator<Item = String>,
) -> Result<Option<(String, Destination)>, &'static str> {
    if args.next().as_deref() != Some(ARGUMENT) {
        return Ok(None);
    }
    let url = args.next().ok_or("Missing SSH link")?;
    if args.next().is_some() {
        return Err("An SSH link must be the only launch argument");
    }
    let destination = destination(&url).ok_or("Invalid SSH link")?;
    Ok(Some((url, destination)))
}

fn register(root: &Key, executable: &Path) -> windows_registry::Result<()> {
    let class = root.create(format!(r"Software\Classes\{HANDLER}"))?;
    class.set_string("", "Cordis SSH link")?;
    class.set_string("URL Protocol", "")?;
    let mut command = OsString::from("\"");
    command.push(executable);
    command.push(format!("\" {ARGUMENT} \"%1\""));
    class.create(r"shell\open\command")?.set_hstring("", &HSTRING::from(command))?;

    let capabilities = root.create(CAPABILITIES)?;
    capabilities.set_string("ApplicationName", APP)?;
    capabilities.set_string("ApplicationDescription", "Open SSH links in Cordis.")?;
    capabilities.create("URLAssociations")?.set_string("ssh", HANDLER)?;
    // Publish the application once all of the handler's keys are in place.
    root.create(r"Software\RegisteredApplications")?.set_string(APP, CAPABILITIES)
}

pub(crate) fn open_ssh_link_settings() -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    register(CURRENT_USER, &executable).map_err(|error| error.to_string())?;
    // SAFETY: this broadcasts an association change without any item pointers.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
    if open_with_shell("ms-settings:defaultapps?registeredAppUser=Cordis")
        || open_with_shell("ms-settings:defaultapps")
    {
        Ok(())
    } else {
        Err("Windows could not open Default apps.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_links_keep_names_users_ports_and_ipv6_addresses() {
        let to = |host: &str, user: Option<&str>, port| {
            Some(Destination { host: host.into(), user: user.map(str::to_owned), port })
        };
        assert_eq!(destination("SSH://Build%20Lab"), to("Build Lab", None, None));
        assert_eq!(
            destination("ssh://roy@[2001:db8::1]:2222/"),
            to("2001:db8::1", Some("roy"), Some(2222))
        );
        for invalid in [
            "https://example.test",
            "cordis://run?host=lab",
            "ssh://example.test?command=ls",
            "ssh://example.test/path",
            "ssh://example.test:0",
            "ssh://user:password@example.test",
            "ssh://lab%00",
            "ssh://lab%0d",
            "ssh://-lab",
            "ssh://",
        ] {
            assert_eq!(destination(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn an_ssh_protocol_launch_has_exactly_one_valid_url() {
        let args = |items: &[&str]| {
            items.iter().map(|arg| arg.to_string()).collect::<Vec<_>>().into_iter()
        };
        assert_eq!(ssh_link_argument(args(&["--open", "lab"])), Ok(None));
        let url = "ssh://roy@lab.example:2222";
        assert_eq!(
            ssh_link_argument(args(&[ARGUMENT, url])).unwrap().unwrap().1.host,
            "lab.example"
        );
        assert!(ssh_link_argument(args(&[ARGUMENT])).is_err());
        assert!(ssh_link_argument(args(&[ARGUMENT, url, "--install-plugin", "plugin"])).is_err());
        assert!(ssh_link_argument(args(&[ARGUMENT, "cordis://run?host=lab"])).is_err());
    }

    #[test]
    fn registration_advertises_only_ssh_and_quotes_the_windows_executable() {
        struct TestRegistry(String);
        impl Drop for TestRegistry {
            fn drop(&mut self) {
                let _ = CURRENT_USER.remove_tree(&self.0);
            }
        }

        let fixture =
            TestRegistry(format!(r"Software\Cordis-SSHLinkTest-{}", uuid::Uuid::new_v4()));
        let root = CURRENT_USER.create(&fixture.0).unwrap();
        let executable = Path::new(r"C:\Test path\日本語\Cordis.exe");
        register(&root, executable).unwrap();
        assert_eq!(
            root.open(r"Software\RegisteredApplications").unwrap().get_string(APP).unwrap(),
            CAPABILITIES
        );
        let capabilities = root.open(CAPABILITIES).unwrap();
        let urls = capabilities.open("URLAssociations").unwrap();
        assert_eq!(urls.get_string("ssh").unwrap(), HANDLER);
        assert_eq!(urls.values().unwrap().count(), 1);
        assert!(root.open(r"Software\Classes\ssh").is_err());
        let command = root
            .open(format!(r"Software\Classes\{HANDLER}\shell\open\command"))
            .unwrap()
            .get_string("")
            .unwrap();
        assert_eq!(command, format!("\"{}\" {ARGUMENT} \"%1\"", executable.display()));
    }
}
