//! Finds destinations in terminal text. Grid reconstruction is in `grid`.
//! Existence and opening belong to the consumer that owns the connection.

mod grid;

use std::ops::Range;

pub(crate) use grid::{at, directories_near};

/// Where a link is drawn: one span per screen row it occupies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkSpan {
    /// A viewport row, as [`crate::Position::row`].
    pub row: u16,
    /// The first column, inclusive.
    pub start: u16,
    /// One past the last column.
    pub end: u16,
}

/// What a link points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// The URI a program attached with `OSC 8`, exactly as it sent it.
    Hyperlink(String),
    /// A web address or file URI in the text.
    Url(String),
    /// Text shaped like a path, relative or absolute, with the line and
    /// column it carried (`src/main.rs:12:5`) kept apart.
    Path { path: String, line: Option<u32>, column: Option<u32> },
}

/// Something on screen that names a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// What is drawn there, as a person would read it.
    pub text: String,
    pub target: LinkTarget,
    pub spans: Vec<LinkSpan>,
}

struct Token {
    range: Range<usize>,
    quote: Option<char>,
}

/// Lexical candidates, including fragments that only make sense after a join.
/// Positions are byte offsets into the reconstructed text, before unescaping.
fn tokens(text: &str) -> impl Iterator<Item = Token> {
    let mut start = 0;
    std::iter::from_fn(move || {
        while start < text.len() {
            let rest = &text[start..];
            let first = rest.chars().next()?;
            if matches!(first, '\'' | '"' | '`')
                && let Some(end) = quoted_end(rest, first)
                && classify(&rest[1..end], Some(first)).is_some()
            {
                let token = Token { range: start + 1..start + end, quote: Some(first) };
                start += end + 1;
                return Some(token);
            }
            if separator(first) {
                start += first.len_utf8();
                continue;
            }
            if let Some(option) = rest.strip_prefix("--") {
                let name =
                    option.bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'-').count();
                if name != 0 && option.as_bytes().get(name) == Some(&b'=') {
                    start += 3 + name;
                    continue;
                }
            }
            let url = url_prefix(rest.trim_start_matches('@')).is_some();
            let len = word_end(rest, url);
            if len == 0 {
                start += first.len_utf8();
                continue;
            }
            let token = Token { range: start..start + len, quote: None };
            start += len;
            return Some(token);
        }
        None
    })
}

fn quoted_end(text: &str, quote: char) -> Option<usize> {
    let mut chars = text[1..].char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if c == quote {
            return Some(index + 1);
        }
        if c == '\\' {
            chars.next_if(|(_, next)| escapes(*next, Some(quote)));
        }
    }
    None
}

fn word_end(text: &str, url: bool) -> usize {
    let mut chars = text.char_indices().peekable();
    let (mut parentheses, mut brackets) = (0usize, 0usize);
    while let Some((index, c)) = chars.next() {
        if c == '\\' && !url && chars.next_if(|(_, next)| escapes(*next, None)).is_some() {
            continue;
        }
        if url {
            match c {
                '(' => parentheses += 1,
                ')' if parentheses > 0 => parentheses -= 1,
                '[' => brackets += 1,
                ']' if brackets > 0 => brackets -= 1,
                ',' | ';' | '*' => {}
                _ if separator(c) => return index,
                _ => {}
            }
        } else if separator(c) {
            return index;
        }
    }
    text.len()
}

fn separator(c: char) -> bool {
    c.is_whitespace()
        || invisible(c)
        || matches!(
            c,
            '"' | '\''
                | '`'
                | '<'
                | '>'
                | '|'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | ','
                | ';'
                | '*'
                | '（'
                | '）'
                | '［'
                | '］'
                | '｛'
                | '｝'
                | '＜'
                | '＞'
                | '＂'
                | '＇'
                | '，'
                | '；'
                | '｜'
                | '【'
                | '】'
                | '「'
                | '」'
                | '『'
                | '』'
                | '《'
                | '》'
                | '〈'
                | '〉'
                | '〔'
                | '〕'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '。'
                | '、'
                | '：'
                | '！'
                | '？'
                | '─'..='╿'
        )
}

fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn escapes(c: char, quote: Option<char>) -> bool {
    match quote {
        None => !invisible(c) && (separator(c) || matches!(c, '\\' | '$' | '&' | '!' | '?' | '#')),
        Some('"') => matches!(c, '"' | '\\' | '$' | '`'),
        _ => false,
    }
}

fn escaped_break(text: &str) -> bool {
    text.bytes().rev().take_while(|byte| *byte == b'\\').count() % 2 == 1
}

/// Returns the trimmed display range and the destination. File locations use
/// `:line[:column]`. URL ports and numeric query values are kept in the URL.
fn classify(raw: &str, quote: Option<char>) -> Option<(Range<usize>, LinkTarget)> {
    let quoted = quote.is_some();
    let mut text = if quoted { raw } else { raw.trim_start_matches('@') };
    let start = raw.len() - text.len();
    if !quoted {
        while let Some(end) = text.strip_suffix(['.', ':', '!', '?', ',', ';']) {
            if escaped_break(end) || matches!(text.rsplit_once('/'), Some((_, "." | ".."))) {
                break;
            }
            text = end;
        }
    }
    let display = start..start + text.len();
    if let Some(prefix) = url_prefix(text) {
        let target = url_target(text, prefix)?;
        return Some((display, target));
    }
    if text.contains("://") {
        return None;
    }
    let (name, line, column) = if quoted { (text, None, None) } else { file_location(text) };
    let path = path_text(name, quote)?;
    looks_like_path(&path).then_some((display, LinkTarget::Path { path, line, column }))
}

