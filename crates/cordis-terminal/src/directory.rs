//! Normalize the working-directory report emitted by Ghostty.

/// Accept an absolute path, or the path from a shell's file URI.
pub(crate) fn absolute(value: &str) -> Option<String> {
    if value.len() > 4096 {
        return None;
    }
    let path = if let Some(uri) = value.strip_prefix("file://") {
        decode(&uri[uri.find('/')?..])?
    } else {
        value.to_owned()
    };
    if path.chars().any(char::is_control) {
        return None;
    }
    if path.starts_with('/') {
        return Some(path);
    }
    #[cfg(windows)]
    {
        let native =
            path.strip_prefix('"').and_then(|path| path.strip_suffix('"')).unwrap_or(&path);
        if !native.contains('"') && std::path::Path::new(native).is_absolute() {
            return Some(native.to_owned());
        }
    }
    None
}

/// Percent-decoding, refusing anything malformed rather than guessing.
fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_escapes_are_refused() {
        assert_eq!(decode("/a%2"), None);
        assert_eq!(decode("/a%zz"), None);
        assert_eq!(decode("/a%20b"), Some("/a b".to_owned()));
    }

    #[test]
    fn a_relative_or_malformed_working_directory_is_ignored() {
        assert_eq!(absolute("file://lab/with%20space"), Some("/with space".to_owned()));
        assert_eq!(absolute("file://lab/with%07control"), None);
        assert_eq!(absolute("relative/path"), None);
    }
}
