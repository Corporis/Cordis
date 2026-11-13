//! Writing the far side's bytes into the copy itself, so an editor that has
//! it open keeps it, with what was written over set aside first.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;

use super::record::{Content, Hashing, LocalVersion, create_private};
use super::{CHUNK, describe};
use crate::platform::open_no_follow;

/// What a pull did to the copy.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Installed {
    /// The copy is not the one asked about. Nothing was written.
    Moved,
    /// It holds what its stamp did not show. Nothing was written.
    Edited,
    /// The far side's bytes are in it, and what it held is set aside.
    Clean { stamp: LocalVersion, content: Content },
    /// Something else wrote into it as the pull did. What the pull wrote
    /// over is set aside; `clean` when the copy is still what was pulled.
    Overwritten { clean: Option<(LocalVersion, Content)> },
}

/// `source` into the copy at `local`, the same file: an editor that has it
/// open keeps it. Under the coordinator, which a document-based editor
/// waits on and is told through; one that writes in place does not, and
/// is what `overwrite_if_current` guards against.
pub(super) fn install(
    source: &Path,
    local: &Path,
    expected: LocalVersion,
    content: Option<&Content>,
    aside: &Path,
) -> Result<Installed, String> {
    if LocalVersion::read(local).map_err(describe)? != expected {
        return Ok(Installed::Moved);
    }
    crate::platform::coordinate_file_write(local, |url| {
        overwrite_if_current(source, url, expected, content, aside)
    })
}

/// No lock keeps an editor that writes in place out, and swapping a new
/// file in under the copy's name is not allowed. So the check is made as
/// late, and the loss made as recoverable, as the platform allows: the
/// copy's bytes are hashed through the descriptor that writes them, its
/// stamp is checked on that descriptor, and the write follows at once —
/// each block read and set aside just before it is written over. Bytes an
/// editor wrote after the check are then in `aside`, and differ from what
/// was hashed.
fn overwrite_if_current(
    source: &Path,
    local: &Path,
    expected: LocalVersion,
    content: Option<&Content>,
    aside: &Path,
) -> io::Result<Installed> {
    let mut source = super::record::read_no_follow(source)?;
    let mut document = open_no_follow(OpenOptions::new().read(true).write(true), local)?;
    // A save that moved the stamp is no business of the hash's.
    if LocalVersion::of(&document.metadata()?)? != expected {
        return Ok(Installed::Moved);
    }
    let held = Content::of(&mut document)?;
    if content.is_some_and(|content| *content != held) {
        return Ok(Installed::Edited);
    }
    // Bytes left here by a pull that failed part way are stale: the next
    // pull clears them first.
    let mut set_aside = Hashing::new(create_private(aside)?);
    // Nothing between this check and the first write but the read of what
    // that write goes over.
    if LocalVersion::of(&document.metadata()?)? != expected {
        drop(set_aside);
        fs::remove_file(aside)?;
        return Ok(Installed::Moved);
    }
    let written = write_over(&mut source, &document, &mut set_aside)?;
    set_aside.inner.sync_all()?;
    document.sync_all()?;
    let installed = LocalVersion::of(&document.metadata()?)?;
    let clean = same_bytes(&mut source, &mut document)? && LocalVersion::read(local)? == installed;
    if set_aside.content() != held || !clean {
        return Ok(Installed::Overwritten { clean: clean.then_some((installed, written)) });
    }
    Ok(Installed::Clean { stamp: installed, content: written })
}

/// `source` over `document` from its start, each block of `document` read
/// into `aside` just before it is written over, and then what is past the
/// end of `source`, before it is cut off. What was written is returned.
fn write_over(
    source: &mut File,
    document: &File,
    aside: &mut Hashing<File>,
) -> io::Result<Content> {
    let mut written = Hashing::new(io::sink());
    let mut incoming = vec![0; CHUNK];
    let mut outgoing = vec![0; CHUNK];
    let mut offset = 0;
    loop {
        let read = read_full(|bytes, _| source.read(bytes), &mut incoming)?;
        if read == 0 {
            break;
        }
        let old = read_full(
            |bytes, filled| document.read_at(bytes, offset + filled as u64),
            &mut outgoing[..read],
        )?;
        aside.write_all(&outgoing[..old])?;
        document.write_all_at(&incoming[..read], offset)?;
        written.write_all(&incoming[..read])?;
        offset += read as u64;
    }
    loop {
        let old = document.read_at(&mut outgoing, offset)?;
        if old == 0 {
            break;
        }
        aside.write_all(&outgoing[..old])?;
        offset += old as u64;
    }
    document.set_len(written.size)?;
    Ok(written.content())
}

/// Fills `buffer` from `read`, short only at the end. `read` is told how
/// much is already in, for a read at an offset.
fn read_full(
    mut read: impl FnMut(&mut [u8], usize) -> io::Result<usize>,
    buffer: &mut [u8],
) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match read(&mut buffer[filled..], filled) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

