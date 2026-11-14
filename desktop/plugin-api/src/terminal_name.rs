//! One tty, however a producer spelled it (`TerminalName`).
//!
//! `ps` prints `ttys004` or `s004`, tmux `/dev/ttys004`, Linux `pts/8`.
//! Those name the same device, and a host and a plugin compare them the
//! same way.

/// The device without `/dev/`, lower-case, `s004` written `ttys004`.
pub fn canonical(raw: &str) -> String {
    let mut value = raw.trim().to_ascii_lowercase();
    if let Some(rest) = value.strip_prefix("/dev/") {
        value = rest.to_owned();
    }
    // `s012` is `ttys012`: the producer drops the `tty` prefix.
    if let Some(rest) = value.strip_prefix('s')
        && !rest.is_empty()
        && rest.bytes().all(|byte| byte.is_ascii_digit())
    {
        return format!("tty{value}");
    }
    value
}

pub fn same(left: &str, right: &str) -> bool {
    canonical(left) == canonical(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_one_name_however_it_was_spelled() {
        assert!(same("/dev/ttys004", "s004"));
        assert!(same("/dev/ttys004", "ttys004"));
        assert!(same("pts/8", "/dev/pts/8"));
        assert!(!same("/dev/pts/8", "/dev/pts/9"));
        assert_eq!(canonical(" /dev/TTYS004 "), "ttys004");
    }
}
