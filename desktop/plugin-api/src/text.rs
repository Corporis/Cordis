//! Names from the far side, made fit to show and to keep.
//!
//! A name a server or a process table gives is data (spec §18). It may hold
//! escape sequences, line breaks and direction overrides that make `fdp.exe`
//! read as `exe.pdf`; shown as-is it can lie, and used as-is as a local name
//! it can be a path.

/// What a control character is drawn as.
const REPLACEMENT: char = '\u{FFFD}';
/// What showing a file in the platform's file manager is called.
pub const SHOW_IN_FILE_MANAGER: &str =
    if cfg!(windows) { "Show in File Explorer" } else { "Show in Finder" };
/// The name kept when nothing of the far side's is left to keep.
pub const FALLBACK_FILE_NAME: &str = "file";

/// U+200E/F marks, U+202A–E embeddings and overrides, U+2066–9 isolates.
pub fn is_direction_control(character: char) -> bool {
    matches!(character, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A name fit to show a person (`Names.display`): direction controls are
/// dropped, and a control character becomes a visible replacement.
pub fn display(name: &str) -> String {
    name.chars()
        .filter(|character| !is_direction_control(*character))
        .map(|character| if character.is_control() { REPLACEMENT } else { character })
        .collect()
}

/// A name fit to be one file name on this machine (`Names.local`): shown
/// as `display` shows it, with every separator a system reads in a name
/// replaced, and never empty, `.` or `..`.
pub fn file_name(name: &str) -> String {
    let cleaned: String = display(name)
        .chars()
        .map(|character| {
            if matches!(character, '/' | '\\' | ':')
                || cfg!(windows) && matches!(character, '<' | '>' | '"' | '|' | '?' | '*')
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    #[cfg(windows)]
    let cleaned = {
        let trimmed = cleaned.trim_end_matches([' ', '.']);
        if windows_device_name(trimmed) { format!("_{trimmed}") } else { trimmed.to_owned() }
    };
    if matches!(cleaned.as_str(), "" | "." | "..") {
        FALLBACK_FILE_NAME.to_owned()
    } else {
        cleaned
    }
}

/// Whether Windows interprets a file name as a DOS device alias.
#[cfg(windows)]
pub fn windows_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || numbered.is_some_and(|number| {
            matches!(
                number,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

/// `text` as one word to a POSIX shell (`Names.shellQuoted`): bare when
/// nothing in it is special, single-quoted otherwise.
pub fn shell_quoted(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "/._-+,:@%".contains(character));
    if plain { text.to_owned() } else { format!("'{}'", text.replace('\'', r"'\''")) }
}

/// `paths` as words to a POSIX shell, a space between them and after the
/// last: what a terminal is given for paths dropped on it, or inserted at
/// its prompt. Empty when there are none.
pub fn shell_words<S: AsRef<str>>(paths: &[S]) -> String {
    paths.iter().map(|path| shell_quoted(path.as_ref()) + " ").collect()
}

/// A size the way a file size is shown on a Mac: decimal units, one place
/// under ten (`512 bytes`, `1.5 MB`, `52 MB`).
pub fn byte_count(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    let shown = if value < 9.95 { format!("{value:.1}") } else { format!("{value:.0}") };
    format!("{} {}", shown.trim_end_matches(".0"), UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_for_the_shell_is_bare_only_when_nothing_in_it_is_special() {
        assert_eq!(shell_quoted("/srv/a-b_c.txt"), "/srv/a-b_c.txt");
        assert_eq!(shell_quoted("/srv/my file"), "'/srv/my file'");
        assert_eq!(shell_quoted("it's"), r"'it'\''s'");
        assert_eq!(shell_quoted("$(rm -rf /)"), "'$(rm -rf /)'");
        assert_eq!(shell_quoted(""), "''");
    }

    #[test]
    fn paths_become_words_with_a_space_after_each() {
        assert_eq!(shell_words(&["/srv/a", "/srv/b c"]), "/srv/a '/srv/b c' ");
        assert_eq!(shell_words(&["it's $(id)".to_owned()]), r"'it'\''s $(id)' ");
        assert_eq!(shell_words::<&str>(&[]), "");
    }

    #[test]
    fn a_size_reads_in_decimal_units() {
        assert_eq!(byte_count(512), "512 bytes");
        assert_eq!(byte_count(1_000), "1 KB");
        assert_eq!(byte_count(1_500_000), "1.5 MB");
        assert_eq!(byte_count(52_400_000), "52 MB");
        assert_eq!(byte_count(999_999_999), "1 GB");
        assert_eq!(byte_count(u64::MAX), "18447 PB");
    }

    #[test]
    fn direction_controls_are_the_marks_embeddings_overrides_and_isolates() {
        for character in ['\u{200E}', '\u{200F}', '\u{202A}', '\u{202E}', '\u{2066}', '\u{2069}'] {
            assert!(is_direction_control(character), "{:?}", character);
        }
        for character in ['a', '\u{200D}', '\u{2029}', '\u{2070}', '\u{FFFD}'] {
            assert!(!is_direction_control(character), "{:?}", character);
        }
    }

    #[test]
    fn a_shown_name_cannot_reorder_or_control_what_is_drawn() {
        assert_eq!(display("fdp\u{202E}exe.pdf"), "fdpexe.pdf");
        assert_eq!(display("a\u{2066}b\u{2069}\u{200F}c"), "abc");
        assert_eq!(display("line\nbreak\u{1b}[31m"), "line\u{FFFD}break\u{FFFD}[31m");
        assert_eq!(display("plain.txt"), "plain.txt");
    }

    #[test]
    fn a_kept_name_is_one_component_and_never_a_path() {
        assert_eq!(file_name("invoice\u{202E}fdp.exe"), "invoicefdp.exe");
        assert_eq!(file_name("../etc/passwd"), ".._etc_passwd");
        assert_eq!(file_name("a\\b:c"), "a_b_c");
        assert_eq!(file_name("line\nbreak"), "line\u{FFFD}break");
        assert_eq!(file_name(".env"), ".env");
        for gone in ["", ".", "..", "\u{202E}"] {
            assert_eq!(file_name(gone), FALLBACK_FILE_NAME);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_download_names_avoid_devices_and_invalid_characters() {
        assert_eq!(file_name("Aux.txt"), "_Aux.txt");
        assert_eq!(file_name("COM¹ .txt"), "_COM¹ .txt");
        assert_eq!(file_name("old | name?.txt. "), "old _ name_.txt");
    }
}
