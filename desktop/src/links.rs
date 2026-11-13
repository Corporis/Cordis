//! Destinations the desktop can open from terminal text.

use tether_ffi::{LinkKind, TerminalLink};

/// The address, when the link is an http or https page, printed or OSC 8.
pub fn web_address(link: &TerminalLink) -> Option<&str> {
    let text = match &link.kind {
        LinkKind::Url { url } => url.as_str(),
        LinkKind::Hyperlink { uri } => uri.as_str(),
        LinkKind::Path { .. } => return None,
    };
    let (scheme, _) = text.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || text.contains(|c: char| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    url::Url::parse(text).ok()?.has_host().then_some(text)
}

pub fn can_open(link: &TerminalLink) -> bool {
    match &link.kind {
        LinkKind::Path { path, .. } => !path.trim().is_empty(),
        _ => web_address(link).is_some() || file_path(link).is_some(),
    }
}

/// The path, when the link is a printed path or a `file` URI on this machine.
/// `file://localhost/tmp` and `file:///etc/hosts` are both `/…` paths.
/// A URI that names another host is left alone.
pub fn file_path(link: &TerminalLink) -> Option<String> {
    let text = match &link.kind {
        LinkKind::Path { path, .. } => {
            return (!path.trim().is_empty()).then(|| path.clone());
        }
        LinkKind::Hyperlink { uri } => uri.as_str(),
        LinkKind::Url { url } => url.as_str(),
    };
    file_uri(text)
}

/// `file://host/path` with an empty host, `localhost`, or `127.0.0.1`.
fn file_uri(text: &str) -> Option<String> {
    let (scheme, rest) = text.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let (host, path) = if let Some(rest) = rest.strip_prefix("//") {
        match rest.find('/') {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, ""),
        }
    } else {
        ("", rest)
    };
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1") {
        return None;
    }
    let path = percent_decode(path.split(['?', '#']).next()?)?;
    (!path.is_empty() && !path.contains(char::is_control)).then_some(path)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hi = hex(*bytes.get(index + 1)?)?;
            let lo = hex(*bytes.get(index + 2)?)?;
            out.push((hi << 4) | lo);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).ok()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(kind: LinkKind) -> TerminalLink {
        TerminalLink { text: String::new(), kind, spans: Vec::new() }
    }

    #[test]
    fn only_a_web_page_opens_by_itself() {
        assert_eq!(
            web_address(&link(LinkKind::Url { url: "https://zed.dev".into() })),
            Some("https://zed.dev")
        );
        assert_eq!(
            web_address(&link(LinkKind::Hyperlink { uri: "HTTP://a.b".into() })),
            Some("HTTP://a.b")
        );
        assert_eq!(
            web_address(&link(LinkKind::Hyperlink { uri: "file:///etc/hosts".into() })),
            None
        );
        assert_eq!(web_address(&link(LinkKind::Url { url: "ftp://x".into() })), None);
        assert_eq!(web_address(&link(LinkKind::Url { url: "https://".into() })), None);
    }

    #[test]
    fn a_printed_path_and_a_file_uri_are_paths() {
        assert_eq!(
            file_path(&link(LinkKind::Path {
                path: "src/main.rs".into(),
                line: None,
                column: None
            })),
            Some("src/main.rs".into())
        );
        assert_eq!(
            file_path(&link(LinkKind::Path { path: "  ".into(), line: None, column: None })),
            None
        );
        assert_eq!(
            file_path(&link(LinkKind::Hyperlink { uri: "file:///etc/hosts".into() })),
            Some("/etc/hosts".into())
        );
        assert_eq!(
            file_path(&link(LinkKind::Hyperlink { uri: "file://localhost/tmp/my%20file".into() })),
            Some("/tmp/my file".into())
        );
        assert_eq!(
            file_path(&link(LinkKind::Url { url: "file://127.0.0.1/var".into() })),
            Some("/var".into())
        );
        assert_eq!(
            file_path(&link(LinkKind::Hyperlink { uri: "file://other.example/tmp".into() })),
            None
        );
        assert_eq!(file_path(&link(LinkKind::Url { url: "https://zed.dev".into() })), None);
        assert_eq!(
            file_path(&link(LinkKind::Url { url: "file:///tmp/a%20b%23c.png#L5".into() })),
            Some("/tmp/a b#c.png".into())
        );
        assert_eq!(
            file_path(&link(LinkKind::Url { url: "file:///tmp/malformed%xx".into() })),
            None
        );
    }
}
