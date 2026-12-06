//! A zip archive as GitHub publishes a release's source: stored or
//! deflated files and directories, nothing else (`ZipArchive`).
//!
//! What comes off the network is untrusted. A link, an encrypted entry,
//! an absolute or climbing path, a name twice, a size that is not what was
//! written or a checksum that does not match is refused, and so is more
//! than [`LIMIT`] in all; nothing is written outside `into`.

use std::io::Read;
use std::path::{Path, PathBuf};

/// What an archive and everything in it may come to.
pub const LIMIT: usize = 32 * 1024 * 1024;
const ENTRIES: usize = 4096;
const NAME: usize = 256;
const UNREADABLE: &str = "archive unreadable";
const TOO_LARGE: &str = "archive too large";

const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;
const END: u32 = 0x0605_4b50;
const UNIX: u16 = 3;
const LINK: u32 = 0o120_000;
const TYPE: u32 = 0o170_000;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// One central-directory entry, as far as extraction needs it.
struct Entry<'a> {
    name: &'a [u8],
    flags: u16,
    method: u16,
    crc: u32,
    compressed: usize,
    size: usize,
    local: usize,
    link: bool,
}

/// One folder or file of an archive, read and checked, not yet written.
pub(super) struct Item {
    /// Relative path parts, each a plain name.
    pub(super) parts: Vec<String>,
    /// `None` for a folder.
    pub(super) content: Option<Vec<u8>>,
}

/// Writes every file of `bytes` under `into`, which must exist. The whole
/// archive is read and checked first: a damaged one writes nothing.
pub(super) fn extract(bytes: &[u8], into: &Path) -> Result<(), &'static str> {
    for item in read(bytes)? {
        let place: PathBuf =
            item.parts.iter().fold(into.to_path_buf(), |path, part| path.join(part));
        let Some(content) = item.content else {
            std::fs::create_dir_all(&place).map_err(|_| UNREADABLE)?;
            continue;
        };
        if let Some(parent) = place.parent() {
            std::fs::create_dir_all(parent).map_err(|_| UNREADABLE)?;
        }
        write_new(&place, &content)?;
    }
    Ok(())
}

/// Every entry of `bytes`, in order, held to the module's rules. Nothing
/// touches the disk; this is what fuzzing reads (spec §18).
pub(super) fn read(bytes: &[u8]) -> Result<Vec<Item>, &'static str> {
    let (count, mut cursor, end) = directory(bytes)?;
    let mut seen = std::collections::BTreeSet::new();
    let (mut items, mut total) = (Vec::new(), 0usize);
    for _ in 0..count {
        let (entry, next) = entry(bytes, cursor, end)?;
        cursor = next;
        if entry.flags & 1 != 0 || entry.link {
            return Err(UNREADABLE);
        }
        let parts = path(entry.name)?;
        if parts.is_empty() {
            continue;
        }
        if !seen.insert(parts.join("/")) {
            return Err(UNREADABLE);
        }
        if entry.name.last() == Some(&b'/') {
            items.push(Item { parts, content: None });
            continue;
        }
        let content = content(bytes, &entry)?;
        total =
            total.checked_add(content.len()).filter(|total| *total <= LIMIT).ok_or(TOO_LARGE)?;
        items.push(Item { parts, content: Some(content) });
    }
    if cursor != end { Err(UNREADABLE) } else { Ok(items) }
}

/// How many entries, where they start and where they end.
fn directory(bytes: &[u8]) -> Result<(usize, usize, usize), &'static str> {
    let at = end_record(bytes).ok_or(UNREADABLE)?;
    let field = |offset| u16_at(bytes, at + offset).ok_or(UNREADABLE);
    if field(4)? != 0 || field(6)? != 0 {
        return Err(TOO_LARGE);
    }
    let count = usize::from(field(10)?);
    if count == 0xFFFF || count > ENTRIES {
        return Err(TOO_LARGE);
    }
    let size = u32_at(bytes, at + 12).ok_or(UNREADABLE)? as usize;
    let start = u32_at(bytes, at + 16).ok_or(UNREADABLE)? as usize;
    let end = start.checked_add(size).filter(|end| *end <= at).ok_or(UNREADABLE)?;
    Ok((count, start, end))
}

