//! Settings ▸ Extensions (`ExtensionSettings`): every plugin's switch, and
//! under it, while it is on, the rows the plugin gives.
//!
//! A plugin's rows carry its own ids; here they are scoped by the plugin's
//! (`<plugin>/<row>`) so two plugins cannot answer for each other, and the
//! scope comes off before the plugin hears the change.

use gpui::Context;
use tether_desktop::dialog::{Dialog, Role};
use tether_desktop::settings::Section;
use tether_plugin::{Host, Metadata, Plugin, Row, SettingsEvent};
use tether_ui::{Group, Page, Tone};

use crate::platform;
use crate::workspace::Desktop;

fn install_picked(
    path: &std::path::Path,
) -> Result<std::sync::Arc<dyn tether_plugin::Plugin>, &'static str> {
    let root = tether_desktop::web_plugins::directory().ok_or("unreadable")?;
    std::fs::create_dir_all(&root).map_err(|_| "unreadable")?;
    tether_desktop::web_plugins::install(path, &root)
}

/// A switch's id: which plugin it turns on or off.
const SWITCH: &str = "plugin:";
/// The repository field and its button.
const REPOSITORY: &str = "github-repository";
const INSTALL_RELEASE: &str = "github-install";

/// Install Latest Release: what is typed, and whether it is underway.
#[derive(Default)]
pub(crate) struct ReleaseForm {
    pub address: String,
    pub installing: bool,
    /// Part of the page's key: bumped to empty the field once installed.
    pub serial: u64,
}

/// `InstalledPluginSettings`' GitHub row: a repository, and its newest release.
pub(crate) fn release_group(form: &ReleaseForm) -> Group {
    let mut rows = vec![Row::Field {
        id: REPOSITORY.into(),
        label: "GitHub".into(),
        value: form.address.clone(),
        placeholder: "github.com/owner/repo".into(),
        secure: false,
    }];
    rows.push(if form.installing {
        Row::Note { text: "Installing…".into(), tone: Tone::Secondary }
    } else {
        Row::Button {
            id: INSTALL_RELEASE.into(),
            title: "Install Latest Release".into(),
            destructive: false,
        }
    });
    Group { header: None, rows }
}

/// One plugin as the page shows it.
pub(crate) struct Extension {
    pub metadata: Metadata,
    pub on: bool,
    /// Its own rows, already scoped.
    pub rows: Vec<Row>,
}

/// `plugin` as the page shows it, its rows read through `host`.
pub(crate) fn extension(plugin: &dyn Plugin, on: bool, host: &dyn Host) -> Extension {
    let metadata = plugin.metadata();
    let mut rows: Vec<_> = if on {
        plugin.settings(host).into_iter().map(|row| scoped(row, &metadata.id)).collect()
    } else {
        Vec::new()
    };
    if cfg!(target_os = "macos") && on && !plugin.network_urls().is_empty() {
        let authorized = plugin.network_urls().iter().all(|url| host.network_allowed(url));
        rows.insert(
            0,
            Row::Button {
                id: format!("{}/network-access", metadata.id),
                title: if authorized { "Revoke Network Access" } else { "Allow Network Access…" }
                    .into(),
                destructive: false,
            },
        );
    }
    Extension { metadata, on, rows }
}

pub(crate) fn extensions_page(extensions: &[Extension]) -> Page {
    let section = Section::Extensions;
    let mut groups: Vec<Group> = extensions
        .iter()
        .map(|extension| {
            let metadata = &extension.metadata;
            let mut rows = vec![Row::Toggle {
                id: format!("{SWITCH}{}", metadata.id),
                label: metadata.name.clone(),
                symbol: Some(metadata.symbol.clone()),
                on: extension.on,
                help: Some(metadata.summary.clone()),
            }];
            let update = format!("{}/update", metadata.id);
            rows.extend(
                extension
                    .rows
                    .iter()
                    .filter(|row| {
                        extension.on || matches!(row, Row::Button { id, .. } if id == &update)
                    })
                    .cloned(),
            );
            Group { header: None, rows }
        })
        .collect();
    if groups.is_empty() {
        groups.push(Group {
            header: Some("Extensions".into()),
            rows: vec![Row::Note { text: "No Extensions".into(), tone: Tone::Secondary }],
        });
    }
    groups.push(Group {
        header: None,
        rows: vec![Row::Button {
            id: tether_desktop::web_plugins::INSTALL.into(),
            title: "Install".into(),
            destructive: false,
        }],
    });
    Page {
        key: "extensions".into(),
        title: section.title().into(),
        subtitle: section.subtitle().into(),
        groups,
        ..Page::default()
    }
}

