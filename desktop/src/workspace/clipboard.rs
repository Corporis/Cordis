//! Pasting what the clipboard holds into the terminal in front.
//!
//! Text is typed as a paste. Files copied in Finder, and an image — a
//! screenshot, a picture copied from a page — are put in a paste folder of
//! the cache (`crate::cache`) where the shell runs, and their paths there
//! are typed: on this machine a Finder copy's own paths, and an image saved
//! here; on another machine both sent there over the terminal's own files
//! session. A program that takes a picture by its path, an agent's command
//! line, then has the picture.
//!
//! ⌘V pastes. ⌃V is a program's own key, and on this machine a program
//! reads the clipboard itself; on another machine it would read that
//! machine's, which does not have this picture. There ⌃V with files or an
//! image on the clipboard pastes them as ⌘V does; with text it stays the
//! program's.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use cordis_core::files::Error as FileError;
use cordis_core::terminal::Input;
use cordis_desktop_core::background::Direction;
use cordis_desktop_core::split::PaneId;
use cordis_plugin::Transfer;
use gpui::{ClipboardEntry, ClipboardItem, Context, Image, ImageFormat, Keystroke, Window};

use super::Desktop;
use crate::cache;

/// The multi-line paste question's checkbox.
#[cfg(target_os = "macos")]
const DONT_ASK_AGAIN: &str = "Don't Ask Again";

/// What a paste carries. A file copy can also carry a text or image representation.
#[derive(Debug, PartialEq)]
enum Pasted {
    Files(Vec<PathBuf>),
    Text(String),
    Image(Image),
}

fn pasted(item: ClipboardItem) -> Option<Pasted> {
    let mut text = None;
    #[cfg(windows)]
    let mut image = None;
    for entry in item.into_entries() {
        match entry {
            ClipboardEntry::ExternalPaths(paths) => {
                #[cfg(windows)]
                if paths.paths().is_empty() {
                    continue;
                }
                return Some(Pasted::Files(paths.paths().to_vec()));
            }
            ClipboardEntry::Image(picture) => {
                #[cfg(windows)]
                image.get_or_insert(picture);
                #[cfg(not(windows))]
                return Some(Pasted::Image(picture));
            }
            ClipboardEntry::String(string) => {
                text.get_or_insert_with(|| string.text().clone());
            }
        }
    }
    #[cfg(windows)]
    if let Some(image) = image {
        return Some(Pasted::Image(image));
    }
    text.map(Pasted::Text)
}

/// ⌃V and nothing else held.
fn is_control_v(keystroke: &Keystroke) -> bool {
    let held = &keystroke.modifiers;
    keystroke.key == "v" && held.control && !held.platform && !held.alt && !held.shift
}

/// The extension a program reads `format` by.
fn extension(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Webp => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Svg => "svg",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        ImageFormat::Ico => "ico",
        ImageFormat::Pnm => "pnm",
    }
}

/// The picture as `image.<format>` in a new paste folder here: the
/// folder's name, for the same folder on a far side, and the file.
fn save(image: &Image) -> std::io::Result<(String, PathBuf)> {
    let (name, folder) = cache::folder(cache::PASTED)?;
    let file = folder.join(format!("image.{}", extension(image.format)));
    std::fs::write(&file, &image.bytes)?;
    Ok((name, file))
}

impl Desktop {
    /// ⌘V on the terminal in front.
    pub(crate) fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match cx.read_from_clipboard().and_then(pasted) {
            #[cfg(target_os = "macos")]
            Some(Pasted::Text(text))
                if text.contains(['\r', '\n'])
                    && cordis_desktop_core::quick::Preferences::load().confirm_paste =>
            {
                use cordis_desktop_core::dialog::{Dialog, Role};

                let Some(pane) = self.shown() else { return };
                let Some(live) = self.terminals.live(pane) else { return };
                let session_id = live.session.id();
                let dialog =
                    Dialog::confirm("Paste multiple lines?", None, "Paste", Role::Confirm, vec![])
                        .with_suppression(DONT_ASK_AGAIN);
                let answer = crate::platform::ask(window, &dialog);
                cx.spawn(async move |this, cx| {
                    let Ok(Some(reply)) = answer.await else { return };
                    if dialog.affirms(&reply) {
                        let _ = this.update(cx, |this, cx| {
                            // Ticked and pasted: the next paste is not asked
                            // about. Settings ▸ General turns it back on.
                            if reply.suppressed {
                                this.update_window_prefs(|prefs| prefs.confirm_paste = false, cx);
                            }
                            if this.shown() == Some(pane)
                                && this
                                    .terminals
                                    .live(pane)
                                    .is_some_and(|p| p.session.id() == session_id)
                            {
                                this.send_one(pane, Input::Paste(text));
                            }
                        });
                    }
                })
                .detach();
            }
            Some(Pasted::Text(text)) => self.send(Input::Paste(text)),
            Some(other) => {
                if let Some(pane) = self.shown() {
                    self.paste_files(pane, other, window, cx);
                }
            }
            None => {}
        }
    }

    /// ⌃V where the shell is on another machine and the clipboard has files
    /// or an image. `false` leaves the key to the program.
    pub(crate) fn paste_on_control_v(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !is_control_v(keystroke) {
            return false;
        }
        let Some(pane) = self.shown() else { return false };
        if self.terminals.host(pane) == Some(cordis_desktop_core::hosts::LOCAL_ID) {
            return false;
        }
        match cx.read_from_clipboard().and_then(pasted) {
            None | Some(Pasted::Text(_)) => false,
            Some(other) => {
                self.paste_files(pane, other, window, cx);
                true
            }
        }
    }

    /// Files, or an image saved as one, where `pane`'s shell is, their paths
    /// there typed.
    fn paste_files(
        &mut self,
        pane: PaneId,
        pasted: Pasted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, sources) = match pasted {
            Pasted::Files(paths) => (None, paths),
            Pasted::Image(image) => match save(&image) {
                Ok((name, file)) => (Some(name), vec![file]),
                Err(error) => {
                    self.notice("Could Not Paste", &error.to_string(), window);
                    return;
                }
            },
            Pasted::Text(_) => return,
        };
        if self.terminals.host(pane) == Some(cordis_desktop_core::hosts::LOCAL_ID) {
            let typed: Vec<String> =
                sources.iter().map(|path| path.display().to_string()).collect();
            self.paste_paths(pane, &typed);
            return;
        }
        let Some(connection) = self.plugins.file_connection(pane) else { return };
        let name = name.unwrap_or_else(cache::folder_name);
        // The tab's foot shows how much has gone, in an upload's colour; a
        // phone keeps it going while the app is away, and its Stop there
        // ends it quietly, as the person's own no.
        let total: u64 =
            sources.iter().filter_map(|path| fs::metadata(path).ok()).map(|meta| meta.len()).sum();
        let transfer = Arc::new(Transfer::new());
        transfer.expect(total);
        let running = self.background.in_flight.track(&transfer, Direction::Up);
        let (report, cancellation) = crate::files_shelf::reporting(&transfer);
        let sent = self.runtime.spawn(async move {
            let _running = running;
            let files = connection.files().await.map_err(Some)?;
            cache::send_pasted(&files, &name, &sources, report, &cancellation).await.map_err(
                |error| (!matches!(error, FileError::Cancelled)).then(|| error.to_string()),
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            while !sent.is_finished() {
                let percent = sending_percent(transfer.done(), total);
                let _ = this.update(cx, |this, cx| this.sending_progress(pane, Some(percent), cx));
                cx.background_executor().timer(SENDING_TICK).await;
            }
            let sent = sent.await.unwrap_or_else(|error| Err(Some(error.to_string())));
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending_progress(pane, None, cx);
                match sent {
                    Ok(paths) => this.paste_paths(pane, &paths),
                    Err(Some(error)) => this.notice("Could Not Paste", &error, window),
                    Err(None) => {}
                }
            });
        })
        .detach();
    }
}

