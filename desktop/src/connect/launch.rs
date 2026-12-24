//! What a new shell starts with from its tab's history: the directory it
//! was in, and the archive its rows go on being written to — and, for a tab
//! a Shortcut opened, the command it runs in the shell's place.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use cordis_core::history::HistoryArchive;

#[derive(Clone)]
pub(crate) struct Launch {
    pub(crate) directory: Option<String>,
    /// Run in the shell's place, as `ssh -t host command` runs it.
    pub(crate) command: Option<String>,
    archive: Option<PathBuf>,
    lines: Option<u64>,
    /// This terminal's own value of `shell_tty::MARKER`, which a remote
    /// shell is started with: how its tty is found among siblings.
    pub(crate) marker: Option<String>,
    /// The terminal a continued Mac is asked to show (`handoff::TERMINAL`).
    pub(crate) showing: Option<String>,
    /// Where an archive that would not open is reported.
    problem: Arc<Mutex<Option<String>>>,
}

impl Launch {
    pub(crate) fn new(
        directory: Option<String>,
        archive: Option<PathBuf>,
        lines: Option<u64>,
        problem: Arc<Mutex<Option<String>>>,
    ) -> Self {
        Self { directory, command: None, archive, lines, problem, marker: None, showing: None }
    }

    /// The same launch, its shell started with `marker`.
    pub(crate) fn marked(self, marker: String) -> Self {
        Self { marker: Some(marker), ..self }
    }

    /// The same launch, asking a Mac for `terminal`.
    pub(crate) fn showing(self, terminal: Option<String>) -> Self {
        Self { showing: terminal, ..self }
    }

    /// The archive, opened; `None` without one, or when it would not open,
    /// which is reported.
    pub(crate) fn archive(self) -> Option<HistoryArchive> {
        let path = self.archive?;
        let reopening = path.join("history.sqlite").is_file();
        let opened = if reopening {
            HistoryArchive::reopen(&path, self.lines)
        } else {
            HistoryArchive::create(&path, self.lines)
        };
        match opened {
            Ok(archive) => Some(archive),
            Err(error) => {
                eprintln!("cordis-desktop: history: {error}");
                if let Ok(mut problem) = self.problem.lock() {
                    *problem = Some(error.to_string());
                }
                None
            }
        }
    }
}
