//! File ▸ Open Path…: a path typed or pasted, opened with whatever this
//! machine opens it with (`OpenPath`). A relative path is the terminal's
//! working directory's; `~` is this account's home.

use std::path::{Path, PathBuf};

use cordis_desktop_core::dialog::{Action, Dialog, Field, FieldKind};
use gpui::{ClipboardItem, Context, Window};

use crate::platform;
use crate::workspace::Desktop;

/// `raw` as a file on this machine, or `None` when it is not a path. A
/// relative path joins `directory` only when that is absolute.
pub(crate) fn file_path(
    raw: &str,
    directory: Option<&str>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let text = raw.trim();
    #[cfg(windows)]
    let text = {
        // Explorer's Copy as path puts quotes around a single path.
        let path = text.strip_prefix('"').and_then(|path| path.strip_suffix('"')).unwrap_or(text);
        if path.contains('"') {
            return None;
        }
        path
    };
    if text.is_empty() || text.contains(['\0', '\n', '\r']) {
        return None;
    }
    if text.starts_with("file:") {
        let url = url::Url::parse(text).ok()?;
        return url.to_file_path().ok().filter(|path| path.is_absolute());
    }
    if text == "~" {
        return home.map(Path::to_owned);
    }
    let tail = text.strip_prefix("~/");
    #[cfg(windows)]
    let tail = tail.or_else(|| text.strip_prefix("~\\"));
    let path = if let Some(tail) = tail {
        let relative = Path::new(tail.trim_start_matches(std::path::is_separator));
        if relative.has_root()
            || matches!(relative.components().next(), Some(std::path::Component::Prefix(_)))
        {
            return None;
        }
        home?.join(relative)
    } else {
        let path = Path::new(text);
        if path.is_absolute() {
            path.to_owned()
        } else {
            if path.has_root()
                || matches!(path.components().next(), Some(std::path::Component::Prefix(_)))
            {
                return None;
            }
            let directory = directory.map(Path::new).filter(|directory| directory.is_absolute())?;
            directory.join(path)
        }
    };
    Some(standardized(&path))
}

/// `.` and `..` resolved by name, as `standardizedFileURL` does.
fn standardized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The clipboard's text when it reads as a path, to offer in the field.
pub(crate) fn suggestion(
    pasted: Option<&str>,
    directory: Option<&str>,
    home: Option<&Path>,
) -> String {
    let Some(text) = pasted.map(str::trim) else { return String::new() };
    let looks = text.starts_with('~')
        || text.starts_with("file:")
        || text.contains(std::path::is_separator)
        || Path::new(text).is_absolute();
    if looks && file_path(text, directory, home).is_some() {
        text.to_owned()
    } else {
        String::new()
    }
}

fn clipboard_suggestion(
    clipboard: Option<ClipboardItem>,
    directory: Option<&str>,
    home: Option<&Path>,
) -> String {
    let Some(clipboard) = clipboard else { return String::new() };
    #[cfg(windows)]
    {
        let mut files = clipboard
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                gpui::ClipboardEntry::ExternalPaths(paths) => Some(paths.paths()),
                _ => None,
            })
            .flatten();
        match (files.next(), files.next()) {
            (Some(path), None) => {
                return path.to_str().filter(|_| path.is_absolute()).unwrap_or_default().to_owned();
            }
            (_, Some(_)) => return String::new(),
            _ => {}
        }
    }
    suggestion(clipboard.text().as_deref(), directory, home)
}

