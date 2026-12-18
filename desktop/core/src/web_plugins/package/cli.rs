//! The `--install-plugin`, `--update-plugin` and `--uninstall-plugin` arguments.

use std::path::Path;

use super::{directory, install, uninstall, update};

/// Package management exits before opening any workspace window.
pub fn from_command_line() -> Result<bool, &'static str> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.iter().any(|arg| {
        matches!(arg.as_str(), "--install-plugin" | "--update-plugin" | "--uninstall-plugin")
    }) {
        return Ok(false);
    }
    let root = directory().ok_or("unreadable")?;
    std::fs::create_dir_all(&root).map_err(|_| "unreadable")?;
    from_args(&args, &root, crate::plugins::store_path().as_deref())
}

/// `store` is where the host keeps each plugin's switch, strings and grants.
pub fn from_args(
    args: &[String],
    plugins_root: &Path,
    store: Option<&Path>,
) -> Result<bool, &'static str> {
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--install-plugin" => {
                let source = args.get(index + 1).ok_or("missing")?;
                allow_declared(&*install(Path::new(source), plugins_root)?, store)?;
                return Ok(true);
            }
            "--uninstall-plugin" => {
                let id = args.get(index + 1).ok_or("missing")?;
                uninstall(id, plugins_root)?;
                // As Settings does: a later install of this id starts with nothing.
                if let Some(store) = store {
                    crate::plugins::Store::open(store).forget(id).map_err(|error| {
                        eprintln!("cordis-desktop: plugins: {error}");
                        "unwritable"
                    })?;
                }
                return Ok(true);
            }
            "--update-plugin" => {
                let id = args.get(index + 1).ok_or("missing")?;
                let source = args.get(index + 2).ok_or("missing")?;
                allow_declared(&*update(id, Path::new(source), plugins_root)?, store)?;
                return Ok(true);
            }
            _ => index += 1,
        }
    }
    Ok(false)
}

/// As Settings does: installing or updating allows the addresses the manifest
/// declares. A window already open keeps its own copy until Reload.
pub(super) fn allow_declared(
    package: &dyn crate::web_plugins::Package,
    store: Option<&Path>,
) -> Result<(), &'static str> {
    let Some(store) = store else { return Ok(()) };
    crate::plugins::Store::open(store)
        .grant_network(&package.metadata().id, &package.declared().addresses())
        .map_err(|error| {
            eprintln!("cordis-desktop: plugins: {error}");
            "unwritable"
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_plugins::fixtures::{sample_manifest, scratch, write_package};
    use crate::web_plugins::package::load;

    #[test]
    fn a_bad_neighbour_is_skipped_and_the_command_line_installs() {
        let root = scratch();
        let plugins = root.join("plugins");
        let good = root.join("good");
        write_package(&good, &sample_manifest(""), "<p></p>");
        install(&good, &plugins).unwrap();
        let bad = plugins.join("dev.example.bad");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join("manifest.json"), "{").unwrap();
        let loaded = load(&plugins);
        assert_eq!(loaded.len(), 1);

        let other = root.join("other");
        let fresh = root.join("fresh");
        write_package(&other, &sample_manifest(""), "<p></p>");
        let args = vec!["--install-plugin".into(), other.display().to_string()];
        assert!(from_args(&args, &fresh, None).unwrap());
        assert_eq!(from_args(&["--install-plugin".into()], &fresh, None).unwrap_err(), "missing");
        assert!(!from_args(&["--help".into()], &fresh, None).unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_update_command_requires_an_installed_id_and_complete_arguments() {
        let root = scratch();
        let plugins = root.join("plugins");
        let source = root.join("source");
        let id = "dev.example.jobs";
        write_package(&source, &sample_manifest(""), "old");
        let args = vec!["--update-plugin".into(), id.into(), source.display().to_string()];
        assert_eq!(from_args(&args, &plugins, None), Err("not installed"));
        install(&source, &plugins).unwrap();
        write_package(&source, &sample_manifest(""), "new");
        assert_eq!(from_args(&args, &plugins, None), Ok(true));
        assert_eq!(from_args(&args[..1], &plugins, None), Err("missing"));
        assert_eq!(from_args(&args[..2], &plugins, None), Err("missing"));
        assert_eq!(
            std::fs::read_to_string(plugins.join(id).join("web/index.html")).unwrap(),
            "new"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn installing_and_updating_allow_exactly_the_addresses_the_manifest_declares() {
        use crate::plugins::Store;
        let root = scratch();
        let plugins = root.join("Plugins");
        let source = root.join("source");
        let preferences = root.join("plugins.json");
        let id = "dev.example.jobs";
        let declaring = |urls: &[&str]| {
            let mut manifest: serde_json::Value =
                serde_json::from_str(&sample_manifest("")).unwrap();
            manifest["permissions"] = serde_json::json!(["network"]);
            manifest["networkURLs"] = serde_json::json!(urls);
            write_package(&source, &manifest.to_string(), "<p></p>");
        };
        let (old, new) = ("http://127.0.0.1:9/old", "http://127.0.0.1:9/new");
        declaring(&[old]);
        let install = vec!["--install-plugin".into(), source.display().to_string()];
        assert_eq!(from_args(&install, &plugins, Some(&preferences)), Ok(true));
        let mut store = Store::open(&preferences);
        store.set_enabled(id, true).unwrap();
        assert!(store.network_allowed(id, old));

        declaring(&[new]);
        let update = vec!["--update-plugin".into(), id.into(), source.display().to_string()];
        assert_eq!(from_args(&update, &plugins, Some(&preferences)), Ok(true));
        let store = Store::open(&preferences);
        assert!(store.network_allowed(id, new));
        assert!(!store.network_allowed(id, old), "an address no longer declared is not kept");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_uninstall_command_forgets_what_the_plugin_kept_and_was_granted() {
        use crate::plugins::Store;
        let root = scratch();
        let plugins = root.join("Plugins");
        let source = root.join("source");
        let id = "dev.example.jobs";
        write_package(&source, &sample_manifest(""), "<p></p>");
        install(&source, &plugins).unwrap();
        let preferences = root.join("plugins.json");
        let mut store = Store::open(&preferences);
        store.set(id, "token", "kept").unwrap();
        store.set("dev.example.other", "token", "stays").unwrap();
        store.grant_network(id, &["http://127.0.0.1:9/events".into()]).unwrap();
        let args = vec!["--uninstall-plugin".into(), id.into()];
        assert_eq!(from_args(&args, &plugins, Some(&preferences)), Ok(true));
        let store = Store::open(&preferences);
        assert_eq!(store.get(id, "token"), None);
        assert!(!store.network_allowed(id, "http://127.0.0.1:9/events"));
        assert_eq!(store.get("dev.example.other", "token").as_deref(), Some("stays"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
