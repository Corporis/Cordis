//! What keeps one ControlMaster per route: what a socket path holds, one
//! master started at a time, and no login left running without a socket.
//!
//! OpenSSH does the multiplexing; this only keeps `ssh -M` out of the two
//! situations it handles badly. Finding its path taken, it does not fail:
//! it logs in anyway, binds nothing, forks into the background and exits 0,
//! leaving a login that nothing can use and that never ends.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use tether_local::Command;

/// How long a socket is given to accept a connection.
const ACCEPT_BUDGET: Duration = Duration::from_secs(1);

/// What a ControlPath holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Socket {
    /// Nothing: a master can bind there.
    Absent,
    /// A socket nobody listens on, left by a master that ended without
    /// cleaning up. OpenSSH unlinks such a socket for a client that may
    /// become master; `ssh -M` itself does not.
    Stale,
    /// A socket something listens on.
    Listening,
    /// Something that is not a socket. Not ours to remove.
    Other,
}

pub(crate) async fn socket_at(path: &Path) -> Socket {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return Socket::Absent;
    };
    probe(path, metadata).await
}

#[cfg(unix)]
async fn probe(path: &Path, metadata: std::fs::Metadata) -> Socket {
    use std::os::unix::fs::FileTypeExt;
    if !metadata.file_type().is_socket() {
        return Socket::Other;
    }
    match tokio::time::timeout(ACCEPT_BUDGET, tokio::net::UnixStream::connect(path)).await {
        Ok(Ok(_)) => Socket::Listening,
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused => Socket::Stale,
        Ok(Err(_)) => Socket::Other,
        // A full backlog: something is there, too busy to accept.
        Err(_) => Socket::Listening,
    }
}

#[cfg(not(unix))]
async fn probe(_path: &Path, _metadata: std::fs::Metadata) -> Socket {
    Socket::Other
}

/// The turn a route's master is started in. Tabs restored together dial
/// one route together; each `ssh -M` after the first would find the path
/// taken.
pub(crate) fn route_lock(route: u64) -> Arc<tokio::sync::Mutex<()>> {
    type Routes = Mutex<HashMap<u64, Arc<tokio::sync::Mutex<()>>>>;
    static ROUTES: OnceLock<Routes> = OnceLock::new();
    let mut routes =
        ROUTES.get_or_init(Routes::default).lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(routes.entry(route).or_default())
}

/// Ends the `ssh -M` that logged in without binding its socket. Its `-E`
/// log path is unique to the call, and it is in the daemon's arguments.
pub(crate) async fn reap(log: &Path) {
    let pattern = escape(&log.to_string_lossy());
    match Command::new("pkill").arg("-f").arg(pattern).capture(256).await {
        // 1 is "nothing matched": it had already gone.
        Ok(captured) if matches!(captured.status, Some(0 | 1)) => {}
        Ok(captured) => tracing::warn!(
            status = ?captured.status,
            "a login ssh left without a socket could not be ended"
        ),
        Err(error) => {
            tracing::warn!(%error, "a login ssh left without a socket could not be ended")
        }
    }
}

/// `text` as a pattern that matches only itself.
fn escape(text: &str) -> String {
    text.chars().fold(String::with_capacity(text.len()), |mut pattern, c| {
        if r"\.^$*+?()[]{}|".contains(c) {
            pattern.push('\\');
        }
        pattern.push(c);
        pattern
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn a_path_is_read_for_what_it_holds() {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!("tsk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = |name: &str| dir.join(name);

        assert_eq!(socket_at(&path("none")).await, Socket::Absent);
        drop(UnixListener::bind(path("stale")).unwrap());
        // A process another test forks holds the listener until it execs,
        // and while it does the socket is listened on: wait that out.
        let mut stale = socket_at(&path("stale")).await;
        for _ in 0..100 {
            if stale != Socket::Listening {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            stale = socket_at(&path("stale")).await;
        }
        assert_eq!(stale, Socket::Stale);
        let _live = UnixListener::bind(path("live")).unwrap();
        assert_eq!(socket_at(&path("live")).await, Socket::Listening);
        std::fs::write(path("file"), "").unwrap();
        assert_eq!(socket_at(&path("file")).await, Socket::Other);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_path_matches_only_itself() {
        assert_eq!(escape("/tmp/tether-ssh-7.log"), r"/tmp/tether-ssh-7\.log");
        assert_eq!(escape("a+b(1)"), r"a\+b\(1\)");
    }

    #[test]
    fn one_route_is_one_turn() {
        assert!(Arc::ptr_eq(&route_lock(7), &route_lock(7)));
        assert!(!Arc::ptr_eq(&route_lock(7), &route_lock(8)));
    }
}
