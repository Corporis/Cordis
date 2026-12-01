//! Handoff: this Mac's open terminals, reached from another of the person's
//! devices as an ordinary SSH host (Decisions/0032). The phone is a second
//! window on a terminal here — the same shell, the same screen — not a copy.
//!
//! What draws nothing lives here: the key this Mac proves itself with, which
//! terminal a newcomer is shown, and the pump between a served shell and the
//! terminal's [`Share`]. Listening, and the workspace it serves from, are the
//! app's.

use std::path::Path;

use tether_core::Share;
use tether_core::ssh::{FromClient, HostIdentity, Served, WindowSize};
use tether_core::terminal::ScreenSize;

/// Where this Mac listens for its other devices.
pub const PORT: u16 = 2223;

/// The file the host key is kept in, under the app's own folder.
const HOST_KEY: &str = "handoff_host_ed25519";

/// This Mac's host key, made the first time and kept after, readable by this
/// user alone: a device that trusted it once is not asked again.
pub fn host_identity(folder: &Path) -> Result<HostIdentity, String> {
    let path = folder.join(HOST_KEY);
    if let Ok(text) = std::fs::read_to_string(&path) {
        return HostIdentity::parse(&text).map_err(|error| error.to_string());
    }
    let identity = HostIdentity::generate().map_err(|error| error.to_string())?;
    let text = identity.to_openssh().map_err(|error| error.to_string())?;
    write_private(&path, text.as_bytes()).map_err(|error| error.to_string())?;
    Ok(identity)
}

/// Written whole, closed to other accounts before a byte is in it.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = path.with_extension("partial");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&partial, path)
}

/// Which open terminal a device that just arrived is shown: the one in
/// front here, unless another device already has it, then the first no one
/// has. `None` when every one is taken: the app opens another.
pub fn choose<T: PartialEq + Copy>(open: &[T], in_front: Option<T>, taken: &[T]) -> Option<T> {
    let free = |id: &T| !taken.contains(id);
    in_front.filter(free).or_else(|| open.iter().copied().find(free))
}

/// A served shell joined to a terminal here until either goes: first the
/// screen as it is, then everything the shell prints, while what the other
/// device types reaches the shell and its size becomes the terminal's.
pub async fn attach(mut share: Share, mut served: Served) {
    let to_client = served.to_client.clone();
    if to_client.send(share.state().to_vec()).await.is_err() {
        return;
    }
    let _ = share.fit(screen(served.size), cell(served.size));
    loop {
        tokio::select! {
            output = share.next_output() => match output {
                Some(bytes) => {
                    if to_client.send(bytes).await.is_err() {
                        return;
                    }
                }
                None => {
                    to_client.end(0).await;
                    return;
                }
            },
            message = served.from_client.recv() => match message {
                Some(FromClient::Typed(bytes)) => {
                    if share.write(bytes).is_err() {
                        to_client.end(1).await;
                        return;
                    }
                }
                Some(FromClient::Resized(size)) => {
                    let _ = share.fit(screen(size), cell(size));
                }
                Some(FromClient::Gone) | None => return,
            },
        }
    }
}

/// A window's size as the terminal counts it.
fn screen(size: WindowSize) -> ScreenSize {
    let clamp = |value: u32| u16::try_from(value).unwrap_or(u16::MAX);
    ScreenSize::new(clamp(size.columns), clamp(size.rows))
}

/// A cell's size in pixels, when the window said how big it is.
fn cell(size: WindowSize) -> Option<[u32; 2]> {
    let [width, height] = size.pixels;
    (width > 0 && height > 0 && size.columns > 0 && size.rows > 0)
        .then(|| [width / size.columns, height / size.rows])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newcomer_gets_the_terminal_in_front_unless_it_is_taken() {
        let open = [1, 2, 3];
        assert_eq!(choose(&open, Some(2), &[]), Some(2));
        assert_eq!(choose(&open, Some(2), &[2]), Some(1));
        assert_eq!(choose(&open, None, &[1]), Some(2));
        assert_eq!(choose(&open, Some(3), &[1, 2, 3]), None, "all taken: another opens");
        assert_eq!(choose::<u8>(&[], None, &[]), None);
    }

    #[test]
    fn the_host_key_is_made_once_and_kept_private() {
        let folder = std::env::temp_dir().join(format!("tether-handoff-{}", uuid::Uuid::new_v4()));
        let first = host_identity(&folder).unwrap();
        let again = host_identity(&folder).unwrap();
        assert_eq!(first.fingerprint(), again.fingerprint());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(folder.join(HOST_KEY)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_window_in_pixels_gives_its_cell() {
        let size = WindowSize { columns: 80, rows: 24, pixels: [640, 480] };
        assert_eq!(cell(size), Some([8, 20]));
        assert_eq!(cell(WindowSize::new(80, 24)), None);
        assert_eq!(screen(WindowSize::new(100_000, 0)), ScreenSize::new(u16::MAX, 1));
    }
}