/// The end-of-central-directory record, whose comment runs to the last byte.
fn end_record(bytes: &[u8]) -> Option<usize> {
    let last = bytes.len().checked_sub(22)?;
    let first = last.saturating_sub(65_535);
    (first..=last).rev().find(|&at| {
        u32_at(bytes, at) == Some(END)
            && u16_at(bytes, at + 20)
                .is_some_and(|comment| at + 22 + usize::from(comment) == bytes.len())
    })
}

fn entry(bytes: &[u8], at: usize, end: usize) -> Result<(Entry<'_>, usize), &'static str> {
    if at.checked_add(46).is_none_or(|header| header > end) || u32_at(bytes, at) != Some(CENTRAL) {
        return Err(UNREADABLE);
    }
    let short = |offset| u16_at(bytes, at + offset).ok_or(UNREADABLE);
    let long = |offset| u32_at(bytes, at + offset).ok_or(UNREADABLE);
    let (name, extra, comment) =
        (usize::from(short(28)?), usize::from(short(30)?), usize::from(short(32)?));
    let next = at + 46 + name + extra + comment;
    if name > NAME || next > end {
        return Err(UNREADABLE);
    }
    let (compressed, size, local) = (long(20)?, long(24)?, long(42)?);
    if [compressed, size, local].contains(&u32::MAX) {
        return Err(TOO_LARGE);
    }
    let made_by = short(4)? >> 8;
    let link = made_by == UNIX && (long(38)? >> 16) & TYPE == LINK;
    let entry = Entry {
        name: &bytes[at + 46..at + 46 + name],
        flags: short(8)?,
        method: short(10)?,
        crc: long(16)?,
        compressed: compressed as usize,
        size: size as usize,
        local: local as usize,
        link,
    };
    Ok((entry, next))
}

/// A name as path parts: relative, no `.` or `..`, no backslash, colon or NUL.
fn path(name: &[u8]) -> Result<Vec<String>, &'static str> {
    let text = std::str::from_utf8(name).map_err(|_| UNREADABLE)?;
    if text.is_empty() || text.starts_with('/') || text.contains(['\\', '\0']) {
        return Err(UNREADABLE);
    }
    let mut parts = Vec::new();
    for part in text.split('/').filter(|part| !part.is_empty()) {
        if part == "." || part == ".." || part.contains(':') {
            return Err(UNREADABLE);
        }
        parts.push(part.to_owned());
    }
    Ok(parts)
}

/// The entry's bytes, inflated, exactly as long as the directory says and
/// with the checksum it gives.
fn content(bytes: &[u8], entry: &Entry<'_>) -> Result<Vec<u8>, &'static str> {
    if entry.size > LIMIT {
        return Err(TOO_LARGE);
    }
    let at = entry.local;
    if u32_at(bytes, at) != Some(LOCAL) {
        return Err(UNREADABLE);
    }
    let name = usize::from(u16_at(bytes, at + 26).ok_or(UNREADABLE)?);
    let extra = usize::from(u16_at(bytes, at + 28).ok_or(UNREADABLE)?);
    let start = at + 30 + name + extra;
    let payload = start
        .checked_add(entry.compressed)
        .and_then(|end| bytes.get(start..end))
        .ok_or(UNREADABLE)?;
    let content = match entry.method {
        0 => payload.to_vec(),
        8 => inflate(payload, entry.size)?,
        _ => return Err(UNREADABLE),
    };
    let mut crc = flate2::Crc::new();
    crc.update(&content);
    if content.len() != entry.size || crc.sum() != entry.crc {
        return Err(UNREADABLE);
    }
    Ok(content)
}

/// Raw deflate, read no further than `size` and one byte more, so a bomb
/// stops at what it claimed.
fn inflate(payload: &[u8], size: usize) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::with_capacity(size);
    flate2::read::DeflateDecoder::new(payload)
        .take(size as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| UNREADABLE)?;
    Ok(out)
}

/// A file that was not there: one already there, or a link put in its
/// place, is not written through.
fn write_new(path: &Path, content: &[u8]) -> Result<(), &'static str> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| UNREADABLE)?;
    file.write_all(content).map_err(|_| UNREADABLE)
}