/// How often a paste on its way redraws its tab's progress line.
const SENDING_TICK: std::time::Duration = std::time::Duration::from_millis(200);

/// `done` of `total` bytes as a chip's percent; an empty paste is done.
fn sending_percent(done: u64, total: u64) -> u8 {
    if total == 0 {
        return 100;
    }
    (done.min(total) * 100 / total) as u8
}

#[cfg(test)]
mod tests {
    use gpui::{ExternalPaths, Modifiers};

    use super::*;

    #[test]
    fn a_paste_on_its_way_is_a_percent_of_its_bytes() {
        assert_eq!(sending_percent(0, 400), 0);
        assert_eq!(sending_percent(100, 400), 25);
        assert_eq!(sending_percent(900, 400), 100, "a file that grew is done, not past it");
        assert_eq!(sending_percent(0, 0), 100);
    }

    #[test]
    fn a_finder_copy_pastes_its_files_not_their_names() {
        let item = ClipboardItem::from(ClipboardEntry::ExternalPaths(ExternalPaths(
            vec![PathBuf::from("/Users/a/shot.png")].into(),
        )));
        assert_eq!(pasted(item), Some(Pasted::Files(vec![PathBuf::from("/Users/a/shot.png")])));
    }

    #[test]
    fn text_is_typed_and_a_picture_is_a_picture() {
        assert_eq!(
            pasted(ClipboardItem::new_string("ls\n".into())),
            Some(Pasted::Text("ls\n".into()))
        );
        let picture = Image { format: ImageFormat::Png, bytes: vec![1, 2, 3], id: 7 };
        assert_eq!(pasted(ClipboardItem::from(picture.clone())), Some(Pasted::Image(picture)));
    }

    #[cfg(windows)]
    #[test]
    fn windows_prefers_copied_files_regardless_of_clipboard_format_order() {
        let file = PathBuf::from("C:/Users/example/photo.png");
        let image = Image { format: ImageFormat::Png, bytes: vec![1, 2, 3], id: 8 };
        let mut entries: Vec<_> =
            ClipboardItem::new_string(file.display().to_string()).into_entries().collect();
        entries.push(ClipboardEntry::Image(image.clone()));
        entries.push(ClipboardEntry::ExternalPaths(ExternalPaths(vec![file.clone()].into())));
        assert_eq!(pasted(ClipboardItem { entries }), Some(Pasted::Files(vec![file])));

        let entries = vec![
            ClipboardEntry::ExternalPaths(ExternalPaths(Vec::new().into())),
            ClipboardEntry::Image(image.clone()),
        ];
        assert_eq!(pasted(ClipboardItem { entries }), Some(Pasted::Image(image)));
    }

    #[test]
    fn only_a_bare_control_v_is_taken() {
        let key = |modifiers: Modifiers| Keystroke { modifiers, key: "v".into(), key_char: None };
        assert!(is_control_v(&key(Modifiers::control())));
        assert!(!is_control_v(&key(Modifiers::command())));
        assert!(!is_control_v(&key(Modifiers::control_shift())));
        assert!(!is_control_v(&Keystroke { key: "c".into(), ..key(Modifiers::control()) }));
    }

    #[test]
    fn a_picture_keeps_the_extension_a_program_reads_it_by() {
        assert_eq!(extension(ImageFormat::Png), "png");
        assert_eq!(extension(ImageFormat::Jpeg), "jpg");
    }
}