/// An installed package can be replaced. The row sits above the plugin's
/// own, under Network Access when that is there.
fn updatable(mut extension: Extension) -> Extension {
    let id = &extension.metadata.id;
    let network = format!("{id}/network-access");
    let at = usize::from(
        matches!(extension.rows.first(), Some(Row::Button { id, .. }) if *id == network),
    );
    let update =
        Row::Button { id: format!("{id}/update"), title: "Update…".into(), destructive: false };
    extension.rows.insert(at, update);
    extension
}

/// `row` with its id under `plugin`'s.
fn scoped(row: Row, plugin: &str) -> Row {
    let scope = |id: String| format!("{plugin}/{id}");
    match row {
        Row::Link { id, title, icon, mark, help } => {
            Row::Link { id: scope(id), title, icon, mark, help }
        }
        Row::Press { id, label, value } => Row::Press { id: scope(id), label, value },
        Row::Button { id, title, destructive } => Row::Button { id: scope(id), title, destructive },
        Row::Field { id, label, value, placeholder, secure } => {
            Row::Field { id: scope(id), label, value, placeholder, secure }
        }
        Row::Choice { id, options, selected } => Row::Choice { id: scope(id), options, selected },
        Row::Picker { id, label, value } => Row::Picker { id: scope(id), label, value },
        Row::Toggle { id, label, symbol, on, help } => {
            Row::Toggle { id: scope(id), label, symbol, on, help }
        }
        Row::Actions { label, value, actions } => Row::Actions {
            label,
            value,
            actions: actions
                .into_iter()
                .map(|action| tether_ui::RowAction { id: scope(action.id), ..action })
                .collect(),
        },
        Row::Detail { title, detail, actions } => Row::Detail {
            title,
            detail,
            actions: actions
                .into_iter()
                .map(|action| tether_ui::RowAction { id: scope(action.id), ..action })
                .collect(),
        },
        row @ (Row::Value { .. } | Row::Note { .. }) => row,
    }
}

/// The plugin a scoped id belongs to, and the id it gave.
fn unscoped(id: &str) -> Option<(&str, &str)> {
    id.split_once('/')
}

impl Desktop {
    pub(crate) fn extensions(&self) -> Vec<Extension> {
        self.plugins
            .registry
            .plugins()
            .iter()
            .map(|plugin| {
                let id = plugin.metadata().id;
                let extension =
                    extension(&**plugin, self.plugins.is_enabled(&id), &*self.plugins.host(&id));
                // The registry knows a package from a built-in; the disk is not asked.
                if self.plugins.registry.is_package(&id) { updatable(extension) } else { extension }
            })
            .collect()
    }

    /// Whether `event` was a plugin's: a switch, or one of its rows.
    pub(crate) fn extension_event(
        &mut self,
        event: &SettingsEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.release_event(event, cx) {
            return true;
        }
        if let SettingsEvent::Button(id) = event {
            if id == tether_desktop::web_plugins::INSTALL {
                self.pick_installed_plugin(cx);
                return true;
            }
            if let Some((plugin, "uninstall")) = id.split_once('/')
                && self.plugins.registry.is_package(plugin)
            {
                self.uninstall_plugin(plugin, cx);
                return true;
            }
            if let Some((plugin, "update")) = id.split_once('/')
                && self.plugins.registry.is_package(plugin)
            {
                self.pick_plugin_update(plugin, cx);
                return true;
            }
            if let Some((plugin, "network-access")) = id.split_once('/') {
                self.plugin_network_access(plugin, cx);
                return true;
            }
        }
        let (id, plugin_event) = match event {
            SettingsEvent::Toggled(id, on) => {
                if let Some(plugin) = id.strip_prefix(SWITCH) {
                    self.set_plugin_enabled(plugin, *on, cx);
                    return true;
                }
                let Some((plugin, row)) = unscoped(id) else { return false };
                (plugin, SettingsEvent::Toggled(row.into(), *on))
            }
            SettingsEvent::Changed(id, text) => {
                let Some((plugin, row)) = unscoped(id) else { return false };
                (plugin, SettingsEvent::Changed(row.into(), text.clone()))
            }
            SettingsEvent::Button(id) | SettingsEvent::Link(id) | SettingsEvent::Picker(id) => {
                let Some((plugin, row)) = unscoped(id) else { return false };
                let unscoped = match event {
                    SettingsEvent::Button(_) => SettingsEvent::Button(row.into()),
                    SettingsEvent::Link(_) => SettingsEvent::Link(row.into()),
                    _ => SettingsEvent::Picker(row.into()),
                };
                (plugin, unscoped)
            }
            _ => return false,
        };
        let Some(plugin) = self.plugins.registry.find(id).cloned() else { return false };
        if !self.plugins.is_enabled(id) {
            return true;
        }
        plugin.setting(&*self.plugins.host(id), &plugin_event);
        // What it changed may be on a panel.
        self.sync_plugins(cx);
        true
    }