#[cfg(test)]
pub(super) mod tests {
    use std::io::Write;

    use super::*;

    /// The fields a local header and a central entry share, from the method on.
    fn sizes(method: u16, crc: u32, stored: usize, size: usize, name: &str) -> Vec<u8> {
        let mut out = method.to_le_bytes().to_vec();
        out.extend([0; 4]);
        out.extend(crc.to_le_bytes());
        out.extend((stored as u32).to_le_bytes());
        out.extend((size as u32).to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out
    }

    fn compress(content: &[u8], deflate: bool) -> Vec<u8> {
        if !deflate {
            return content.to_vec();
        }
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(content).unwrap();
        encoder.finish().unwrap()
    }

    /// A zip of `(name, content, unix mode)`, deflated when `deflate`.
    pub(in crate::web_plugins::package) fn zip(
        files: &[(&str, &[u8], u32)],
        deflate: bool,
    ) -> Vec<u8> {
        let (mut out, mut central) = (Vec::new(), Vec::new());
        let method: u16 = if deflate { 8 } else { 0 };
        for (name, content, mode) in files {
            let mut crc = flate2::Crc::new();
            crc.update(content);
            let stored = compress(content, deflate);
            let shared = sizes(method, crc.sum(), stored.len(), content.len(), name);
            let local = out.len() as u32;
            out.extend(LOCAL.to_le_bytes());
            out.extend([20, 0, 0, 0]);
            out.extend(&shared);
            out.extend([0, 0]);
            out.extend(name.as_bytes());
            out.extend(&stored);
            central.extend(CENTRAL.to_le_bytes());
            central.extend([20, UNIX as u8, 20, 0, 0, 0]);
            central.extend(&shared);
            central.extend([0; 8]);
            central.extend((mode << 16).to_le_bytes());
            central.extend(local.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let start = out.len() as u32;
        out.extend(&central);
        out.extend(END.to_le_bytes());
        out.extend([0; 4]);
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cordis-zip-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_release_archive_is_written_out_whole() {
        for deflate in [false, true] {
            let dir = scratch(&format!("whole-{deflate}"));
            let archive = zip(
                &[("repo-1/", b"", 0o040_755), ("repo-1/a/index.html", b"<p>hi</p>", 0o100_644)],
                deflate,
            );
            extract(&archive, &dir).unwrap();
            let written = std::fs::read(dir.join("repo-1/a/index.html")).unwrap();
            assert_eq!(written, b"<p>hi</p>");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_damaged_archive_writes_nothing() {
        let dir = scratch("nothing");
        let file = 0o100_644;
        let mut archive = zip(&[("x/a", b"first", file), ("x/b", b"second", file)], false);
        let at = archive.windows(6).position(|w| w == b"second").unwrap();
        archive[at] = b'S';
        assert_eq!(extract(&archive, &dir), Err(UNREADABLE));
        assert!(!dir.join("x").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn links_escapes_repeats_and_damage_are_refused() {
        let file = 0o100_644;
        for (name, files) in [
            ("link", vec![("x/l", &b"/etc/passwd"[..], 0o120_777)]),
            ("climb", vec![("x/../../evil", &b"x"[..], file)]),
            ("absolute", vec![("/tmp/evil", &b"x"[..], file)]),
            ("backslash", vec![("x\\evil", &b"x"[..], file)]),
            ("twice", vec![("x/a", &b"1"[..], file), ("x//a", &b"2"[..], file)]),
        ] {
            let dir = scratch(name);
            assert!(extract(&zip(&files, true), &dir).is_err(), "{name}");
            let _ = std::fs::remove_dir_all(dir);
        }
        let dir = scratch("damaged");
        let mut archive = zip(&[("x/a", b"content", file)], false);
        let at = archive.windows(7).position(|w| w == b"content").unwrap();
        archive[at] = b'C';
        assert_eq!(extract(&archive, &dir), Err(UNREADABLE));
        assert_eq!(extract(b"not a zip", &dir), Err(UNREADABLE));
        let _ = std::fs::remove_dir_all(dir);
    }
}
