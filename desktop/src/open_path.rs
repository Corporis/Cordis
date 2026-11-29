//! File ▸ Open Path…: a path typed or pasted, opened with whatever this
//! machine opens it with (`OpenPath`). A relative path is the terminal's
//! working directory's; `~` is this account's home.

use std::path::{Path, PathBuf};

use gpui::{Context, Window};
use tether_desktop_core::dialog::{Action, Dialog, Field, FieldKind};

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
    if text.is_empty() || text.contains(['\n', '\r']) {
        return None;
    }
    if text.starts_with("file:") {
        let url = url::Url::parse(text).ok()?;
        return url
            .to_file_path()
            .ok()
            .filter(|path| path.as_os_str().len() > 1 || path.is_absolute());
    }
    let path = if text == "~" || text.starts_with("~/") {
        home?.join(text.trim_start_matches('~').trim_start_matches('/'))
    } else if text.starts_with('/') {
        PathBuf::from(text)
    } else {
        let directory = directory.filter(|directory| directory.starts_with('/'))?;
        Path::new(directory).join(text)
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
    let looks = text.starts_with(['/', '~']) || text.starts_with("file:") || text.contains('/');
    if looks && file_path(text, directory, home).is_some() {
        text.to_owned()
    } else {
        String::new()
    }
}

impl Desktop {
    /// Asks for a path and opens it. A missing one is said here.
    pub(crate) fn ask_open_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self
            .shown()
            .and_then(|id| self.terminals.live(id))
            .and_then(|pane| pane.directory.clone());
        let home = dirs::home_dir();
        let pasted = cx.read_from_clipboard().and_then(|item| item.text());
        let field = Field {
            initial: suggestion(pasted.as_deref(), directory.as_deref(), home.as_deref()),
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
            let _ =
                this.update_in(cx, |this, window, cx| match path.filter(|path| path.exists()) {
                    Some(path) => cx.open_with_system(&path),
                    None => this.notice("Not Found", "", window),
                });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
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
        let home = Some(Path::new("/Users/me"));
        assert_eq!(suggestion(Some(" ~/a "), None, home), "~/a");
        assert_eq!(suggestion(Some("src/main.rs"), Some("/srv"), home), "src/main.rs");
        assert_eq!(suggestion(Some("hello"), Some("/srv"), home), "");
        assert_eq!(suggestion(None, None, home), "");
    }
}
