//! The shells offered for local Windows terminals.

use cordis_core::local_shell::Command;

pub const PICKER: &str = "local-shell";

const CMD_DIRECTORY: &str = r"$e]9;9;$P$e\";
const CMD_PROMPT_START: &str = r"$e]133;D$e\$e]133;P$e\$e]9;9;$P$e\";
// These shells do not send a separate output marker. Input ends at EOL.
const CMD_PROMPT_END: &str = r"$e]133;I$e\";
const POWERSHELL_PROMPT: &str = r"
$global:CordisOriginalPrompt = ${function:prompt}
$global:CordisPromptStart = ([string][char]27) + ']133;D' + [char]7 + [char]27 + ']133;P' + [char]7
function global:prompt {
    # Mark the prompt before it writes, in the same expression so $? is preserved.
    $cordisPrompt = ([Console]::Write($global:CordisPromptStart), (& $global:CordisOriginalPrompt))[1]
    $cordisOsc = ([string][char]27) + ']'
    $cordisEnd = [string][char]7
    $cordisDirectory = $ExecutionContext.SessionState.Path.CurrentFileSystemLocation.ProviderPath
    [Console]::Write($cordisOsc + '9;9;' + $cordisDirectory + $cordisEnd)
    if ($null -eq $cordisPrompt) { $cordisPrompt = 'PS> ' }
    [string]$cordisPrompt + $cordisOsc + '133;I' + $cordisEnd
}
";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LocalShell {
    #[default]
    Automatic,
    PowerShell,
    WindowsPowerShell,
    CommandPrompt,
}

impl LocalShell {
    pub const ALL: [Self; 4] =
        [Self::Automatic, Self::PowerShell, Self::WindowsPowerShell, Self::CommandPrompt];

    pub fn parse(value: &str) -> Self {
        Self::ALL.into_iter().find(|shell| shell.stored() == value).unwrap_or_default()
    }

