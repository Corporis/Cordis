//! Settings ▸ Extensions (`ExtensionSettings`): every plugin's switch, and
//! under it, while it is on, the rows the plugin gives.
//!
//! A plugin's rows carry its own ids; here they are scoped by the plugin's
//! (`<plugin>/<row>`) so two plugins cannot answer for each other, and the
//! scope comes off before the plugin hears the change.

use std::sync::Arc;

use cordis_desktop_core::dialog::{Dialog, Role};
use cordis_desktop_core::settings::Section;
use cordis_desktop_core::web_plugins::{Declared, Package};
use cordis_plugin::{Host, Metadata, Plugin, Row, SettingsEvent};
use cordis_ui::{Group, Page, Tone};
use gpui::Context;

use crate::platform;
use crate::workspace::Desktop;

/// A package folder just chosen, kept so the command line can update from
/// it later (`--update-plugin`): a sandboxed app reaches it only by a grant.
/// Not kept is said in the log: what was chosen still installs.
fn keep_package_folder(path: &std::path::Path) {
    if let Err(error) = platform::keep_folder(path) {
        eprintln!("cordis-desktop: plugins: {}: {error}", path.display());
    }
}

fn install_picked(path: &std::path::Path) -> Result<Arc<dyn Package>, &'static str> {
    let root = cordis_desktop_core::web_plugins::directory().ok_or("unreadable")?;
    std::fs::create_dir_all(&root).map_err(|_| "unreadable")?;
    cordis_desktop_core::web_plugins::install(path, &root)
}

/// A switch's id: which plugin it turns on or off.
const SWITCH: &str = "plugin:";
/// A status bar button's moves: `<move><plugin id>`.
const MOVE_EARLIER: &str = "status-bar:earlier:";
const MOVE_LATER: &str = "status-bar:later:";
const MOVE_ACROSS: &str = "status-bar:across:";

/// Where the plugins' buttons sit on the status bar: one group for each
/// side, each button with its moves. `leading` and `trailing` are
/// `(id, name)`, as the bar shows them. Nothing when no plugin has one.
pub(crate) fn status_bar_groups(
    leading: &[(String, String)],
    trailing: &[(String, String)],
) -> Vec<Group> {
    if leading.is_empty() && trailing.is_empty() {
        return Vec::new();
    }
    let group = |header: &str, buttons: &[(String, String)], across: &str, note: &str| {
        let mut rows: Vec<Row> = buttons
            .iter()
            .enumerate()
            .map(|(at, (id, name))| Row::Actions {
                label: name.clone(),
                value: String::new(),
                actions: vec![
                    cordis_ui::RowAction {
                        id: format!("{MOVE_EARLIER}{id}"),
                        icon: cordis_ui::Icon::ChevronUp,
                        help: "Move Up".into(),
                        enabled: at > 0,
                    },
                    cordis_ui::RowAction {
                        id: format!("{MOVE_LATER}{id}"),
                        icon: cordis_ui::Icon::ChevronDown,
                        help: "Move Down".into(),
                        enabled: at + 1 < buttons.len(),
                    },
                    cordis_ui::RowAction {
                        id: format!("{MOVE_ACROSS}{id}"),
                        icon: cordis_ui::Icon::ArrowLeftRight,
                        help: across.into(),
                        enabled: true,
                    },
                ],
            })
            .collect();
        if rows.is_empty() {
            rows.push(Row::Note { text: "None".into(), tone: Tone::Secondary });
        }
        rows.push(Row::Note { text: note.into(), tone: Tone::Secondary });
        Group { header: Some(header.into()), rows }
    };
    vec![
        group(
            "Status Bar Left",
            leading,
            "Move to the Right",
            "After the host. Top to bottom is left to right.",
        ),
        group(
            "Status Bar Right",
            trailing,
            "Move to the Left",
            "Before Settings. Top to bottom is left to right.",
        ),
    ]
}

/// The status bar move an action id asks for.
fn status_move(id: &str) -> Option<(&str, cordis_desktop_core::status_bar::Move)> {
    use cordis_desktop_core::status_bar::Move;
    [(MOVE_EARLIER, Move::Earlier), (MOVE_LATER, Move::Later), (MOVE_ACROSS, Move::Across)]
        .into_iter()
        .find_map(|(prefix, step)| id.strip_prefix(prefix).map(|plugin| (plugin, step)))
}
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

