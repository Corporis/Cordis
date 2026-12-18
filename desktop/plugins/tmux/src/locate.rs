//! Where tmux is on a host.
//!
//! A command run without a terminal gets the far side's bare `PATH` — on a
//! Mac, sshd's `/usr/bin:/bin:/usr/sbin:/sbin` — which has none of Homebrew,
//! MacPorts, Nix or `~/.local`: the shell a person types into reads their
//! profile, this one does not. So a line that comes back "not found" (127)
//! has tmux looked for where those install it, and every later line on that
//! connection runs with its folder first on `PATH`. A host whose bare `PATH`
//! has tmux runs every line as it is, and is never asked where it is.
//!
//! A path named in Settings ▸ Extensions ▸ tmux is tried first, on every
//! host; one where it is not there goes on as if none were named.

use std::sync::Arc;
use std::time::Duration;

use cordis_plugin::{BoxFuture, Forwarded, Host, Lease, Output, Row, SettingsEvent};

use crate::commands::quote;
use crate::shared::Shared;

/// Kept in the plugin's own storage: tmux, or the folder that holds it.
pub(crate) const PATH_KEY: &str = "tmuxPath";

/// Where package managers put tmux, in the order they are tried. `$HOME`
/// is the far side's.
const CANDIDATES: [&str; 11] = [
    // Homebrew on Apple silicon, then on Intel and by hand.
    "/opt/homebrew/bin",
    "/usr/local/bin",
    // MacPorts.
    "/opt/local/bin",
    // Homebrew on Linux.
    "/home/linuxbrew/.linuxbrew/bin",
    "\"$HOME\"/.linuxbrew/bin",
    // Nix, then NixOS.
    "\"$HOME\"/.nix-profile/bin",
    "/nix/var/nix/profiles/default/bin",
    "/run/current-system/sw/bin",
    "/snap/bin",
    "\"$HOME\"/.local/bin",
    "\"$HOME\"/bin",
];

/// The status a POSIX shell gives a command it could not find.
const NOT_FOUND: i32 = 127;

/// Where a connection's tmux was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// On the bare `PATH`, or nowhere: lines run as they are.
    Bare,
    /// In this folder, an absolute path on the far side.
    Folder(String),
}

/// The folder a named path means, as a shell word: tmux itself or its
/// folder, absolute or under `~`. `None` for nothing, a relative path, or
/// one that cannot be quoted.
pub(crate) fn named_folder(named: &str) -> Option<String> {
    let named = named.trim().trim_end_matches('/');
    let folder = named.strip_suffix("/tmux").unwrap_or(named);
    if folder == "~" {
        return Some("\"$HOME\"".into());
    }
    if let Some(rest) = folder.strip_prefix("~/") {
        return Some(format!("\"$HOME\"/{}", quote(rest)?));
    }
    folder.starts_with('/').then(|| quote(folder)).flatten()
}

/// Prints the folder tmux is in — `named` first, then, when the bare
/// `PATH` has none, [`CANDIDATES`] — or nothing when the bare `PATH` has
/// it. Fails when it is nowhere.
pub(crate) fn probe(named: Option<&str>) -> String {
    let look = |folders: &[String]| {
        format!(
            "for d in {}; do [ -x \"$d/tmux\" ] && {{ printf '%s\\n' \"$d\"; exit 0; }}; done",
            folders.join(" ")
        )
    };
    let candidates: Vec<String> = CANDIDATES.iter().map(|folder| (*folder).to_owned()).collect();
    let mut lines = Vec::new();
    if let Some(named) = named {
        lines.push(look(&[named.to_owned()]));
    }
    lines.push("command -v tmux >/dev/null 2>&1 && exit 0".into());
    lines.push(look(&candidates));
    lines.push("exit 1".into());
    lines.join("; ")
}

/// What [`probe`] printed, as a place. `None` when tmux is nowhere.
pub(crate) fn parse(output: &Output) -> Option<Place> {
    if output.status != Some(0) {
        return None;
    }
    let printed = String::from_utf8_lossy(&output.stdout);
    match printed.trim() {
        "" => Some(Place::Bare),
        folder if folder.starts_with('/') && !folder.contains('\n') => {
            Some(Place::Folder(folder.to_owned()))
        }
        _ => None,
    }
}

/// `line` run with `folder` first on `PATH`. `None` when the folder
/// cannot be quoted.
pub(crate) fn with_folder(folder: &str, line: &str) -> Option<String> {
    Some(format!("PATH={}:\"$PATH\"; export PATH; {line}", quote(folder)?))
}

