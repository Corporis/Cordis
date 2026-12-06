//! Which links a terminal underlines and opens: a web page, or a path on
//! the shell's machine. What opening one does is the host's.

use cordis_core::terminal::{Link, LinkTarget};

/// The address, when the link is an http or https page, printed or OSC 8.
pub fn web_address(link: &Link) -> Option<&str> {
    let text = match &link.target {
        LinkTarget::Url(url) => url.as_str(),
        LinkTarget::Hyperlink(uri) => uri.as_str(),
        LinkTarget::Path { .. } => return None,
    };
    let (scheme, _) = text.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || text.contains(|c: char| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    url::Url::parse(text).ok()?.has_host().then_some(text)
}

/// Whether `link` names something a host can open: a web page, or a path.
pub fn can_open(link: &Link) -> bool {
    match &link.target {
        LinkTarget::Path { path, .. } => !path.trim().is_empty(),
        _ => web_address(link).is_some() || file_path(link).is_some(),
    }
}

/// The path, when the link is a printed path or a `file` URI on this machine.
/// `file://localhost/tmp` and `file:///etc/hosts` are both `/…` paths.
/// A URI that names another host is left alone.
pub fn file_path(link: &Link) -> Option<String> {
    let text = match &link.target {
        LinkTarget::Path { path, .. } => {
            return (!path.trim().is_empty()).then(|| path.clone());
        }
        LinkTarget::Hyperlink(uri) => uri.as_str(),
        LinkTarget::Url(url) => url.as_str(),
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

    fn link(target: LinkTarget) -> Link {
        Link { text: String::new(), target, spans: Vec::new() }
    }

    #[test]
    fn only_a_web_page_opens_by_itself() {
        assert_eq!(
            web_address(&link(LinkTarget::Url("https://zed.dev".into()))),
            Some("https://zed.dev")
        );
        assert_eq!(
            web_address(&link(LinkTarget::Hyperlink("HTTP://a.b".into()))),
            Some("HTTP://a.b")
        );
        assert_eq!(web_address(&link(LinkTarget::Hyperlink("file:///etc/hosts".into()))), None);
        assert_eq!(web_address(&link(LinkTarget::Url("ftp://x".into()))), None);
        assert_eq!(web_address(&link(LinkTarget::Url("https://".into()))), None);
    }

    #[test]
    fn a_printed_path_and_a_file_uri_are_paths() {
        assert_eq!(
            file_path(&link(LinkTarget::Path {
                path: "src/main.rs".into(),
                line: None,
                column: None
            })),
            Some("src/main.rs".into())
        );
        assert_eq!(
            file_path(&link(LinkTarget::Path { path: "  ".into(), line: None, column: None })),
            None
        );
        assert_eq!(
            file_path(&link(LinkTarget::Hyperlink("file:///etc/hosts".into()))),
            Some("/etc/hosts".into())
        );
        assert_eq!(
            file_path(&link(LinkTarget::Hyperlink("file://localhost/tmp/my%20file".into()))),
            Some("/tmp/my file".into())
        );
        assert_eq!(
            file_path(&link(LinkTarget::Url("file://127.0.0.1/var".into()))),
            Some("/var".into())
        );
        assert_eq!(
            file_path(&link(LinkTarget::Hyperlink("file://other.example/tmp".into()))),
            None
        );
        assert_eq!(file_path(&link(LinkTarget::Url("https://zed.dev".into()))), None);
        assert_eq!(
            file_path(&link(LinkTarget::Url("file:///tmp/a%20b%23c.png#L5".into()))),
            Some("/tmp/a b#c.png".into())
        );
        assert_eq!(file_path(&link(LinkTarget::Url("file:///tmp/malformed%xx".into()))), None);
    }
}
