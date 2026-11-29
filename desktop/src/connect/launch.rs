//! What a new shell starts with from its tab's history: the directory it
//! was in, and the archive its rows go on being written to.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tether_core::history::HistoryArchive;

#[derive(Clone)]
pub(crate) struct Launch {
    pub(crate) directory: Option<String>,
    archive: Option<(PathBuf, bool)>,
    lines: Option<u64>,
    /// Where an archive that would not open is reported.
    problem: Arc<Mutex<Option<String>>>,
}

impl Launch {
    pub(crate) fn new(
        directory: Option<String>,
        archive: Option<(PathBuf, bool)>,
        lines: Option<u64>,
        problem: Arc<Mutex<Option<String>>>,
    ) -> Self {
        Self { directory, archive, lines, problem }
    }

    /// The archive, opened; `None` without one, or when it would not open,
    /// which is reported.
    pub(crate) fn archive(self) -> Option<HistoryArchive> {
        let (path, legacy) = self.archive?;
        let reopening = legacy || path.join("history.sqlite").is_file();
        let opened = if reopening {
            HistoryArchive::reopen(&path, self.lines)
        } else {
            HistoryArchive::create(&path, self.lines)
        };
        match opened {
            Ok(archive) => Some(archive),
            Err(error) => {
                eprintln!("tether-desktop: history: {error}");
                if let Ok(mut problem) = self.problem.lock() {
                    *problem = Some(error.to_string());
                }
                None
            }
        }
    }
}