/// A line typed into the terminal names tmux by its path when the person
/// named one: their interactive shell may not have it on `PATH` either.
pub(crate) fn typed(place: Option<&Place>, named: bool, line: &str) -> String {
    match (place, named) {
        (Some(Place::Folder(folder)), true) => match (line.strip_prefix("tmux "), quote(folder)) {
            (Some(rest), Some(folder)) => format!("{folder}/tmux {rest}"),
            _ => line.to_owned(),
        },
        _ => line.to_owned(),
    }
}

/// The lease a tab's lines run on, finding tmux where the bare `PATH`
/// does not.
pub(crate) struct Located {
    inner: Arc<dyn Lease>,
    shared: Arc<Shared>,
}

impl Located {
    pub(crate) fn wrap(inner: Arc<dyn Lease>, shared: &Arc<Shared>) -> Arc<dyn Lease> {
        Arc::new(Self { inner, shared: Arc::clone(shared) })
    }

    fn run(&self, line: String, longest: Option<Duration>) -> BoxFuture<Result<Output, String>> {
        let inner = Arc::clone(&self.inner);
        let shared = Arc::clone(&self.shared);
        Box::pin(async move {
            let run = |line: String| match longest {
                Some(longest) => inner.execute_waiting(line, longest),
                None => inner.execute(line),
            };
            let id = inner.id();
            let place = match shared.place(id) {
                Some(place) => place,
                None => match shared.named().as_deref().and_then(named_folder) {
                    Some(named) => {
                        let place = find(&*inner, Some(&named)).await;
                        shared.set_place(id, place.clone());
                        place
                    }
                    None => {
                        let output = run(line.clone()).await?;
                        if output.status != Some(NOT_FOUND) {
                            return Ok(output);
                        }
                        let place = find(&*inner, None).await;
                        shared.set_place(id, place.clone());
                        if place == Place::Bare {
                            return Ok(output);
                        }
                        place
                    }
                },
            };
            match place {
                Place::Folder(folder) => match with_folder(&folder, &line) {
                    Some(located) => run(located).await,
                    None => run(line).await,
                },
                Place::Bare => run(line).await,
            }
        })
    }
}

/// Where tmux is on the far side; [`Place::Bare`] when it is nowhere, so
/// its lines fail as they would have.
async fn find(lease: &dyn Lease, named: Option<&str>) -> Place {
    match lease.execute(probe(named)).await {
        Ok(output) => parse(&output).unwrap_or(Place::Bare),
        Err(_) => Place::Bare,
    }
}

impl Lease for Located {
    fn id(&self) -> u64 {
        self.inner.id()
    }

    fn execute(&self, command: String) -> BoxFuture<Result<Output, String>> {
        self.run(command, None)
    }

    fn execute_waiting(
        &self,
        command: String,
        longest: Duration,
    ) -> BoxFuture<Result<Output, String>> {
        self.run(command, Some(longest))
    }

    fn forward(&self, port: u16) -> BoxFuture<Result<Forwarded, String>> {
        self.inner.forward(port)
    }

    fn stop(&self, port: u16) {
        self.inner.stop(port);
    }
}

/// The path field under the plugin's switch in Settings ▸ Extensions.
pub(crate) fn rows(host: &dyn Host) -> Vec<Row> {
    vec![Row::Field {
        id: PATH_KEY.into(),
        label: "tmux Path".into(),
        value: host.get(PATH_KEY).unwrap_or_default(),
        placeholder: "Found automatically".into(),
        secure: false,
    }]
}

/// Keeps a changed path. `true` when it changed, so every host looks again.
pub(crate) fn setting(host: &dyn Host, event: &SettingsEvent) -> bool {
    let SettingsEvent::Changed(id, text) = event else {
        return false;
    };
    id == PATH_KEY && keep(host, text)
}

