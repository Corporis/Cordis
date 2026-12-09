//! Settings ▸ Files: what the copies of remote files take, where they are,
//! and clearing the cache (`crate::cache`).

use cordis_desktop_core::settings::Section;
use cordis_desktop_core::ssh_config::abbreviate;
use cordis_ui::{Group, Icon, Page, Row, RowAction, Tone};
use gpui::Context;

use crate::platform;
use crate::workspace::Desktop;

pub(super) const FILES_OPEN: &str = "files-open";
pub(super) const FILES_CLEAR: &str = "files-clear";
pub(super) const EDITS_OPEN: &str = "files-edits-open";
pub(super) const STRANDED_OPEN: &str = "files-stranded-open";
const OPEN_FAILED: &str = "Could Not Open Folder";

/// What the copies of remote files take on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Storage {
    /// The cache here: previews and pastes.
    cache: u64,
    /// Edit copies, where a file can be opened to be edited.
    editing: Option<u64>,
    /// Edit copies with an edit not written back, under roots a change of
    /// profile left where nothing looks: how many, and the first such root.
    stranded: Option<(usize, std::path::PathBuf)>,
}

impl Storage {
    /// Walks both directories, after letting go of the stranded edit copies
    /// with nothing unsent: not for the window's thread. `targets` are the
    /// hosts' profiles as they are now.
    fn measure(targets: &[cordis_desktop_core::history::Target]) -> Self {
        let stranded = stranded_edits(targets);
        Self { cache: crate::cache::bytes(), editing: editing_bytes(), stranded }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn editing_bytes() -> Option<u64> {
    Some(crate::file_edit::editing_bytes())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn editing_bytes() -> Option<u64> {
    None
}

#[cfg(any(target_os = "macos", windows))]
fn stranded_edits(
    targets: &[cordis_desktop_core::history::Target],
) -> Option<(usize, std::path::PathBuf)> {
    crate::file_edit::stranded_edits(targets)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn stranded_edits(
    _targets: &[cordis_desktop_core::history::Target],
) -> Option<(usize, std::path::PathBuf)> {
    None
}

#[cfg(any(target_os = "macos", windows))]
fn editing_location() -> Option<std::path::PathBuf> {
    crate::file_edit::editing_location()
}

#[cfg(not(any(target_os = "macos", windows)))]
fn editing_location() -> Option<std::path::PathBuf> {
    None
}

impl Desktop {
    /// Settings ▸ Files measures when it is come to, not while it is not shown.
    pub(super) fn measure_storage_if_shown(&mut self, cx: &mut Context<Self>) {
        if self.settings.as_ref().is_some_and(|s| s.route.section == Section::Files) {
            self.measure_storage(false, cx);
        }
    }

    /// What the copies take, after clearing the cache when `clear`; the
    /// page shows it when it arrives. A full directory is many small files,
    /// so neither is done on the window's thread.
    pub(super) fn measure_storage(&mut self, clear: bool, cx: &mut Context<Self>) {
        let library = self.library.as_ref();
        let targets: Vec<_> = self
            .hosts
            .iter()
            .filter_map(|host| cordis_desktop_core::history::Target::of(host, library))
            .collect();
        cx.spawn(async move |this, cx| {
            let storage = cx
                .background_executor()
                .spawn(async move {
                    if clear {
                        crate::cache::clear();
                    }
                    Storage::measure(&targets)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(settings) = &mut this.settings else { return };
                settings.storage = Some(storage);
                if settings.route.section == Section::Files {
                    this.show_settings(cx);
                }
            });
        })
        .detach();
    }

    /// The cache itself, made if nothing has been kept yet, so there is one to open.
    pub(super) fn open_cache(&self, cx: &mut Context<Self>) {
        match crate::cache::here(crate::cache::PREVIEWS).and_then(|_| crate::cache::location()) {
            Ok(directory) => self.open_folder(&directory, cx),
            Err(error) => self.settings_notice(OPEN_FAILED, &error.to_string(), cx),
        }
    }

    /// The edit copies' folder for `EDITS_OPEN`, or for `STRANDED_OPEN` the
    /// first root a change of profile left behind, in the Finder.
    pub(super) fn open_edit_copies(&self, id: &str, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else { return };
        let folder = if id == EDITS_OPEN {
            editing_location()
        } else {
            settings
                .storage
                .as_ref()
                .and_then(|storage| storage.stranded.clone())
                .map(|(_, root)| root)
        };
        match folder {
            Some(folder) => self.open_folder(&folder, cx),
            None => self.settings_notice(OPEN_FAILED, "The folder is not there.", cx),
        }
    }

    /// Shows `folder` in the file manager, or names it if it cannot be shown.
    /// `style.json`, made from the chosen theme when it is not there yet:
    /// opened in its editor, or shown in the Finder. A save repaints every
    /// window (`theme::reload_user_style`).
    pub(super) fn open_user_style(&self, reveal: bool, cx: &mut Context<Self>) {
        const STYLE_FAILED: &str = "Could Not Open style.json";
        let path = match crate::theme::user_style_file() {
            Ok(path) => path,
            Err(error) => return self.settings_notice(STYLE_FAILED, &error.to_string(), cx),
        };
        if !reveal {
            cx.open_with_system(&path);
        } else if !platform::reveal_file(&path.to_string_lossy()) {
            let reason = format!("{} could not be shown.", path.display());
            self.settings_notice(STYLE_FAILED, &reason, cx);
        }
    }

    fn open_folder(&self, folder: &std::path::Path, cx: &mut Context<Self>) {
        if !platform::open_folder(folder) {
            let reason = format!("{} could not be shown.", folder.display());
            self.settings_notice(OPEN_FAILED, &reason, cx);
        }
    }
}

/// `ByteCountFormatter`'s `.file` style: decimal units, as Finder counts.
fn size_label(bytes: u64) -> String {
    const UNITS: [(u64, &str, usize); 3] =
        [(1_000_000_000, "GB", 2), (1_000_000, "MB", 1), (1_000, "KB", 0)];
    match UNITS.into_iter().find(|(unit, _, _)| bytes >= *unit) {
        Some((unit, name, places)) => {
            format!("{:.places$} {name}", bytes as f64 / unit as f64)
        }
        None if bytes == 0 => "Zero KB".into(),
        None => format!("{bytes} bytes"),
    }
}

/// `FilesSettings`' cache: where it is, what it takes, and Clear.
/// Edit copies are shown and never cleared here: one may hold the only copy
/// of an edit, and goes by itself once written back and its editor has quit.
/// Those a change of profile left behind with an edit unsent are counted,
/// and opened in Finder: nothing here sends or removes them.
/// The longest a path is shown before its middle gives way: its start and
/// its last folders are what say where it is.
const PATH_SHOWN: usize = 44;

fn middle(path: &str) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= PATH_SHOWN {
        return path.to_owned();
    }
    let head = PATH_SHOWN / 3;
    let tail = PATH_SHOWN - head - 1;
    let start: String = chars[..head].iter().collect();
    let end: String = chars[chars.len() - tail..].iter().collect();
    format!("{start}…{end}")
}

pub(super) fn files_page(storage: Option<Storage>) -> Page {
    let section = Section::Files;
    let shown = |path: &std::path::Path| middle(&abbreviate(&path.to_string_lossy()));
    let open = |id: &str| -> Vec<RowAction> {
        if !platform::REVEALS_FILES {
            return Vec::new();
        }
        vec![RowAction {
            id: id.into(),
            icon: Icon::OpenOutside,
            help: if cfg!(windows) { "Show in File Explorer" } else { "Show in Finder" }.into(),
            enabled: true,
        }]
    };
    let size = |bytes: Option<u64>| bytes.map(size_label).unwrap_or_else(|| "Measuring…".into());
    let cache = storage.as_ref().map(|storage| storage.cache);
    let mut groups = vec![Group {
        header: Some("Cache".into()),
        rows: vec![
            Row::Actions {
                label: "Location".into(),
                value: crate::cache::location().ok().as_deref().map(shown).unwrap_or_default(),
                actions: open(FILES_OPEN),
            },
            Row::Actions {
                label: "Size".into(),
                value: size(cache),
                actions: vec![RowAction {
                    id: FILES_CLEAR.into(),
                    icon: Icon::Trash,
                    help: "Clear Cache".into(),
                    enabled: cache != Some(0),
                }],
            },
            Row::Note {
                text: "Previews and pasted files, kept a week. Clearing them is safe.".into(),
                tone: Tone::Secondary,
            },
        ],
    }];
    if let Some(editing) = editing_location() {
        let mut rows = vec![
            Row::Actions {
                label: "Location".into(),
                value: shown(&editing),
                actions: open(EDITS_OPEN),
            },
            Row::Value {
                label: "Size".into(),
                value: size(storage.as_ref().and_then(|storage| storage.editing)),
            },
        ];
        if let Some((count, _)) = storage.as_ref().and_then(|storage| storage.stranded.as_ref()) {
            rows.push(Row::Actions {
                label: "Edits Not Sent".into(),
                value: count.to_string(),
                actions: open(STRANDED_OPEN),
            });
        }
        rows.push(Row::Note {
            text: "A copy goes once its edit is saved back and its app quits.".into(),
            tone: Tone::Secondary,
        });
        groups.push(Group { header: Some("Edited Files".into()), rows });
    }
    Page {
        key: "files".into(),
        title: section.title().into(),
        subtitle: String::new(),
        groups,
        ..Page::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_finder_counts_them() {
        for (bytes, label) in [
            (0, "Zero KB"),
            (999, "999 bytes"),
            (1_000, "1 KB"),
            (52_400, "52 KB"),
            (12_340_000, "12.3 MB"),
            (1_500_000_000, "1.50 GB"),
        ] {
            assert_eq!(size_label(bytes), label);
        }
    }

    fn files_actions(page: &Page) -> Vec<(String, String, bool)> {
        page.groups
            .iter()
            .flat_map(|group| &group.rows)
            .flat_map(|row| match row {
                Row::Actions { actions, .. } => actions.clone(),
                _ => Vec::new(),
            })
            .map(|action| (action.id, action.help, action.enabled))
            .collect()
    }

    /// Clear is the page's one destructive thing, and it is the cache's.
    #[test]
    fn files_shows_both_stores_and_clears_only_the_cache() {
        let unmeasured = files_page(None);
        assert_eq!(unmeasured.key, "files");
        assert_eq!(unmeasured.title, "Files");
        assert_eq!(unmeasured.groups[0].header.as_deref(), Some("Cache"));
        let Row::Actions { value, .. } = &unmeasured.groups[0].rows[0] else { panic!("location") };
        assert!(std::path::Path::new(value).ends_with(".cache/cordis"), "{value}");
        assert!(value.chars().count() <= PATH_SHOWN, "{value}");
        let Row::Actions { value, .. } = &unmeasured.groups[0].rows[1] else { panic!("size") };
        assert_eq!(value, "Measuring…");
        let clear = |page: &Page| {
            files_actions(page).into_iter().find(|action| action.0 == FILES_CLEAR).unwrap()
        };
        assert_eq!(clear(&unmeasured), (FILES_CLEAR.into(), "Clear Cache".into(), true));

        let measured = |cache| Storage { cache, editing: Some(2_000_000), stranded: None };
        let empty = files_page(Some(measured(0)));
        assert!(!clear(&empty).2);
        let full = files_page(Some(measured(3_000)));
        assert!(clear(&full).2);
        let Row::Actions { value, .. } = &full.groups[0].rows[1] else { panic!("size") };
        assert_eq!(value, "3 KB");
        // Nothing on the page acts on an edit copy: it is only shown where it is.
        for page in [&unmeasured, &empty, &full] {
            for group in page.groups.iter().skip(1) {
                assert_eq!(group.header.as_deref(), Some("Edited Files"));
                assert_eq!(group.rows.len(), 3);
                for row in &group.rows {
                    if let Row::Actions { actions, .. } = row {
                        assert!(actions.iter().all(|action| action.icon == Icon::OpenOutside));
                    }
                }
            }
            assert!(files_actions(page).iter().all(|(id, ..)| id.starts_with("files-")));
        }
        assert_eq!(full.groups.len(), if cfg!(any(target_os = "macos", windows)) { 2 } else { 1 });
        assert_eq!(
            files_actions(&full).len(),
            1 + usize::from(platform::REVEALS_FILES)
                + usize::from(cfg!(any(target_os = "macos", windows)))
        );
        if let Some(Row::Value { value, .. }) = full.groups.get(1).map(|group| &group.rows[1]) {
            assert_eq!(value, "2.0 MB");
        }
    }

    /// Edit copies a profile change left where nothing looks for them: a
    /// count and a way to them, only while there are any.
    #[test]
    #[cfg(any(target_os = "macos", windows))]
    fn edit_copies_open_in_finder_and_say_how_many_were_left_behind() {
        let stranded = std::path::PathBuf::from("/tmp/stranded-root");
        let page =
            |stranded| files_page(Some(Storage { cache: 0, editing: Some(2_000_000), stranded }));
        let edits = |page: &Page| page.groups[1].rows.clone();
        let none = edits(&page(None));
        let Row::Actions { label, actions, .. } = &none[0] else { panic!("location") };
        assert_eq!(label, "Location");
        let open = &actions[..];
        assert_eq!(open.len(), 1);
        assert_eq!((open[0].id.as_str(), open[0].icon), (EDITS_OPEN, Icon::OpenOutside));
        assert_eq!(
            open[0].help,
            if cfg!(windows) { "Show in File Explorer" } else { "Show in Finder" }
        );
        assert_eq!(none.len(), 3);

        let left = edits(&page(Some((3, stranded))));
        assert_eq!(left.len(), 4);
        let Row::Actions { label, value, actions } = &left[2] else { panic!("stranded") };
        assert_eq!((label.as_str(), value.as_str()), ("Edits Not Sent", "3"));
        assert_eq!(actions.len(), 1);
        assert_eq!((actions[0].id.as_str(), actions[0].icon), (STRANDED_OPEN, Icon::OpenOutside));
        assert_eq!(
            actions[0].help,
            if cfg!(windows) { "Show in File Explorer" } else { "Show in Finder" }
        );
    }
}