fn file_location(text: &str) -> (&str, Option<u32>, Option<u32>) {
    let Some((name, last)) = location(text) else { return (text, None, None) };
    match location(name) {
        Some((name, line)) => (name, Some(line), Some(last)),
        None => (name, Some(last), None),
    }
}

fn location(text: &str) -> Option<(&str, u32)> {
    let (path, number) = text.rsplit_once(':')?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((path, number.parse().ok()?))
}

fn path_text(raw: &str, quote: Option<char>) -> Option<String> {
    let mut chars = raw.chars().peekable();
    let mut path = String::with_capacity(raw.len());
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(next) = chars.next_if(|next| escapes(*next, quote))
        {
            path.push(next);
        } else if invisible(c) || (quote.is_none() && !path_char(c)) {
            return None;
        } else {
            path.push(c);
        }
    }
    Some(path)
}

fn path_char(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || "/._-~+@%=#$&".contains(c)
    } else {
        !separator(c)
    }
}

fn looks_like_path(text: &str) -> bool {
    if matches!(text, "/" | "." | ".." | "~" | "") {
        return false;
    }
    if let Some((first, _)) = text.split_once('/') {
        // A quoted sentence containing an absolute path is still prose.
        return !first.ends_with(char::is_whitespace) && !first.starts_with(char::is_whitespace);
    }
    let name = text.trim_start_matches('.');
    if name != text && !name.is_empty() && name.chars().any(char::is_alphabetic) {
        return true;
    }
    named_file(name)
}

fn named_file(text: &str) -> bool {
    matches!(
        text,
        "Makefile"
            | "makefile"
            | "Dockerfile"
            | "Containerfile"
            | "README"
            | "LICENSE"
            | "CHANGELOG"
            | "Gemfile"
            | "Rakefile"
            | "Procfile"
    ) || text.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && (1..=16).contains(&extension.chars().count())
            && extension.chars().any(char::is_alphabetic)
            && extension.chars().all(char::is_alphanumeric)
    })
}

fn url_prefix(text: &str) -> Option<&'static str> {
    ["https://", "http://", "file://", "www."].into_iter().find(|prefix| {
        text.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    })
}

fn url_target(text: &str, prefix: &str) -> Option<LinkTarget> {
    if text.chars().any(|c| c.is_whitespace() || invisible(c)) {
        return None;
    }
    let rest = if prefix == "www." { text } else { &text[prefix.len()..] };
    if prefix == "file://" {
        return rest.contains('/').then(|| LinkTarget::Url(text.to_owned()));
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    if !host.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '[')
        || (prefix == "www." && host.len() <= prefix.len())
    {
        return None;
    }
    let address = if prefix == "www." { format!("https://{text}") } else { text.to_owned() };
    Some(LinkTarget::Url(address))
}

/// A hard newline needs evidence on its two sides. Bare words and a new
/// absolute path or URL on the next row are left as separate output.
fn continues(left: &str, right: &str, indented: bool) -> bool {
    if left.is_empty()
        || right.is_empty()
        || right.starts_with(['~', '@'])
        || url_prefix(right).is_some()
    {
        return false;
    }
    let url = url_prefix(left).is_some();
    if right.starts_with('/') {
        return url && (left.ends_with("://") || indented);
    }
    if let Some(suffix) = right.strip_prefix(':') {
        let numbers = |text: &str| {
            text.split(':')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        };
        return (looks_like_path(left) || left.strip_prefix(':').is_some_and(numbers))
            && numbers(suffix);
    }
    let percent = |text: &str| {
        text.rsplit_once('%')
            .is_some_and(|(_, tail)| tail.len() < 2 && tail.bytes().all(|c| c.is_ascii_hexdigit()))
    };
    if percent(left) || right.starts_with('%') || escaped_break(left) {
        return true;
    }
    if url {
        return left.ends_with(['?', '&', '=', '#', '-', '_', '+', '@'])
            || left.ends_with("://")
            || (left.ends_with('/') && looks_like_path(right))
            || right.starts_with(['?', '&', '#'])
            || (left.contains('?') && right.contains('&') && right.contains('='))
            || indented;
    }
    let (left_path, line, _) = file_location(left);
    let right_is_path = looks_like_path(file_location(right).0);
    let name = left_path.rsplit('/').next().unwrap_or(left_path);
    let left_complete = line.is_some() || named_file(name);
    if left.ends_with(['-', '_', '+', '=', '#', '@']) {
        return looks_like_path(left_path) || right_is_path;
    }
    if left.ends_with('/') {
        return right_is_path || (indented && right.chars().all(path_char));
    }
    if left.ends_with('.') && !named_file(name.trim_end_matches('.')) {
        return looks_like_path(left) && right.chars().next().is_some_and(char::is_alphanumeric);
    }
    if right.starts_with(['-', '_', '.']) {
        return looks_like_path(left_path) && !left_complete && right_is_path;
    }
    indented && looks_like_path(left_path) && !left_complete && right_is_path
}
