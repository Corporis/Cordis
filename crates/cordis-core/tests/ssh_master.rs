//! One master per route, whatever its socket path was left holding.
//!
//! The `ssh` here is a script that answers as OpenSSH does for one
//! ControlPath: `-O check` succeeds once a master is up, and `-M` finding
//! the path taken logs in anyway, without a socket, and stays behind. A
//! forward (`-W`) through the master is refused by the far side at once,
//! unless the master's link is dead (`<socket>.deaf`): then it waits, as a
//! real one does until its keepalive gives up. `-O stop` lets go of the
//! socket.
#![cfg(unix)]

use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cordis_core::SshClient;

const FAKE_SSH: &str = r#"#!/bin/sh
log=""; cp=""; mode=""; prev=""
for a in "$@"; do
  case "$prev" in
    -E) log="$a" ;;
    -o) case "$a" in ControlPath=*) cp="${a#ControlPath=}" ;; esac ;;
    -O) mode="O-$a" ;;
  esac
  case "$a" in -G) mode=G ;; -M) mode=M ;; -W) mode=W ;; esac
  prev="$a"
done
case "$mode" in
  G) printf 'user ada\nhostname lab\nport 22\ncontrolpath %s\ncontrolpersist 600\nserveraliveinterval 5\n' "$cp" ;;
  O-check) [ -f "$cp.up" ] ;;
  O-stop) echo stop >> "$cp.stops"; rm -f "$cp.up" ;;
  W)
    [ -f "$cp.deaf" ] && exec sleep 30
    echo "Stdio forwarding request failed: Session open refused by peer" >&2
    exit 255 ;;
  M)
    echo M >> "$cp.calls"
    sleep 0.3
    if [ -e "$cp" ] || [ -n "$FAKE_NO_BIND" ]; then
      echo "ControlSocket $cp already exists, disabling multiplexing" >> "$log"
      sh -c 'sleep 30; true' logged-in "$log" "$cp" > /dev/null 2>&1 &
      exit 0
    fi
    rm -f "$cp.deaf"
    touch "$cp.up" ;;
  *) exit 255 ;;
esac
"#;

/// A folder of its own, with the fake `ssh` in it, and a client for a
/// socket there.
struct Bench {
    dir: PathBuf,
    socket: PathBuf,
    client: SshClient,
}

impl Bench {
    fn new(name: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        // Short: a Unix socket path is limited to 104 bytes on a Mac.
        let dir = std::env::temp_dir().join(format!("tsm-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("ssh");
        std::fs::write(&program, FAKE_SSH).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = dir.join("s");
        let client = SshClient::new("lab")
            .program(program.to_string_lossy())
            .args(["-o".to_owned(), format!("ControlPath={}", socket.display())]);
        Self { dir, socket, client }
    }

    fn masters_started(&self) -> usize {
        self.lines(".calls")
    }

    fn masters_stopped(&self) -> usize {
        self.lines(".stops")
    }

    fn lines(&self, suffix: &str) -> usize {
        let path = with_suffix(&self.socket, suffix);
        std::fs::read_to_string(path).map(|text| text.lines().count()).unwrap_or(0)
    }

    /// The master's link stops carrying anything, as a laptop's does
    /// asleep: the master still says it is running.
    /// Whether `-O check` says the master is running. Asked again when it
    /// says no: on a loaded machine the check can outlast its two seconds,
    /// which is a slow answer, not a master gone.
    async fn says_running(&self) -> bool {
        for _ in 0..3 {
            if self.client.master_running().await {
                return true;
            }
        }
        false
    }

    fn kill_link(&self) {
        std::fs::write(with_suffix(&self.socket, ".deaf"), "").unwrap();
    }

    /// Whether a process naming this bench's socket is still running.
    fn left_behind(&self) -> bool {
        let pattern = self.socket.to_string_lossy().into_owned();
        std::process::Command::new("pgrep")
            .arg("-f")
            .arg(pattern)
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

const IDLE: Duration = Duration::from_secs(60);

/// A master that died without cleaning up leaves its socket refusing
/// connections. OpenSSH unlinks such a socket for a client that may become
/// master; `ssh -M` does not, and logs in without one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_socket_left_by_a_dead_master_is_cleared() {
    let bench = Bench::new("stale");
    drop(UnixListener::bind(&bench.socket).unwrap());
    assert!(bench.socket.exists(), "a dropped listener leaves its socket");

    bench.client.ensure_master(&[], IDLE).await.expect("a master on the cleared path");

    assert_eq!(bench.masters_started(), 1);
    assert!(bench.says_running().await);
    assert!(!bench.socket.exists(), "the stale socket is gone");
}

/// A master that holds the path but never answers is replaced. Unlinking
/// the path closes nothing: the sessions it carries keep their connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_master_that_never_answers_is_replaced() {
    let bench = Bench::new("deaf");
    let _deaf = UnixListener::bind(&bench.socket).unwrap();

    bench.client.ensure_master(&[], IDLE).await.expect("a master in its place");

    assert_eq!(bench.masters_started(), 1);
    assert!(bench.says_running().await);
}

/// Tabs restored together dial the same route together: one logs in, the
/// rest share what it left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tabs_dialling_one_route_together_log_in_once() {
    let bench = Bench::new("many");
    let (a, b, c) = (bench.client.clone(), bench.client.clone(), bench.client.clone());
    let (a, b, c) = tokio::join!(
        a.ensure_master(&[], IDLE),
        b.ensure_master(&[], IDLE),
        c.ensure_master(&[], IDLE)
    );
    a.and(b).and(c).expect("every tab has the master");
    assert_eq!(bench.masters_started(), 1);
}

/// A master already answering is used as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_master_is_not_started_again() {
    let bench = Bench::new("live");
    bench.client.ensure_master(&[], IDLE).await.unwrap();
    bench.client.ensure_master(&[], IDLE).await.unwrap();
    assert_eq!(bench.masters_started(), 1);
    assert_eq!(bench.masters_stopped(), 0);
}

