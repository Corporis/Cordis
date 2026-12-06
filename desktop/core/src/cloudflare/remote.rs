//! What runs on the far machine to keep a tunnel's connector there, as the
//! commands a lease executes and the progress it reports back.
//!
//! The order a setup goes in: [`PREPARE`] makes the private folders and says
//! where home is; the script and the token file are copied there over SFTP
//! into a folder only this account can enter, so the token is never on a
//! command line; [`start`] runs the script detached; [`status`] is read
//! until it says running or failed.

/// The script, run as the person with no root (`install-tunnel.sh`).
pub const SCRIPT: &str = include_str!("install-tunnel.sh");

/// Makes the folders, closed to other accounts, and prints `$HOME`.
pub const PREPARE: &str = "umask 077 && mkdir -p \"$HOME/.config/cordis\" \"$HOME/.local/share/cordis\" \"$HOME/.local/state/cordis\" && chmod 700 \"$HOME/.config/cordis\" && printf '%s' \"$HOME\"";

/// Where things go under a home directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub script: String,
    pub token: String,
    pub status: String,
}

impl Paths {
    /// `None` for a home that is not an absolute path a shell can be given
    /// safely: what came back is remote data, and is checked as such.
    pub fn under(home: &str) -> Option<Self> {
        let home = home.trim_end_matches('/');
        let safe =
            home.starts_with('/') && !home.contains(['\'', '\n', '\r', '\0']) && home.len() < 1024;
        safe.then(|| Self {
            script: format!("{home}/.local/share/cordis/install-tunnel.sh"),
            token: format!("{home}/.config/cordis/tunnel.env"),
            status: format!("{home}/.local/state/cordis/install.status"),
        })
    }
}

/// The token file's contents. `None` for a token with anything in it a
/// token does not have — a line break would be a second setting.
pub fn token_file(token: &str) -> Option<String> {
    let plain = !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '=' | '+' | '/' | '.'));
    plain.then(|| format!("TUNNEL_TOKEN={token}\n"))
}

/// Runs the script detached: a lease's command is given seconds, a download
/// takes longer. What it prints goes nowhere; progress is in the status file.
pub fn start(paths: &Paths) -> String {
    format!(
        "chmod 600 '{token}' && nohup sh '{script}' >/dev/null 2>&1 </dev/null & printf started",
        token = paths.token,
        script = paths.script,
    )
}

pub fn status(paths: &Paths) -> String {
    format!("cat '{}' 2>/dev/null; true", paths.status)
}

/// Stops the connector and takes everything the script put there away.
pub fn uninstall(paths: &Paths) -> String {
    format!(
        "sh '{}' uninstall >/dev/null 2>&1; cat '{}' 2>/dev/null; true",
        paths.script, paths.status
    )
}

/// Where a setup on the far machine has got to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// Nothing written yet: the script has not started.
    Waiting,
    Downloading,
    Starting,
    /// Kept running by systemd or cron. `lingers` is false when systemd
    /// will stop it as the last login ends.
    Running {
        supervisor: String,
        lingers: bool,
    },
    Failed(String),
    Removing,
    Removed,
}

impl Progress {
    pub fn parse(text: &str) -> Self {
        let line = text.lines().last().unwrap_or_default().trim();
        let (step, detail) = line.split_once(' ').unwrap_or((line, ""));
        match step {
            "" => Self::Waiting,
            "downloading" => Self::Downloading,
            "starting" => Self::Starting,
            "running" => Self::Running {
                supervisor: detail.trim_end_matches("-no-linger").to_owned(),
                lingers: !detail.ends_with("-no-linger"),
            },
            "failed" => Self::Failed(detail.to_owned()),
            "removing" => Self::Removing,
            "removed" => Self::Removed,
            other => Self::Failed(format!("unknown {other}")),
        }
    }

    /// Done, one way or the other.
    pub fn settled(&self) -> bool {
        matches!(self, Self::Running { .. } | Self::Failed(_) | Self::Removed)
    }

    /// For the host page, while it is under way.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Waiting => "Starting…",
            Self::Downloading => "Downloading the connector…",
            Self::Starting => "Starting the connector…",
            Self::Running { .. } => "Running",
            Self::Failed(_) => "Failed",
            Self::Removing => "Removing…",
            Self::Removed => "Removed",
        }
    }
}

/// A failure's reason, in words. The script reports a word, never text a
/// far machine made up: what is shown is ours.
pub fn reason(code: &str) -> String {
    let (word, rest) = code.split_once(' ').unwrap_or((code, ""));
    match word {
        "no-token" => "The tunnel token did not arrive on the host.".into(),
        "unsupported-system" => format!("The host runs {rest}; the connector is set up on Linux."),
        "unsupported-arch" => format!("No connector is published for {rest}."),
        "no-github" => "The host could not reach GitHub to download the connector.".into(),
        "no-release" | "no-checksum" => "The connector's release could not be read.".into(),
        "download" => "The connector could not be downloaded.".into(),
        "no-sha256" => "The host has no way to check the download (sha256sum).".into(),
        "checksum" => "The download did not match its published checksum.".into(),
        "systemd" => "systemd would not start the connector.".into(),
        "no-supervisor" => {
            "The host has neither systemd nor cron to keep the connector running.".into()
        }
        "cron" => "cron would not take the connector.".into(),
        _ => "The setup stopped unexpectedly.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_is_posix_sh_that_reads_its_token_from_the_file() {
        assert!(SCRIPT.starts_with("#!/bin/sh\n"));
        assert!(SCRIPT.contains("EnvironmentFile=%h/.config/cordis/tunnel.env"));
        assert!(!SCRIPT.contains("--token "), "the token is never an argument");
    }

    #[test]
    fn paths_are_built_only_from_a_home_a_shell_can_be_given() {
        let paths = Paths::under("/home/ada/").unwrap();
        assert_eq!(paths.token, "/home/ada/.config/cordis/tunnel.env");
        assert!(
            start(&paths).contains("nohup sh '/home/ada/.local/share/cordis/install-tunnel.sh'")
        );
        for bad in ["relative/home", "/home/o'brien", "/home/a\nb", ""] {
            assert!(Paths::under(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_token_is_one_line_of_token_characters() {
        assert_eq!(token_file("eyJhIjoiYiJ9").as_deref(), Some("TUNNEL_TOKEN=eyJhIjoiYiJ9\n"));
        assert!(token_file("abc\nEVIL=1").is_none());
        assert!(token_file("").is_none());
    }

    #[test]
    fn progress_is_the_last_line_the_script_wrote() {
        assert_eq!(Progress::parse(""), Progress::Waiting);
        assert_eq!(Progress::parse("downloading\n"), Progress::Downloading);
        assert_eq!(
            Progress::parse("running systemd-no-linger"),
            Progress::Running { supervisor: "systemd".into(), lingers: false }
        );
        assert_eq!(
            Progress::parse("running cron"),
            Progress::Running { supervisor: "cron".into(), lingers: true }
        );
        assert_eq!(Progress::parse("failed checksum"), Progress::Failed("checksum".into()));
        assert!(Progress::parse("failed download").settled());
        assert!(!Progress::parse("starting").settled());
        assert_eq!(reason("unsupported-arch riscv64"), "No connector is published for riscv64.");
        assert_eq!(reason("<script>"), "The setup stopped unexpectedly.");
    }
}