impl Desktop {
    /// Asks for a path and opens it. A missing one is said here.
    pub(crate) fn ask_open_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.shown();
        // A Windows path reported by an SSH shell belongs to the remote host.
        #[cfg(windows)]
        let pane = pane
            .filter(|&id| self.terminals.host(id) == Some(cordis_desktop_core::hosts::LOCAL_ID));
        let directory =
            pane.and_then(|id| self.terminals.live(id)).and_then(|pane| pane.directory.clone());
        let home = cordis_desktop_core::home::folder();
        let field = Field {
            initial: clipboard_suggestion(
                cx.read_from_clipboard(),
                directory.as_deref(),
                home.as_deref(),
            ),
            ..Field::new("Path", FieldKind::Text)
        };
        let dialog = Dialog::new(
            "Open Path",
            None,
            vec![field],
            vec![Action::cancel("Cancel"), Action::confirm("Open")],
        );
        let answer = platform::ask(window, &dialog);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(reply)) = answer.await else { return };
            if !dialog.affirms(&reply) {
                return;
            }
            let typed = reply.values.first().cloned().unwrap_or_default();
            let path = file_path(&typed, directory.as_deref(), home.as_deref());
            // A Windows path may be on an unavailable mapped or UNC drive.
            #[cfg(windows)]
            let path = cx
                .background_executor()
                .spawn(async move { path.filter(|path| path.exists()) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                #[cfg(not(windows))]
                let path = path.filter(|path| path.exists());
                match path {
                    Some(path) => cx.open_with_system(&path),
                    None => this.notice("Not Found", "", window),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(windows))]
    fn a_path_is_absolute_home_relative_to_the_terminal_or_a_file_url() {
        let home = Some(Path::new("/Users/me"));
        let here = Some("/srv/app");
        assert_eq!(file_path("~/notes.md", here, home), Some("/Users/me/notes.md".into()));
        assert_eq!(file_path("~", here, home), Some("/Users/me".into()));
        assert_eq!(file_path(" /etc/hosts ", here, home), Some("/etc/hosts".into()));
        assert_eq!(file_path("logs/../a.txt", here, home), Some("/srv/app/a.txt".into()));
        assert_eq!(file_path("a.txt", Some("relative"), home), None);
        assert_eq!(file_path("a.txt", None, home), None);
        assert_eq!(file_path("file:///tmp/a%20b", here, home), Some("/tmp/a b".into()));
        assert_eq!(file_path("two\nlines", here, home), None);
        assert_eq!(file_path("", here, home), None);
    }

    #[test]
    fn only_pasted_text_that_reads_as_a_path_is_offered() {
        let home = Some(Path::new(if cfg!(windows) { r"C:\Users\me" } else { "/Users/me" }));
        let location = if cfg!(windows) { r"C:\src" } else { "/srv" };
        assert_eq!(suggestion(Some(" ~/a "), None, home), "~/a");
        assert_eq!(suggestion(Some("src/main.rs"), Some(location), home), "src/main.rs");
        assert_eq!(suggestion(Some("hello"), Some(location), home), "");
        assert_eq!(suggestion(None, None, home), "");
    }

    #[cfg(windows)]
    #[test]
    fn windows_opens_drive_unc_file_url_and_relative_paths() {
        let home = Some(Path::new(r"C:\Users\me"));
        let here = Some(r"D:\src\app");
        for (input, expected) in [
            (r"~\notes.md", r"C:\Users\me\notes.md"),
            (r"C:\logs\a.txt", r"C:\logs\a.txt"),
            (r"\\server\share\notes.md", r"\\server\share\notes.md"),
            ("file:///D:/a%20b", r"D:\a b"),
            (r"..\report.csv", r"D:\src\report.csv"),
        ] {
            assert_eq!(file_path(input, here, home), Some(expected.into()));
        }
        assert_eq!(file_path(r"C:relative.txt", here, home), None);
        assert_eq!(file_path(r"/etc/hosts", here, home), None);
        assert_eq!(suggestion(Some(r"C:\logs\a.txt"), here, home), r"C:\logs\a.txt");
    }

    #[cfg(windows)]
    #[test]
    fn windows_accepts_a_quoted_explorer_path() {
        for path in [r"C:\My Notes\学习.txt", r"\\server\share\my report.csv"] {
            let quoted = format!("\"{path}\"");
            assert_eq!(file_path(&quoted, None, None), Some(path.into()));
            assert_eq!(suggestion(Some(&quoted), None, None), quoted);
        }
        assert_eq!(file_path(r#""C:\one.txt" "D:\two.txt""#, None, None), None);
        assert_eq!(file_path(r#""C:\incomplete.txt"#, None, None), None);
        assert_eq!(file_path("\"\"", None, None), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_prefills_a_single_copied_file_from_its_native_path() {
        use gpui::{ClipboardEntry, ExternalPaths};

        let text = r"C:\different.txt";
        let file = r"C:\My Notes\学习.txt";
        let item = |paths: Vec<PathBuf>| {
            let mut item = ClipboardItem::new_string(text.into());
            item.entries.push(ClipboardEntry::ExternalPaths(ExternalPaths(paths.into())));
            Some(item)
        };
        assert_eq!(clipboard_suggestion(item(vec![file.into()]), None, None), file);
        assert_eq!(clipboard_suggestion(item(vec![file.into(), text.into()]), None, None), "");
        assert_eq!(clipboard_suggestion(item(Vec::new()), None, None), text);
    }
}