    pub fn stored(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::PowerShell => "pwsh",
            Self::WindowsPowerShell => "powershell",
            Self::CommandPrompt => "cmd",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::PowerShell => "PowerShell 7",
            Self::WindowsPowerShell => "Windows PowerShell",
            Self::CommandPrompt => "Command Prompt",
        }
    }

    pub fn available(self) -> bool {
        self.resolve().is_some()
    }

    pub fn command(self) -> Command {
        integrate(self.resolve().unwrap_or_else(Command::login_shell))
    }

    fn resolve(self) -> Option<Command> {
        let (program, system_path) = match self {
            Self::Automatic => return Some(Command::login_shell()),
            Self::PowerShell => ("pwsh.exe", None),
            Self::WindowsPowerShell => {
                ("powershell.exe", Some(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
            }
            Self::CommandPrompt => ("cmd.exe", Some(r"System32\cmd.exe")),
        };
        let command = Command::shell(program);
        let name = command.program_name().rsplit(['/', '\\']).next()?;
        if name.eq_ignore_ascii_case(program) {
            return Some(command);
        }
        let path = std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join(system_path?);
        path.is_file().then(|| Command::shell(path.to_string_lossy()))
    }
}

fn cmd_prompt(prompt: &str) -> String {
    // A shell launched from inside Cordis can inherit the same marking.
    let prompt = prompt
        .strip_prefix(CMD_PROMPT_START)
        .and_then(|prompt| prompt.strip_suffix(CMD_PROMPT_END))
        .or_else(|| prompt.strip_prefix(CMD_DIRECTORY))
        .unwrap_or(prompt);
    format!("{CMD_PROMPT_START}{prompt}{CMD_PROMPT_END}")
}

fn integrate(command: Command) -> Command {
    let name = command.program_name().rsplit(['/', '\\']).next().unwrap_or_default();
    match name.to_ascii_lowercase().as_str() {
        "cmd" | "cmd.exe" => {
            let prompt = std::env::var("PROMPT").ok().filter(|prompt| !prompt.is_empty());
            command.env("PROMPT", cmd_prompt(prompt.as_deref().unwrap_or("$P$G")))
        }
        "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe" => {
            // PowerShell loads the normal profile before executing this command.
            command.arg("-NoExit").arg("-Command").arg(POWERSHELL_PROMPT)
        }
        _ => command,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use cordis_core::terminal::{Input, Key, Notice, ScreenSize};
    use cordis_core::{Local, TerminalSession};

    use super::*;

    async fn reported(session: &TerminalSession, path: &Path) -> bool {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if session.working_directory().is_some_and(|cwd| Path::new(&cwd) == path) {
                    return true;
                }
                if !session.changed().await {
                    return false;
                }
            }
        })
        .await
        .unwrap_or(false)
    }

    #[tokio::test]
    async fn conpty_shells_report_their_directory_after_cd() {
        let parent = std::env::current_exe().unwrap();
        let start = parent.parent().unwrap().join(uuid::Uuid::new_v4().simple().to_string());
        let next = start.join("目录 with spaces");
        std::fs::create_dir(&start).unwrap();
        std::fs::create_dir(&next).unwrap();
        let mut results = Vec::new();
        for shell in
            [LocalShell::CommandPrompt, LocalShell::WindowsPowerShell, LocalShell::PowerShell]
        {
            let Some(command) = shell.resolve() else { continue };
            let (command, cd) = match shell {
                LocalShell::CommandPrompt => (command.arg("/D"), r#"cd "目录 with spaces""#),
                _ => (
                    command.arg("-NoProfile").env("APPDATA", start.to_string_lossy()),
                    "Set-Location -LiteralPath '目录 with spaces'",
                ),
            };
            let session =
                Local::running(integrate(command)).directory(&start).open().await.unwrap();
            let initial = reported(&session, &start).await;
            if initial {
                session.send(&Input::Paste(cd.into())).unwrap();
                session.send(&Input::key(Key::Enter)).unwrap();
            }
            let changed = initial && reported(&session, &next).await;
            let last = session.working_directory();
            let screen = session.screen().text();
            session.close().await.unwrap();
            results.push((shell, initial, changed, last, screen));
        }
        // A terminated Windows process can still hold its working directory
        // briefly after the session pump has closed.
        const SHARING_VIOLATION: i32 = 32;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match std::fs::remove_dir_all(&start) {
                    Ok(()) => break,
                    Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    Err(error) => panic!("could not remove the test directories: {error}"),
                }
            }
        })
        .await
        .expect("the shells released the test directories");
        assert!(!results.is_empty(), "at least one supported Windows shell");
        for (shell, initial, changed, last, screen) in results {
            assert!(initial && changed, "{shell:?}: initial={initial}, last={last:?}\n{screen}");
            assert_eq!(
                crate::labels::directory_name(last.as_deref(), start.to_str()).as_deref(),
                Some("目录 with spaces"),
                "{shell:?}",
            );
        }
    }

    #[test]
    fn command_prompt_integration_preserves_inherited_prompt_text() {
        let custom = "Cordis test $P$G";
        assert_eq!(cmd_prompt(custom), format!("{CMD_PROMPT_START}{custom}{CMD_PROMPT_END}"));
        assert_eq!(cmd_prompt(&cmd_prompt(custom)), cmd_prompt(custom));
        assert_eq!(cmd_prompt(&format!("{CMD_DIRECTORY}{custom}")), cmd_prompt(custom));
    }

    #[tokio::test]
    async fn conpty_shells_mark_prompts_and_report_command_completion() {
        for shell in
            [LocalShell::CommandPrompt, LocalShell::WindowsPowerShell, LocalShell::PowerShell]
        {
            let Some(command) = shell.resolve() else { continue };
            const CUSTOM: &str = "cordis-demo>";
            let (command, input) = match shell {
                LocalShell::CommandPrompt => (
                    command.arg("/D").env("PROMPT", cmd_prompt("cordis-demo$G$S")),
                    r"ping.exe -n 3 127.0.0.1 >nul & echo cordis^_command^_output",
                ),
                _ => (
                    command.arg("-NoProfile").arg("-NoExit").arg("-Command").arg(format!(
                        "if (Get-Command Set-PSReadLineOption -ErrorAction Ignore) {{ Set-PSReadLineOption -HistorySaveStyle SaveNothing }}\nfunction global:prompt {{ Write-Host 'cordis-demo' -ForegroundColor Cyan -NoNewline; '> ' }}\n{POWERSHELL_PROMPT}"
                    )),
                    "Start-Sleep -Milliseconds 1500; 'cordis_' + 'command_output'",
                ),
            };
            let session =
                Local::running(command).size(ScreenSize::new(120, 25)).open().await.unwrap();
            let ready = tokio::time::timeout(Duration::from_secs(8), async {
                while !session.screen().text().contains(CUSTOM) {
                    if !session.changed().await {
                        return false;
                    }
                }
                true
            })
            .await
            .unwrap_or(false);
            let (started_clean, finished) = if ready {
                let started_clean = session.take_notices().is_empty();
                session.send(&Input::Paste(input.into())).unwrap();
                session.send(&Input::key(Key::Enter)).unwrap();
                let finished = tokio::time::timeout(Duration::from_secs(8), async {
                    loop {
                        if let Some(duration) =
                            session.take_notices().into_iter().find_map(|notice| match notice {
                                Notice::Finished(duration) => Some(duration),
                                _ => None,
                            })
                        {
                            break Some(duration);
                        }
                        if !session.changed().await {
                            break None;
                        }
                    }
                })
                .await
                .ok()
                .flatten();
                (started_clean, finished)
            } else {
                (false, None)
            };
            let snapshot = session.screen().text();
            let output = session.last_output();
            let jumped = session.jump_to_prompt(true);
            session.close().await.unwrap();
            assert!(ready && started_clean && jumped, "{shell:?}: {snapshot}");
            assert!(
                finished.is_some_and(|time| time >= Duration::from_secs(1)),
                "{shell:?}: {finished:?}\n{snapshot}"
            );
            assert_eq!(output.as_deref(), Some("cordis_command_output"), "{shell:?}: {snapshot}");
        }
    }
}
