//! Quick Select: what a person may want from the screen — a link, a path,
//! a commit hash, an address — each given letters to pick it by, as
//! WezTerm's Quick Select and Kitty's hints do. This is the part that reads
//! and rewrites frames; the view finds links and takes the keys.

use cordis_core::terminal::{Link, Style};
use cordis_core::{ScreenFrame, ScreenRow, StyledRun};

/// The letters labels are made of, the home row first.
const LETTERS: &str = "asdfghjklqwertyuiopzxcvbnm";

/// Something on screen to pick: its cells on one row, what it says, and
/// what opening it opens when it is a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hint {
    pub label: String,
    pub row: u16,
    pub start: u16,
    /// One past its last column on that row.
    pub end: u16,
    pub text: String,
    pub link: Option<Link>,
}

/// A row's characters, each with the column it starts at. A run's width is
/// uniform ([`StyledRun`]), so a character's columns are the run's share.
pub(crate) fn characters(row: &ScreenRow) -> Vec<(char, u16)> {
    let mut column = 0u32;
    let mut out = Vec::new();
    for run in &row.runs {
        let count = run.text.chars().count() as u32;
        let each = run.columns.checked_div(count).unwrap_or(0);
        for character in run.text.chars() {
            out.push((character, u16::try_from(column).unwrap_or(u16::MAX)));
            column += each;
        }
        if count == 0 {
            column += run.columns;
        }
    }
    out
}

/// Where words start on a row: what a link is looked for at.
pub(crate) fn word_starts(row: &ScreenRow) -> Vec<u16> {
    let characters = characters(row);
    let mut starts = Vec::new();
    let mut before = ' ';
    for (character, column) in characters {
        if !character.is_whitespace() && (before.is_whitespace() || "([{<'\"`=:".contains(before)) {
            starts.push(column);
        }
        before = character;
    }
    starts
}

/// Commit hashes (7 to 40 hex digits with a letter and a digit) and IPv4
/// addresses on a row, as `(start, end, text)` in columns.
pub(crate) fn tokens(row: &ScreenRow) -> Vec<(u16, u16, String)> {
    let characters = characters(row);
    let mut found = Vec::new();
    let mut at = 0;
    while at < characters.len() {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '.';
        if !word(characters[at].0) || (at > 0 && word(characters[at - 1].0)) {
            at += 1;
            continue;
        }
        let end =
            (at..characters.len()).find(|&i| !word(characters[i].0)).unwrap_or(characters.len());
        let text: String = characters[at..end].iter().map(|(c, _)| *c).collect();
        let text = text.trim_end_matches('.').to_owned();
        if is_hash(&text) || is_ipv4(&text) {
            let last = at + text.chars().count() - 1;
            let close =
                characters.get(last + 1).map_or(characters[last].1 + 1, |(_, column)| *column);
            found.push((characters[at].1, close, text));
        }
        at = end;
    }
    found
}

fn is_hash(text: &str) -> bool {
    (7..=40).contains(&text.len())
        && text.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        && text.chars().any(|c| c.is_ascii_digit())
        && text.chars().any(|c| c.is_ascii_alphabetic())
}

fn is_ipv4(text: &str) -> bool {
    text.parse::<std::net::Ipv4Addr>().is_ok()
}

/// `count` labels, none the start of another: one letter each while they
/// last, two letters each beyond.
pub(crate) fn labels(count: usize) -> Vec<String> {
    let letters: Vec<char> = LETTERS.chars().collect();
    if count <= letters.len() {
        return letters.iter().take(count).map(char::to_string).collect();
    }
    letters
        .iter()
        .flat_map(|first| letters.iter().map(move |second| format!("{first}{second}")))
        .take(count)
        .collect()
}

/// `frame` with each hint's label written over its first cells, inverted,
/// so it reads as a tag. A label that would split a wide character is left
/// where it falls short.
pub(crate) fn labelled(frame: &ScreenFrame, hints: &[Hint]) -> ScreenFrame {
    let mut frame = frame.clone();
    for hint in hints {
        if let Some(line) = frame.lines.get_mut(usize::from(hint.row)) {
            *line = written(line, hint.start, &hint.label);
        }
    }
    frame
}

/// `row` with `label` over the columns from `start`, one per letter.
fn written(row: &ScreenRow, start: u16, label: &str) -> ScreenRow {
    let mut cells: Vec<(String, u32, Style)> = Vec::new();
    for run in &row.runs {
        let count = run.text.chars().count() as u32;
        if count == 0 {
            continue;
        }
        let each = run.columns / count;
        for character in run.text.chars() {
            cells.push((character.to_string(), each, run.style));
        }
    }
    let mut column = 0u32;
    let mut letters = label.chars();
    let mut next = None;
    for cell in &mut cells {
        if column >= u32::from(start) && cell.1 == 1 {
            next = next.or_else(|| letters.next());
            if let Some(letter) = next.take() {
                cell.0 = letter.to_string();
                cell.2 = Style { inverse: !cell.2.inverse, bold: true, hidden: false, ..cell.2 };
            }
        }
        column += cell.1;
    }
    let mut runs: Vec<StyledRun> = Vec::new();
    for (text, columns, style) in cells {
        match runs.last_mut() {
            Some(last)
                if last.style == style
                    && last.columns / last.text.chars().count() as u32 == columns =>
            {
                last.text.push_str(&text);
                last.columns += columns;
            }
            _ => runs.push(StyledRun { text, columns, style, boundaries: Vec::new() }),
        }
    }
    ScreenRow { runs }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str) -> ScreenRow {
        ScreenRow {
            runs: vec![StyledRun {
                text: text.into(),
                columns: text.chars().count() as u32,
                style: Style::default(),
                boundaries: Vec::new(),
            }],
        }
    }

    fn text_of(row: &ScreenRow) -> String {
        row.runs.iter().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn hashes_and_addresses_are_found_where_they_are() {
        let line = row("commit 5838fc4 on 10.0.0.4, not deadbeef or 999");
        let found = tokens(&line);
        assert_eq!(found, [(7, 14, "5838fc4".to_owned()), (18, 26, "10.0.0.4".to_owned())]);
    }

    #[test]
    fn words_start_after_blanks_and_openers() {
        assert_eq!(word_starts(&row("ls (src/a.rs) x=http")), [0, 3, 4, 14, 16]);
    }

    #[test]
    fn labels_are_letters_and_then_pairs_none_a_prefix_of_another() {
        assert_eq!(labels(3), ["a", "s", "d"]);
        let many = labels(30);
        assert_eq!(many.len(), 30);
        assert!(many.iter().all(|label| label.len() == 2));
        for one in &many {
            assert!(!many.iter().any(|other| other != one && other.starts_with(one.as_str())));
        }
    }

    #[test]
    fn a_label_is_written_over_its_hint_and_nothing_else() {
        let line = row("see 5838fc4 here");
        let written = written(&line, 4, "as");
        assert_eq!(text_of(&written), "see as38fc4 here");
        let columns: u32 = written.runs.iter().map(|run| run.columns).sum();
        assert_eq!(columns, 16);
        assert!(written.runs.iter().any(|run| run.text == "as" && run.style.inverse));
    }
}
