//! One terminal as the workspace keeps it: its session, the view that shows
//! and drives it (`cordis_view::TerminalView`), and what its chip is named
//! from. What the terminal is drawn with is `look`; the faces it can be
//! drawn in, `fonts`.

mod fonts;
mod look;

use std::path::Path;
use std::sync::Arc;

use cordis_core::TerminalSession;
use cordis_core::terminal::Input;
use cordis_view::TerminalView;
use gpui::{Entity, Subscription};

pub(crate) use self::fonts::{faces as font_faces, import as import_font};
#[cfg(windows)]
pub(crate) use self::look::glass;
#[cfg(feature = "snapshot")]
pub(crate) use self::look::style_in;
#[cfg(windows)]
pub(crate) use self::look::{WindowScheme, track_native_frame};
pub(crate) use self::look::{
    apply_window_look, backdrop, style, system_window_appearance, window_background,
};

pub struct Pane {
    pub session: Arc<TerminalSession>,
    pub view: Entity<TerminalView>,
    /// The program in front of the shell, and the directory the shell
    /// reported: what the chip is named from (`refreshLabels`).
    pub command: Option<String>,
    pub directory: Option<String>,
    /// What the view tells the workspace.
    _events: Subscription,
}

impl Pane {
    pub fn new(
        session: Arc<TerminalSession>,
        view: Entity<TerminalView>,
        events: Subscription,
    ) -> Self {
        Self { session, view, command: None, directory: None, _events: events }
    }

    /// Reads what the chip is named from. True when it changed.
    pub fn refresh_labels(&mut self) -> bool {
        let command = crate::platform::foreground_command(self.session.local_process_id());
        let directory = self.session.working_directory();
        let changed = command != self.command || directory != self.directory;
        self.command = command;
        self.directory = directory;
        changed
    }

    /// Files dropped on a shell on this machine: their paths, typed.
    pub fn type_paths(&self, paths: &[&Path]) {
        let paths: Vec<_> = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
        let text = cordis_desktop_core::dropped::words_for_session(&paths, &self.session);
        if text.is_empty() {
            return;
        }
        if let Err(error) = self.session.send(&Input::Paste(text)) {
            eprintln!("cordis-desktop: drop: {error}");
        }
    }

    /// Ends the session. The view, and its surface, go with the pane.
    pub fn close(&self) {
        self.session.close_in_place();
    }
}