/// `InstalledPluginSettings`' ways in: a GitHub repository's newest
/// release, or a folder on this device.
pub(crate) fn release_group(form: &ReleaseForm) -> Group {
    let mut rows = vec![Row::Field {
        id: REPOSITORY.into(),
        label: "GitHub Repository".into(),
        value: form.address.clone(),
        placeholder: "owner/repo".into(),
        secure: false,
    }];
    rows.push(Row::Button {
        id: cordis_desktop_core::web_plugins::INSTALL.into(),
        title: "Install from Folder…".into(),
        destructive: false,
    });
    if form.installing {
        rows.push(Row::Note { text: "Installing…".into(), tone: Tone::Secondary });
    } else {
        rows.push(Row::Button {
            id: INSTALL_RELEASE.into(),
            title: "Install Latest Release".into(),
            destructive: false,
        });
    }
    Group { header: Some("Add an Extension".into()), rows }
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
    let rows: Vec<_> = if on {
        plugin.settings(host).into_iter().map(|row| scoped(row, &metadata.id)).collect()
    } else {
        Vec::new()
    };
    Extension { metadata, on, rows }
}

/// A package's access row, first under its switch while it is on: whether
/// the person allows what its manifest declared (Decisions/0030).
fn with_access(mut extension: Extension, declared: &Declared, host: &dyn Host) -> Extension {
    let addresses = declared.addresses();
    if !extension.on || addresses.is_empty() {
        return extension;
    }
    let authorized = addresses.iter().all(|url| host.network_allowed(url));
    let row = Row::Command {
        label: "Network Access".into(),
        value: if authorized { "Allowed" } else { "Not Allowed" }.into(),
        id: format!("{}/network-access", extension.metadata.id),
        title: if authorized { "Revoke…" } else { "Allow…" }.into(),
        destructive: false,
    };
    extension.rows.insert(0, row);
    extension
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
                help: None,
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
            if !metadata.summary.is_empty() {
                rows.push(Row::Note { text: metadata.summary.clone(), tone: Tone::Secondary });
            }
            Group { header: None, rows }
        })
        .collect();
    if groups.is_empty() {
        groups.push(Group {
            header: None,
            rows: vec![Row::Note {
                text: "No extensions installed.".into(),
                tone: Tone::Secondary,
            }],
        });
    }
    Page {
        key: "extensions".into(),
        title: section.title().into(),
        subtitle: String::new(),
        groups,
        ..Page::default()
    }
}

