//! A stall's stacks, taken by `/usr/bin/sample` while it lasts: where the
//! main thread is, which a label alone cannot say. Only outside the
//! sandbox, which keeps one process from reading another's.

use std::path::Path;
use std::process::{Command, Stdio};

/// Seconds of stacks taken: a stall worth seeing lasts this long.
const SECONDS: &str = "2";

/// Samples this process into `into`, without waiting for it.
pub(crate) fn sample_stall(into: &Path) {
    if std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some() {
        return;
    }
    let spawned = Command::new("/usr/bin/sample")
        .arg(std::process::id().to_string())
        .arg(SECONDS)
        .arg("-mayDie")
        .arg("-file")
        .arg(into)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        // Reaped on its own thread: it outlives the look that started it.
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(error) => eprintln!("cordis-desktop: sample: {error}"),
    }
}
