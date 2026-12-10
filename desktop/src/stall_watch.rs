//! The main thread watched for stalls (`cordis_desktop_core::stall`): it
//! beats on a timer, a thread of its own looks at the beats, and a stall
//! is one line in `stalls.log` beside the library — when, how long, and
//! what the main thread was labelled as doing. A `stalls` folder beside
//! the log, made by whoever is chasing one, asks for each stall's stacks
//! too, at most once a minute, where the platform can take them.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use chrono::Local;
use cordis_desktop_core::stall::{self, BEAT_EVERY, LOOK_EVERY, Look, Stall, Watchdog};
use gpui::App;

/// Past this, the log starts again, the old one kept beside it.
const LOG_LIMIT: u64 = 1 << 20;

/// At most one stall's stacks a minute: taking them suspends the app.
const SAMPLE_EVERY: Duration = Duration::from_secs(60);

/// Whether a window of the app is in front. Behind, the system slows its
/// timers, and a late beat is not a stall anyone waits on.
static ACTIVE: AtomicBool = AtomicBool::new(true);

/// The beats, as milliseconds from `Beats::origin`.
struct Beats {
    origin: Instant,
    last: AtomicU64,
}

impl Beats {
    fn beat(&self) {
        let millis = Instant::now().saturating_duration_since(self.origin).as_millis();
        self.last.store(u64::try_from(millis).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    fn last(&self) -> Instant {
        self.origin + Duration::from_millis(self.last.load(Ordering::Relaxed))
    }
}

static BEATS: std::sync::OnceLock<Arc<Beats>> = std::sync::OnceLock::new();

/// Starts the beats and the thread that looks at them. Once per run.
pub(crate) fn watch_main_thread(cx: &mut App) {
    let Some(folder) = cordis_desktop_core::storage::support_dir() else { return };
    let beats = Arc::new(Beats { origin: Instant::now(), last: AtomicU64::new(0) });
    if BEATS.set(beats.clone()).is_err() {
        return;
    }
    let beating = beats.clone();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(BEAT_EVERY).await;
            beating.beat();
        }
    })
    .detach();
    let looking = std::thread::Builder::new()
        .name("cordis-stall-watch".to_owned())
        .spawn(move || look_forever(&beats, &folder));
    if let Err(error) = looking {
        eprintln!("cordis-desktop: stall watch: {error}");
    }
}

/// A window came to the front or went behind. Called on the main thread,
/// which also beats: a stall from here on counts from now.
pub(crate) fn set_active(active: bool) {
    if let Some(beats) = BEATS.get() {
        beats.beat();
    }
    ACTIVE.store(active, Ordering::Relaxed);
}

fn look_forever(beats: &Beats, folder: &Path) {
    let mut watchdog = Watchdog::default();
    let mut sampled: Option<Instant> = None;
    loop {
        std::thread::sleep(LOOK_EVERY);
        if !ACTIVE.load(Ordering::Relaxed) {
            watchdog = Watchdog::default();
            continue;
        }
        match watchdog.look(Instant::now(), beats.last(), stall::current()) {
            Look::Quiet => {}
            Look::Began(_) => {
                let due = sampled.is_none_or(|at| at.elapsed() >= SAMPLE_EVERY);
                let samples = folder.join("stalls");
                if due && samples.is_dir() {
                    sampled = Some(Instant::now());
                    let into =
                        samples.join(format!("{}.txt", Local::now().format("%Y%m%d-%H%M%S")));
                    crate::platform::sample_stall(&into);
                }
            }
            Look::Ended(stall) => record(folder, &stall),
        }
    }
}

fn record(folder: &Path, stall: &Stall) {
    let log = folder.join("stalls.log");
    if std::fs::metadata(&log).is_ok_and(|meta| meta.len() > LOG_LIMIT) {
        let _ = std::fs::rename(&log, folder.join("stalls.old.log"));
    }
    let line = line(Local::now().format("%Y-%m-%d %H:%M:%S").to_string(), stall);
    let written = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .and_then(|mut file| file.write_all(line.as_bytes()));
    if let Err(error) = written {
        eprintln!("cordis-desktop: {}: {error}", PathBuf::from(&log).display());
    }
}

fn line(when: String, stall: &Stall) -> String {
    let doing = if stall.doing.is_empty() { "unlabelled" } else { stall.doing };
    format!("{when} {:.2}s {doing}\n", stall.lasted.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_when_how_long_and_what() {
        let stall = Stall { lasted: Duration::from_millis(2_340), doing: "sync" };
        assert_eq!(line("2026-12-10 10:00:00".into(), &stall), "2026-12-10 10:00:00 2.34s sync\n");
        let unnamed = Stall { lasted: Duration::from_millis(300), doing: "" };
        assert_eq!(line("t".into(), &unnamed), "t 0.30s unlabelled\n");
    }
}
