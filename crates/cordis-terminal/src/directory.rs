//! Normalize the working-directory report emitted by Ghostty.

/// What a well-formed report says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reported {
    /// The shell is here.
    At(String),
    /// The shell is in a directory whose name, percent-decoded, is not
    /// UTF-8 (`caf%E9`). It is somewhere, and not where it last said; the
    /// working directory is text because it names a place on the *far*
    /// side, which this machine's path type cannot speak for, so it is
    /// unknown rather than replaced by a name that is not that directory's.
    Unnamed,
}

/// Accept an absolute path, or the path from a shell's file URI. `None`
/// for a report that is not one, which changes nothing.
pub(crate) fn absolute(value: &str) -> Option<Reported> {
    if value.len() > 4096 {
        return None;
    }
    let path = if let Some(uri) = value.strip_prefix("file://") {
        let bytes = decode(&uri[uri.find('/')?..])?;
        if bytes.iter().any(|byte| byte.is_ascii_control()) {
            return None;
        }
        match String::from_utf8(bytes) {
            Ok(path) => path,
            Err(_) => return Some(Reported::Unnamed),
        }
    } else {
        value.to_owned()
    };
    if path.chars().any(char::is_control) {
        return None;
    }
    if path.starts_with('/') {
        return Some(Reported::At(path));
    }
    #[cfg(windows)]
    {
        let native =
            path.strip_prefix('"').and_then(|path| path.strip_suffix('"')).unwrap_or(&path);
        if !native.contains('"') && std::path::Path::new(native).is_absolute() {
            return Some(Reported::At(native.to_owned()));
        }
    }
    None
}

/// Percent-decoding, refusing anything malformed rather than guessing.
fn decode(text: &str) -> Option<Vec<u8>> {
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
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_escapes_are_refused() {
        assert_eq!(decode("/a%2"), None);
        assert_eq!(decode("/a%zz"), None);
        assert_eq!(decode("/a%20b"), Some(b"/a b".to_vec()));
    }

    #[test]
    fn a_relative_or_malformed_working_directory_is_ignored() {
        assert_eq!(
            absolute("file://lab/with%20space"),
            Some(Reported::At("/with space".to_owned()))
        );
        assert_eq!(absolute("file://lab/with%07control"), None);
        assert_eq!(absolute("file://lab/caf%E9%07"), None, "malformed before it is unnamed");
        assert_eq!(absolute("file://lab/caf%E9"), Some(Reported::Unnamed));
        assert_eq!(absolute("relative/path"), None);
    }
}