    pub(crate) fn plugin_network_access(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(plugin) = self.plugins.registry.find(id) else { return };
        let urls = plugin.network_urls().to_vec();
        if urls.is_empty() || !self.plugins.is_enabled(id) {
            return;
        }
        let host = self.plugins.host(id);
        let revoke = urls.iter().all(|url| host.network_allowed(url));
        let id = id.to_owned();
        let name = plugin.metadata().name;
        let dialog = Dialog::confirm(
            if revoke {
                format!("Revoke network access for {name}?")
            } else {
                format!("Allow {name} to use these endpoints?")
            },
            None,
            if revoke { "Revoke" } else { "Allow" },
            Role::Confirm,
            Vec::new(),
        )
        .with_detail(urls.join("\n"));
        let Some(reply) = self.ask_settings(&dialog, cx) else { return };
        cx.spawn(async move |this, cx| {
            let Ok(Some(reply)) = reply.await else { return };
            if !dialog.affirms(&reply) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if !this.plugins.is_enabled(&id)
                    || !this
                        .plugins
                        .registry
                        .find(&id)
                        .is_some_and(|plugin| plugin.network_urls() == urls)
                {
                    return;
                }
                match this.plugins.grant_network(&id, if revoke { &[] } else { &urls }) {
                    Ok(()) => this.reload_plugin_page(&id, cx),
                    Err(error) => this.settings_notice(
                        "Could Not Save Network Access",
                        &error.to_string(),
                        cx,
                    ),
                }
                this.show_settings(cx);
            });
        })
        .detach();
    }

    /// Settings ▸ Extensions ▸ Install: a package directory, copied in and registered.
    pub(crate) fn pick_installed_plugin(&mut self, cx: &mut Context<Self>) {
        let start = dirs::home_dir().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let Some(path) = platform::choose_directory(&start) else { return };
            // A package is up to 32 MiB to check and copy: not on the window's thread.
            let installed =
                cx.background_executor().spawn(async move { install_picked(&path) }).await;
            let _ = this.update(cx, |this, cx| this.adopt_installed(installed, cx));
        })
        .detach();
    }

    /// The repository typed, and Install Latest Release. `true` when it was one.
    fn release_event(&mut self, event: &SettingsEvent, cx: &mut Context<Self>) -> bool {
        match event {
            SettingsEvent::Changed(id, text) if id == REPOSITORY => {
                if let Some(settings) = self.settings.as_mut() {
                    settings.release.address = text.clone();
                }
            }
            SettingsEvent::Button(id) if id == INSTALL_RELEASE => self.install_latest_release(cx),
            _ => return false,
        }
        true
    }

    /// Install Latest Release, off the window's thread; registered as a
    /// folder install is, and refused for the same reasons.
    fn install_latest_release(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.settings.as_mut().map(|settings| &mut settings.release) else {
            return;
        };
        let address = form.address.trim().to_owned();
        if address.is_empty() || form.installing {
            return;
        }
        form.installing = true;
        cx.spawn(async move |this, cx| {
            let installed = cx
                .background_executor()
                .spawn(async move {
                    let root = tether_desktop::web_plugins::directory().ok_or("unreadable")?;
                    std::fs::create_dir_all(&root).map_err(|_| "unreadable")?;
                    tether_desktop::web_plugins::install_latest_release(&address, &root)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = this.settings.as_mut().map(|settings| &mut settings.release) {
                    form.installing = false;
                    if installed.is_ok() {
                        form.address.clear();
                        form.serial += 1;
                    }
                }
                this.adopt_installed(installed, cx);
            });
        })
        .detach();
    }

    /// A package installed: registered and attached, or said why not.
    fn adopt_installed(
        &mut self,
        installed: Result<std::sync::Arc<dyn tether_plugin::Plugin>, &'static str>,
        cx: &mut Context<Self>,
    ) {
        match installed {
            Ok(plugin) => {
                let id = plugin.metadata().id;
                if self.plugins.registry.register(plugin).is_ok() {
                    self.attach_plugins_everywhere();
                } else {
                    let reason = match tether_desktop::web_plugins::remove_installed(&id) {
                        Ok(()) => "already installed".to_owned(),
                        Err(error) => {
                            format!("already installed; the copy was not removed: {error}")
                        }
                    };
                    self.report_package_error("Could Not Install", &reason, cx);
                }
            }
            Err(error) => self.report_package_error("Could Not Install", error, cx),
        }
        self.sync_plugins(cx);
        self.show_settings(cx);
    }

    /// Picks a replacement for this installation; choosing another id changes nothing.
    pub(crate) fn pick_plugin_update(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        let start = dirs::home_dir().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let Some(path) = platform::choose_directory(&start) else { return };
            let updated = match tether_desktop::web_plugins::directory() {
                Some(root) => {
                    cx.background_executor()
                        .spawn(
                            async move { tether_desktop::web_plugins::update(&id, &path, &root) },
                        )
                        .await
                }
                None => Err("unreadable"),
            };
            let _ = this.update(cx, |this, cx| {
                match updated {
                    Ok(plugin) => {
                        if let Err(error) = this.replace_plugin(plugin, cx) {
                            this.report_package_error("Could Not Update", &error, cx);
                        }
                    }
                    Err(error) => this.report_package_error("Could Not Update", error, cx),
                }
                this.show_settings(cx);
            });
        })
        .detach();
    }

    pub(crate) fn report_package_error(
        &mut self,
        title: &str,
        error: &str,
        cx: &mut Context<Self>,
    ) {
        eprintln!("tether-desktop: plugins: {error}");
        self.settings_notice(title, error, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugins_row_ids_are_scoped_by_its_own() {
        let row = Row::Toggle {
            id: "automatic".into(),
            label: "Automatic".into(),
            symbol: None,
            on: true,
            help: None,
        };
        let Row::Toggle { id, .. } = scoped(row, "dev.example") else { panic!() };
        assert_eq!(id, "dev.example/automatic");
        assert_eq!(unscoped(&id), Some(("dev.example", "automatic")));
    }

    #[test]
    fn a_plugin_that_is_off_shows_its_switch_alone() {
        let extension = |on| Extension {
            metadata: Metadata {
                id: "p".into(),
                name: "P".into(),
                symbol: "network".into(),
                summary: "s".into(),
            },
            on,
            rows: vec![Row::Value { label: "a".into(), value: "b".into() }],
        };
        assert_eq!(extensions_page(&[extension(true)]).groups[0].rows.len(), 2);
        assert_eq!(extensions_page(&[extension(false)]).groups[0].rows.len(), 1);
        assert!(matches!(
            &extensions_page(&[]).groups[0].rows[0],
            Row::Note { text, .. } if text == "No Extensions"
        ));
    }

    #[test]
    fn a_package_gets_update_above_its_rows_and_under_network_access() {
        let extension = |rows| Extension {
            metadata: Metadata {
                id: "dev.example".into(),
                name: "Example".into(),
                symbol: "".into(),
                summary: "".into(),
            },
            on: true,
            rows,
        };
        let button = |id: &str| Row::Button {
            id: format!("dev.example/{id}"),
            title: id.into(),
            destructive: false,
        };
        let ids = |extension: Extension| -> Vec<String> {
            extension
                .rows
                .into_iter()
                .filter_map(|row| match row {
                    Row::Button { id, .. } => Some(id),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            ids(updatable(extension(vec![button("network-access"), button("uninstall")]))),
            ["dev.example/network-access", "dev.example/update", "dev.example/uninstall"]
        );
        assert_eq!(
            ids(updatable(extension(vec![button("uninstall")]))),
            ["dev.example/update", "dev.example/uninstall"]
        );
        assert_eq!(ids(updatable(extension(Vec::new()))), ["dev.example/update"]);
    }

    #[test]
    fn a_disabled_plugin_can_be_updated_without_showing_its_runtime_settings() {
        let page = extensions_page(&[Extension {
            metadata: Metadata {
                id: "dev.example".into(),
                name: "Example".into(),
                symbol: "".into(),
                summary: "".into(),
            },
            on: false,
            rows: vec![
                Row::Button {
                    id: "dev.example/update".into(),
                    title: "Update…".into(),
                    destructive: false,
                },
                Row::Value { label: "Runtime".into(), value: "Hidden".into() },
            ],
        }]);
        assert_eq!(page.groups[0].rows.len(), 2);
        assert!(
            matches!(&page.groups[0].rows[1], Row::Button { id, .. } if id == "dev.example/update")
        );
    }
}