/// An installed package can be reloaded from its files on disk, or replaced:
/// Reload and Update… stand with the package's other buttons, under its card.
fn updatable(mut extension: Extension) -> Extension {
    let id = &extension.metadata.id;
    let reload =
        Row::Button { id: format!("{id}/reload"), title: "Reload".into(), destructive: false };
    let update =
        Row::Button { id: format!("{id}/update"), title: "Update…".into(), destructive: false };
    extension.rows.extend([reload, update]);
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
        Row::Choice { id, label, options, selected } => {
            Row::Choice { id: scope(id), label, options, selected }
        }
        Row::Command { label, value, id, title, destructive } => {
            Row::Command { label, value, id: scope(id), title, destructive }
        }
        Row::Search { id, value, placeholder } => Row::Search { id: scope(id), value, placeholder },
        Row::Shortcut { title, slots, reset } => Row::Shortcut {
            title,
            slots: slots.map(|slot| cordis_ui::Slot { id: scope(slot.id), ..slot }),
            reset: reset.map(scope),
        },
        Row::Picker { id, label, value } => Row::Picker { id: scope(id), label, value },
        Row::Stepper { id, label, value } => Row::Stepper { id: scope(id), label, value },
        Row::Percentage { id, label, value, min, max } => {
            Row::Percentage { id: scope(id), label, value, min, max }
        }
        Row::Toggle { id, label, symbol, on, help } => {
            Row::Toggle { id: scope(id), label, symbol, on, help }
        }
        Row::Actions { label, value, actions } => Row::Actions {
            label,
            value,
            actions: actions
                .into_iter()
                .map(|action| cordis_ui::RowAction { id: scope(action.id), ..action })
                .collect(),
        },
        Row::Detail { title, detail, actions } => Row::Detail {
            title,
            detail,
            actions: actions
                .into_iter()
                .map(|action| cordis_ui::RowAction { id: scope(action.id), ..action })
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
                let host = self.plugins.host(&id);
                let extension = extension(&**plugin, self.plugins.is_enabled(&id), &*host);
                // The registry knows a package from a built-in; the disk is not asked.
                match self.plugins.registry.package(&id) {
                    Some(package) if cfg!(any(target_os = "macos", windows)) => {
                        updatable(with_access(extension, &package.declared(), &*host))
                    }
                    Some(_) => updatable(extension),
                    None => extension,
                }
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
        if let SettingsEvent::Action(id) = event
            && let Some((plugin, step)) = status_move(id)
        {
            if let Err(error) = self.plugins.move_status_button(plugin, step) {
                eprintln!("cordis-desktop: status bar: {error}");
            }
            self.sync_plugins(cx);
            return true;
        }
        if let SettingsEvent::Button(id) = event {
            if id == cordis_desktop_core::web_plugins::INSTALL {
                self.pick_installed_plugin(cx);
                return true;
            }
            if let Some((plugin, "uninstall")) = id.split_once('/')
                && self.plugins.registry.is_package(plugin)
                && !cordis_desktop_core::web_plugins::is_bundled(plugin)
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
            if let Some((plugin, "reload")) = id.split_once('/')
                && self.plugins.registry.is_package(plugin)
            {
                self.reload_installed_plugin(plugin, cx);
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
            SettingsEvent::Step(id, up) => {
                let Some((plugin, row)) = unscoped(id) else { return false };
                (plugin, SettingsEvent::Step(row.into(), *up))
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
        let Some(package) = self.plugins.registry.package(id) else { return };
        let declared = package.declared();
        let urls = declared.addresses();
        if urls.is_empty() || !self.plugins.is_enabled(id) {
            return;
        }
        let host = self.plugins.host(id);
        let revoke = urls.iter().all(|url| host.network_allowed(url));
        let id = id.to_owned();
        let name = package.metadata().name;
        let dialog = Dialog::confirm(
            if revoke {
                format!("Revoke Network Access for {name}?")
            } else {
                format!("Allow {name} to Reach These Addresses?")
            },
            None,
            if revoke { "Revoke" } else { "Allow" },
            Role::Confirm,
            Vec::new(),
        )
        .with_detail(declared.consent_lines().join("\n"));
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
                        .package(&id)
                        .is_some_and(|package| package.declared().addresses() == urls)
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
        let start = cordis_desktop_core::home::folder().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let Some(path) = platform::choose_directory(&start) else { return };
            keep_package_folder(&path);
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
                    let root = cordis_desktop_core::web_plugins::directory().ok_or("unreadable")?;
                    std::fs::create_dir_all(&root).map_err(|_| "unreadable")?;
                    cordis_desktop_core::web_plugins::install_latest_release(&address, &root)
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
        installed: Result<Arc<dyn Package>, &'static str>,
        cx: &mut Context<Self>,
    ) {
        match installed {
            Ok(package) => {
                let id = package.metadata().id;
                // Registered first: a refused one must not change the grants of
                // the plugin already registered under its id.
                if self.plugins.registry.register_package(package.clone()).is_ok() {
                    let allowed = self.plugins.allow_declared(&*package);
                    self.attach_plugins_everywhere();
                    if let Err(error) = allowed {
                        let reason = format!("its network access was not saved: {error}");
                        self.report_package_error("Installed Without Network Access", &reason, cx);
                    }
                } else {
                    let reason = match cordis_desktop_core::web_plugins::remove_installed(&id) {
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
        let start = cordis_desktop_core::home::folder().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let Some(path) = platform::choose_directory(&start) else { return };
            keep_package_folder(&path);
            let updated = match cordis_desktop_core::web_plugins::directory() {
                Some(root) => {
                    cx.background_executor()
                        .spawn(async move {
                            cordis_desktop_core::web_plugins::update(&id, &path, &root)
                        })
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

    /// Reload: read the installed package again and rebind it, as Update…
    /// does, so files replaced outside the app (`--update-plugin`) take effect
    /// without a restart. Its switch, strings and grants stay.
    pub(crate) fn reload_installed_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let reopened = match cordis_desktop_core::web_plugins::directory() {
                Some(root) => {
                    cx.background_executor()
                        .spawn(async move { cordis_desktop_core::web_plugins::reopen(&root, &id) })
                        .await
                }
                None => Err("unreadable"),
            };
            let _ = this.update(cx, |this, cx| {
                match reopened {
                    Ok(plugin) => {
                        if let Err(error) = this.replace_plugin(plugin, cx) {
                            this.report_package_error("Could Not Reload", &error, cx);
                        }
                    }
                    Err(error) => this.report_package_error("Could Not Reload", error, cx),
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
        eprintln!("cordis-desktop: plugins: {error}");
        self.settings_notice(title, error, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(list: &[&str]) -> Vec<(String, String)> {
        list.iter().map(|id| ((*id).to_owned(), id.to_uppercase())).collect()
    }

    fn actions(group: &Group, row: usize) -> Vec<(String, bool)> {
        match &group.rows[row] {
            Row::Actions { actions, .. } => {
                actions.iter().map(|action| (action.id.clone(), action.enabled)).collect()
            }
            other => panic!("not a button row: {other:?}"),
        }
    }

    #[test]
    fn each_side_lists_its_buttons_with_the_moves_they_can_make() {
        let groups = status_bar_groups(&named(&["meter"]), &named(&["tmux", "files"]));
        assert_eq!(groups.len(), 2);
        assert_eq!(
            actions(&groups[1], 0),
            [
                ("status-bar:earlier:tmux".to_owned(), false),
                ("status-bar:later:tmux".to_owned(), true),
                ("status-bar:across:tmux".to_owned(), true),
            ]
        );
        assert!(!actions(&groups[1], 1)[1].1, "the last cannot move down");
        assert!(status_bar_groups(&[], &[]).is_empty());
        assert_eq!(
            status_move("status-bar:across:dev.example.b"),
            Some(("dev.example.b", cordis_desktop_core::status_bar::Move::Across))
        );
        assert_eq!(status_move("status-bar:sideways:x"), None);
    }

    #[test]
    fn a_package_that_declares_access_shows_whether_it_is_allowed() {
        use cordis_desktop_core::web_plugins::Declared;
        let host = cordis_plugin::testing::FakeHost::default();
        let bare = || Extension {
            metadata: Metadata {
                id: "dev.example".into(),
                name: "Example".into(),
                symbol: "".into(),
                summary: "".into(),
            },
            on: true,
            rows: Vec::new(),
        };
        assert!(with_access(bare(), &Declared::default(), &host).rows.is_empty());
        let companion =
            Declared { companion: Some("example://settings".into()), ..Declared::default() };
        let row = |extension: Extension| match &extension.rows[..] {
            [Row::Command { id, value, title, .. }] => (id.clone(), value.clone(), title.clone()),
            other => panic!("one access row: {other:?}"),
        };
        let (id, value, title) = row(with_access(bare(), &companion, &host));
        assert_eq!(id, "dev.example/network-access");
        assert_eq!((value.as_str(), title.as_str()), ("Not Allowed", "Allow…"));
        host.granted.lock().unwrap().push("example://settings".into());
        let (_, value, title) = row(with_access(bare(), &companion, &host));
        assert_eq!((value.as_str(), title.as_str()), ("Allowed", "Revoke…"));
        let off = Extension { on: false, ..bare() };
        assert!(with_access(off, &companion, &host).rows.is_empty());
    }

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
        // The switch, its rows while on, and what it does under them.
        assert_eq!(extensions_page(&[extension(true)]).groups[0].rows.len(), 3);
        assert_eq!(extensions_page(&[extension(false)]).groups[0].rows.len(), 2);
        assert!(matches!(
            &extensions_page(&[]).groups[0].rows[0],
            Row::Note { text, .. } if text == "No extensions installed."
        ));
    }

    #[test]
    fn a_package_gets_update_with_its_other_buttons() {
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
            [
                "dev.example/network-access",
                "dev.example/uninstall",
                "dev.example/reload",
                "dev.example/update"
            ]
        );
        assert_eq!(
            ids(updatable(extension(vec![button("uninstall")]))),
            ["dev.example/uninstall", "dev.example/reload", "dev.example/update"]
        );
        assert_eq!(
            ids(updatable(extension(Vec::new()))),
            ["dev.example/reload", "dev.example/update"]
        );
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
