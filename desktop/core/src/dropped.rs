//! Files dropped on a terminal from outside it.
//!
//! On this machine a terminal types their paths, as every terminal does and
//! as a local shell needs: each one a word (`cordis_plugin::text`), and no
//! Return. Anywhere else a path here means nothing there.

use std::path::Path;

use cordis_plugin::text::shell_words;

/// What a local shell is given for `paths`: each one as one word, a space
/// between them and after the last. `None` when there is nothing to type.
pub fn typed(paths: &[&Path]) -> Option<String> {
    let texts: Vec<String> = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
    Some(words(&texts, true)).filter(|text| !text.is_empty())
}

/// Formats paths for the shell selected by the local host, or for a remote shell.
pub fn words(paths: &[String], local: bool) -> String {
    #[cfg(windows)]
    if local {
        let shell = cordis_core::local_shell::Command::login_shell();
        return windows_words(paths, shell.program_name());
    }
    let _ = local;
    shell_words(paths)
}

/// Formats paths for the shell that the terminal started with.
pub fn words_for_session(paths: &[String], session: &cordis_core::TerminalSession) -> String {
    #[cfg(windows)]
    if let Some(program) = session.local_program() {
        return windows_words(paths, program);
    }
    words(paths, session.local_process_id().is_some())
}

#[cfg(windows)]
fn windows_words(paths: &[String], program: &str) -> String {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let cmd = name.eq_ignore_ascii_case("cmd.exe") || name.eq_ignore_ascii_case("cmd");
    paths
        .iter()
        .map(|path| {
            let path = match path.as_bytes() {
                [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &path[1..],
                _ => path,
            };
            let path = path.replace('/', "\\");
            if cmd {
                format!("\"{path}\" ")
            } else {
                let mut quoted = String::from("'");
                for character in path.chars() {
                    if matches!(character, '\'' | '‘' | '’' | '‚' | '‛') {
                        quoted.push(character);
                    }
                    quoted.push(character);
                }
                quoted.push_str("' ");
                quoted
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_paths_are_typed_as_words_with_a_space_after() {
        let paths = [Path::new("/tmp/a"), Path::new("/tmp/b c"), Path::new("/tmp/it's")];
        assert_eq!(
            words(&paths.map(|path| path.to_string_lossy().into_owned()), false),
            r"/tmp/a '/tmp/b c' '/tmp/it'\''s' "
        );
        assert_eq!(typed(&[]), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_use_the_terminal_programs_quoting() {
        let paths = ["/C:/a b/it's.txt".into(), "C:/a/it’s.txt".into()];
        assert_eq!(
            windows_words(&paths, r"C:\Windows\System32\CMD.EXE"),
            r#""C:\a b\it's.txt" "C:\a\it’s.txt" "#
        );
        assert_eq!(windows_words(&paths, "pwsh.exe"), r"'C:\a b\it''s.txt' 'C:\a\it’’s.txt' ");
    }
}