/// Keeps `text` as the tmux path. `true` when it changed.
pub(crate) fn keep(host: &dyn Host, text: &str) -> bool {
    let text = text.trim();
    if host.get(PATH_KEY).unwrap_or_default() == text {
        return false;
    }
    if let Err(error) = host.set(PATH_KEY, text) {
        eprintln!("cordis-tmux: the tmux path was not kept: {error}");
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use cordis_plugin::testing::block_on;

    use super::*;

    /// A Mac reached over SSH: tmux in Homebrew, not on the bare `PATH`.
    #[derive(Default)]
    struct Brewed {
        ran: Mutex<Vec<String>>,
    }

    impl Lease for Brewed {
        fn id(&self) -> u64 {
            7
        }

        fn execute(&self, command: String) -> BoxFuture<Result<Output, String>> {
            self.ran.lock().unwrap().push(command.clone());
            let answer = if command.starts_with("for d in") || command.starts_with("command -v") {
                output(0, "/opt/homebrew/bin\n")
            } else if command.starts_with("PATH='/opt/homebrew/bin'") {
                output(0, "tmux 3.5a\n")
            } else {
                output(NOT_FOUND, "")
            };
            Box::pin(async move { Ok(answer) })
        }

        fn forward(&self, _port: u16) -> BoxFuture<Result<Forwarded, String>> {
            Box::pin(async { Err("no ports".into()) })
        }

        fn stop(&self, _port: u16) {}
    }

    #[test]
    fn tmux_outside_the_bare_path_is_found_once_and_used_from_then_on() {
        let brewed = Arc::new(Brewed::default());
        let shared = Arc::new(Shared::default());
        let lease = Located::wrap(brewed.clone(), &shared);
        let first = block_on(lease.execute("tmux -V".into())).unwrap();
        assert_eq!(first.stdout, b"tmux 3.5a\n");
        assert_eq!(shared.place(7), Some(Place::Folder("/opt/homebrew/bin".into())));
        block_on(lease.execute("tmux list-sessions".into())).unwrap();
        let ran = brewed.ran.lock().unwrap().clone();
        assert_eq!(ran.len(), 4, "bare, look, located; then located at once: {ran:?}");
        assert_eq!(ran[0], "tmux -V");
        assert!(ran[1].contains("command -v tmux"));
        assert!(ran[3].ends_with("export PATH; tmux list-sessions"), "{}", ran[3]);
    }

    fn output(status: i32, stdout: &str) -> Output {
        Output { status: Some(status), stdout: stdout.as_bytes().to_vec(), stderr: Vec::new() }
    }

    #[test]
    fn a_named_path_is_tmux_or_its_folder_absolute_or_under_home() {
        assert_eq!(named_folder("/opt/homebrew/bin/tmux").as_deref(), Some("'/opt/homebrew/bin'"));
        assert_eq!(named_folder(" /opt/homebrew/bin/ ").as_deref(), Some("'/opt/homebrew/bin'"));
        assert_eq!(named_folder("~/bin/tmux").as_deref(), Some("\"$HOME\"/'bin'"));
        assert_eq!(named_folder("~").as_deref(), Some("\"$HOME\""));
        assert_eq!(named_folder("it's/'tmux'"), None, "relative");
        assert_eq!(named_folder("/a'b/tmux").as_deref(), Some(r"'/a'\''b'"));
        assert_eq!(named_folder("/bad\nfolder"), None);
        assert_eq!(named_folder(""), None);
    }

    #[test]
    fn the_probe_tries_the_named_folder_then_the_path_then_the_candidates() {
        let line = probe(Some("'/x'"));
        let named = line.find("for d in '/x';").expect("named first");
        let path = line.find("command -v tmux").expect("then the PATH");
        let candidates = line.find("/opt/homebrew/bin").expect("then where packages go");
        assert!(named < path && path < candidates, "{line}");
        assert!(line.ends_with("exit 1"));
        assert!(!probe(None).contains("'/x'"));
    }

    #[test]
    fn what_the_probe_printed_is_a_place() {
        assert_eq!(parse(&output(0, "")), Some(Place::Bare));
        assert_eq!(
            parse(&output(0, "/opt/homebrew/bin\n")),
            Some(Place::Folder("/opt/homebrew/bin".into()))
        );
        assert_eq!(parse(&output(1, "")), None);
        assert_eq!(parse(&output(0, "bin\n")), None);
    }

    #[test]
    fn a_located_line_puts_the_folder_first_and_a_typed_one_names_tmux() {
        assert_eq!(
            with_folder("/opt/homebrew/bin", "tmux -V").as_deref(),
            Some("PATH='/opt/homebrew/bin':\"$PATH\"; export PATH; tmux -V")
        );
        let place = Place::Folder("/opt/homebrew/bin".into());
        assert_eq!(
            typed(Some(&place), true, "tmux attach-session -t 'dev'"),
            "'/opt/homebrew/bin'/tmux attach-session -t 'dev'"
        );
        assert_eq!(typed(Some(&place), false, "tmux attach"), "tmux attach");
        assert_eq!(typed(None, true, "tmux attach"), "tmux attach");
    }
}