/// A master whose link died quietly still answers `-O check`, and a shell
/// given to it would wait, showing nothing, until its keepalive gave up.
/// It stops listening — what it carries goes on — and another logs in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_master_whose_link_died_is_replaced() {
    let bench = Bench::new("dead");
    bench.client.ensure_master(&[], IDLE).await.unwrap();
    bench.kill_link();
    assert!(bench.says_running().await, "the master still says it is running");

    let replaced =
        tokio::time::timeout(Duration::from_secs(15), bench.client.ensure_master(&[], IDLE))
            .await
            .expect("a dead link is given up on, not waited out");

    replaced.expect("a master in its place");
    assert_eq!(bench.masters_stopped(), 1);
    assert_eq!(bench.masters_started(), 2);
}

/// A terminal opened on a live terminal's lease, whose master's link died,
/// is refused rather than left waiting: the consumer logs in afresh.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lease_whose_link_died_refuses_a_shell() {
    use cordis_core::Connection;
    use cordis_core::terminal::{Options, ScreenSize};

    let bench = Bench::new("lease");
    bench.client.ensure_master(&[], IDLE).await.unwrap();
    bench.kill_link();
    let lease = Connection::OpenSsh(bench.client.clone());

    let opened = tokio::time::timeout(
        Duration::from_secs(15),
        lease.shell_recorded(
            "xterm-256color",
            &[],
            ScreenSize::new(80, 24),
            Options::default(),
            None,
            None,
        ),
    )
    .await
    .expect("a dead link is given up on, not waited out");

    let Err(error) = opened else { panic!("a shell on a link that carries nothing") };
    assert!(error.cause.contains("does not answer"), "{}", error.cause);
}

/// `ssh -M` that logged in but bound no socket forked into the background
/// holding a login nothing can use. It is ended, and what is said is ours.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_login_left_without_a_socket_is_ended() {
    let bench = Bench::new("orphan");
    let environment = [("FAKE_NO_BIND".to_owned(), "1".to_owned())];

    let error = bench.client.ensure_master(&environment, IDLE).await.unwrap_err();

    assert!(!error.cause.contains("ControlSocket"), "ssh's words: {}", error.cause);
    let gone = tokio::time::timeout(Duration::from_secs(3), async {
        while bench.left_behind() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(gone.is_ok(), "the login without a socket is still running");
}
