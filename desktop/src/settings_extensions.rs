//! Settings ▸ Extensions (`ExtensionSettings`): every plugin's switch, and
//! under it, while it is on, the rows the plugin gives.
//!
//! A plugin's rows carry its own ids; here they are scoped by the plugin's
//! (`<plugin>/<row>`) so two plugins cannot answer for each other, and the
//! scope comes off before the plugin hears the change.

use gpui::Context;
use tether_desktop::settings::Section;
use tether_plugin::{Host, Metadata, Plugin, Row, SettingsEvent};
use tether_ui::{Group, Page, Tone};

use crate::workspace::Desktop;

/// A switch's id: which plugin it turns on or off.
const SWITCH: &str = "plugin:";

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
    let rows = if on {
        plugin.settings(host).into_iter().map(|row| scoped(row, &metadata.id)).collect()
    } else {
        Vec::new()
    };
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
            // An extension's own settings mean nothing while it is off.
            if extension.on {
                rows.extend(extension.rows.iter().cloned());
            }
            Group { header: None, rows }
        })
        .collect();
    if groups.is_empty() {
        groups.push(Group {
            header: Some("Extensions".into()),
            rows: vec![Row::Note { text: "No Extensions".into(), tone: Tone::Secondary }],
        });
    }
    Page {
        key: "extensions".into(),
        title: section.title().into(),
        subtitle: section.subtitle().into(),
        groups,
        ..Page::default()
    }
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
                extension(&**plugin, self.plugins.is_enabled(&id), &*self.plugins.host(&id))
            })
            .collect()
    }

    /// Whether `event` was a plugin's: a switch, or one of its rows.
    pub(crate) fn extension_event(
        &mut self,
        event: &SettingsEvent,
        cx: &mut Context<Self>,
    ) -> bool {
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
}
