//! The system WSL launcher, always pinned to a named distribution.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::Command;

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WslDistribution(String);

impl WslDistribution {
    pub fn new(name: String) -> Option<Self> {
        (windows_component(&name) && !name.starts_with('-') && !name.ends_with([' ', '.']))
            .then_some(Self(name))
    }

    pub fn name(&self) -> &str {
        &self.0
    }

    /// Lists registered distributions without starting any of them.
    pub async fn discover() -> Vec<Self> {
        let command = wsl().arg("--list").arg("--quiet");
        match tokio::time::timeout(DISCOVERY_TIMEOUT, command.capture(64 * 1024)).await {
            Ok(Ok(output)) if output.succeeded() => decode_list(&output.stdout),
            _ => Vec::new(),
        }
    }

    pub fn shell(&self, directory: Option<&str>) -> Command {
        self.command(directory)
    }

    pub fn execute(&self, script: &str, directory: Option<&str>) -> Command {
        self.command(directory).arg("--exec").arg("sh").arg("-c").arg(script)
    }

    /// A Windows path on this distribution's file share.
    pub fn file_path(&self, linux_path: &str) -> Option<PathBuf> {
        let linux_path = linux_path.strip_prefix('/')?;
        let mut path = PathBuf::from(format!(r"\\wsl.localhost\{}\", self.0));
        for name in linux_path.split('/').filter(|part| !part.is_empty()) {
            if name == "." {
                continue;
            }
            if !windows_component(name) || name.ends_with([' ', '.']) {
                return None;
            }
            path.push(name);
        }
        Some(path)
    }

    fn command(&self, directory: Option<&str>) -> Command {
        wsl()
            .arg("--distribution")
            .arg(self.name())
            .arg("--cd")
            .arg(directory.filter(|path| path.starts_with('/')).unwrap_or("~"))
    }
}

fn wsl() -> Command {
    let system = std::env::var_os("SystemRoot")
        .filter(|root| Path::new(root).is_absolute())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    Command::new(system.join("System32").join("wsl.exe").to_string_lossy())
}

fn windows_component(value: &str) -> bool {
    !value.is_empty()
        && !value.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !value.chars().any(char::is_control)
}

fn decode_list(bytes: &[u8]) -> Vec<WslDistribution> {
    // wsl.exe emits UTF-16LE on a pipe. It can also emit UTF-8 when its
    // environment requests it.
    let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.contains(&0) {
        let bytes = bytes.strip_prefix(&[0xff, 0xfe]).unwrap_or(bytes);
        let units = bytes.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes);
        String::from_utf16_lossy(&units.collect::<Vec<_>>())
    } else {
        String::from_utf8_lossy(bytes).trim_start_matches('\u{feff}').to_owned()
    };
    let mut distributions: Vec<WslDistribution> = Vec::new();
    for name in text.lines().map(str::trim) {
        if !distributions.iter().any(|entry| entry.name().eq_ignore_ascii_case(name))
            && let Some(distribution) = WslDistribution::new(name.to_owned())
        {
            distributions.push(distribution);
        }
    }
    distributions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_launcher_list_and_keeps_names_as_single_arguments() {
        let utf16 = "Ubuntu\r\nBuild Linux\r\n日本語\r\nubuntu\r\nbad\\name\r\n".encode_utf16();
        let output: Vec<u8> = utf16.flat_map(u16::to_le_bytes).collect();
        let choices = decode_list(&output);
        assert_eq!(
            choices.iter().map(WslDistribution::name).collect::<Vec<_>>(),
            ["Ubuntu", "Build Linux", "日本語"]
        );
        let command = choices[1].execute("printf '%s' \"$HOME\"", Some("/home/me/my project"));
        let (_, args, _, _) = command.parts();
        assert_eq!(
            args,
            [
                "--distribution",
                "Build Linux",
                "--cd",
                "/home/me/my project",
                "--exec",
                "sh",
                "-c",
                "printf '%s' \"$HOME\""
            ]
        );
    }

    #[test]
    fn the_files_share_cannot_look_up_another_distribution() {
        let distro = &decode_list(b"Ubuntu")[0];
        assert_eq!(
            distro.file_path("/home/me").unwrap(),
            Path::new(r"\\wsl.localhost\Ubuntu\home\me")
        );
        assert!(distro.file_path("/../../outside").is_none());
        assert!(distro.file_path(r"/home/C:\Windows").is_none());
        assert!(distro.file_path("relative").is_none());
        assert!(distro.file_path("/").unwrap().parent().is_none());
    }
}