fn same_bytes(left: &mut File, right: &mut File) -> io::Result<bool> {
    left.rewind()?;
    right.rewind()?;
    let mut left = io::BufReader::new(left).bytes();
    let mut right = io::BufReader::new(right).bytes();
    loop {
        match (left.next().transpose()?, right.next().transpose()?) {
            (None, None) => return Ok(true),
            (left, right) if left != right => return Ok(false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_edit::SET_ASIDE;
    use crate::file_edit::tests::{TestDirectory, keep_stamp};

    /// Opening a document makes the Mac record when it was last used, as an
    /// extended attribute. That moves the change time and nothing else.
    #[test]
    fn a_change_to_the_copys_metadata_alone_is_not_a_save() {
        use std::os::unix::fs::PermissionsExt;
        let root = TestDirectory::new();
        let local = root.0.join("document.txt");
        fs::write(&local, b"original").unwrap();
        let opened = LocalVersion::read(&local).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::set_permissions(&local, fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(LocalVersion::read(&local).unwrap(), opened);
    }

    #[test]
    fn an_editor_save_after_download_is_not_replaced() {
        let root = TestDirectory::new();
        let local = root.0.join("document.txt");
        let downloaded = root.0.join("new.txt");
        fs::write(&local, b"original").unwrap();
        fs::write(&downloaded, b"server revision").unwrap();
        let expected = LocalVersion::read(&local).unwrap();
        let aside = root.0.join(SET_ASIDE);
        fs::write(&local, b"a save during the transfer").unwrap();
        assert_eq!(install(&downloaded, &local, expected, None, &aside).unwrap(), Installed::Moved);
        assert_eq!(fs::read(&local).unwrap(), b"a save during the transfer");
        assert!(downloaded.exists());
        assert_eq!(
            overwrite_if_current(&downloaded, &local, expected, None, &aside).unwrap(),
            Installed::Moved
        );
        assert!(!aside.exists());
    }

    #[test]
    fn an_unchanged_local_copy_can_accept_a_complete_server_version() {
        let root = TestDirectory::new();
        let local = root.0.join("document.txt");
        let downloaded = root.0.join("new.txt");
        fs::write(&local, b"the original version with a longer body").unwrap();
        fs::write(&downloaded, b"server revision").unwrap();
        let expected = LocalVersion::read(&local).unwrap();
        let mut editor = File::open(&local).unwrap();
        let aside = root.0.join(SET_ASIDE);
        let Installed::Clean { stamp: installed, .. } =
            overwrite_if_current(&downloaded, &local, expected, None, &aside).unwrap()
        else {
            panic!("not clean")
        };
        assert_eq!(installed.inode, expected.inode);
        let mut bytes = Vec::new();
        io::Read::read_to_end(&mut editor, &mut bytes).unwrap();
        assert_eq!(bytes, b"server revision");
        assert_eq!(fs::read(local).unwrap(), b"server revision");
        assert!(downloaded.exists());
    }

    #[test]
    #[ignore = "requires macOS access to the file coordination service"]
    fn coordinated_install_updates_the_open_document() {
        let root = TestDirectory::new();
        let local = root.0.join("document.txt");
        let downloaded = root.0.join("new.txt");
        fs::write(&local, b"old contents").unwrap();
        fs::write(&downloaded, b"server contents").unwrap();
        let mut editor = File::open(&local).unwrap();
        let stamp = LocalVersion::read(&local).unwrap();
        let Installed::Clean { stamp: installed, .. } =
            install(&downloaded, &local, stamp, None, &root.0.join(SET_ASIDE)).unwrap()
        else {
            panic!("not clean")
        };
        assert_eq!(installed.inode, stamp.inode);
        let mut bytes = Vec::new();
        io::Read::read_to_end(&mut editor, &mut bytes).unwrap();
        assert_eq!(bytes, b"server contents");
    }

    #[test]
    fn what_a_pull_writes_over_is_set_aside_first() {
        let root = TestDirectory::new();
        let local = root.0.join("document.txt");
        let downloaded = root.0.join("new.txt");
        fs::write(&local, b"the original version with a longer body").unwrap();
        fs::write(&downloaded, b"server revision").unwrap();
        let expected = LocalVersion::read(&local).unwrap();
        let before = Content::read(&local).unwrap();
        let aside = root.0.join(SET_ASIDE);
        let Installed::Clean { content, .. } =
            overwrite_if_current(&downloaded, &local, expected, Some(&before), &aside).unwrap()
        else {
            panic!("not clean")
        };
        assert_eq!(content, Content::read(&downloaded).unwrap());
        assert_eq!(fs::read(&local).unwrap(), b"server revision");
        assert_eq!(fs::read(&aside).unwrap(), b"the original version with a longer body");
    }

    /// An edit that left size and time as they were is still an edit.
    #[test]
    fn a_copy_whose_bytes_moved_under_the_same_stamp_is_not_written_over() {
        let root = TestDirectory::new();
        let local = root.0.join("document.txt");
        let downloaded = root.0.join("new.txt");
        fs::write(&local, b"original").unwrap();
        fs::write(&downloaded, b"server revision").unwrap();
        let recorded = Content::read(&local).unwrap();
        let stamp = keep_stamp(&local, b"ORIGINAL");
        let aside = root.0.join(SET_ASIDE);
        assert_eq!(
            overwrite_if_current(&downloaded, &local, stamp, Some(&recorded), &aside).unwrap(),
            Installed::Edited
        );
        assert_eq!(fs::read(&local).unwrap(), b"ORIGINAL");
        assert!(!aside.exists());
    }

    #[test]
    fn a_pull_an_editor_wrote_into_is_not_a_clean_one() {
        let root = TestDirectory::new();
        let downloaded = root.0.join("new.txt");
        let local = root.0.join("document.txt");
        fs::write(&downloaded, b"server revision").unwrap();
        fs::write(&local, b"server revision").unwrap();
        let open = |path: &Path| File::open(path).unwrap();
        assert!(same_bytes(&mut open(&downloaded), &mut open(&local)).unwrap());
        fs::write(&local, b"server rEvision").unwrap();
        assert!(!same_bytes(&mut open(&downloaded), &mut open(&local)).unwrap());
        fs::write(&local, b"server revision and a line more").unwrap();
        assert!(!same_bytes(&mut open(&downloaded), &mut open(&local)).unwrap());
    }
}
