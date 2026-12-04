//! What a server says before its SSH identification line.
//!
//! RFC 4253 §4.2 lets a server send lines of text before `SSH-2.0-…`, and
//! OpenSSH uses them to turn a connection away: "Exceeded MaxStartups", or a
//! site's own "Access to the system has been closed". The protocol library
//! reads past them; this stream keeps a copy as they go by, so a handshake
//! that ends there can say what the server said instead of only that it
//! closed.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The most of a greeting kept. A site's notice is a few lines; anything
/// past this is a server sending noise, and none of it is shown.
const KEPT: usize = 2048;
/// The most of a greeting a person is shown.
const SHOWN: usize = 400;

/// The text read before the identification line, shared with whoever
/// reports the handshake's outcome.
#[derive(Clone, Default)]
pub(crate) struct Heard(Arc<Mutex<Record>>);

#[derive(Default)]
struct Record {
    bytes: Vec<u8>,
    /// The identification line has arrived: nothing after it is a greeting.
    done: bool,
}

impl Heard {
    fn record(&self, read: &[u8]) {
        let mut heard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if heard.done {
            return;
        }
        let room = KEPT.saturating_sub(heard.bytes.len());
        heard.bytes.extend_from_slice(&read[..read.len().min(room)]);
        if identification_at(&heard.bytes).is_some() || heard.bytes.len() >= KEPT {
            heard.done = true;
        }
    }

    /// The server identified itself: whatever failed after that was not
    /// the server turning the connection away.
    pub(crate) fn identified(&self) -> bool {
        identification_at(&self.0.lock().unwrap_or_else(PoisonError::into_inner).bytes).is_some()
    }

    /// What the server said before identifying itself, made safe to show:
    /// printable text only, its lines joined, cut to a length a dialog can
    /// carry. `None` when it said nothing first.
    pub(crate) fn said(&self) -> Option<String> {
        let heard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = identification_at(&heard.bytes).unwrap_or(heard.bytes.len());
        let text = String::from_utf8_lossy(&heard.bytes[..before]);
        let lines: Vec<String> = text
            .lines()
            .map(|line| line.chars().filter(|c| !c.is_control()).collect::<String>())
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect();
        let said = lines.join(" ");
        if said.is_empty() {
            return None;
        }
        if said.chars().count() <= SHOWN {
            return Some(said);
        }
        let cut: String = said.chars().take(SHOWN).collect();
        Some(format!("{}…", cut.trim_end()))
    }
}

/// Where the identification line starts: at the beginning, or after a
/// line feed.
fn identification_at(bytes: &[u8]) -> Option<usize> {
    if bytes.starts_with(b"SSH-") {
        return Some(0);
    }
    bytes.windows(5).position(|window| window == b"\nSSH-").map(|at| at + 1)
}

/// `inner`, read through, with what arrives before the identification line
/// kept in `heard`.
pub(crate) struct Listening<S> {
    inner: S,
    heard: Heard,
}

impl<S> Listening<S> {
    pub(crate) fn new(inner: S) -> (Self, Heard) {
        let heard = Heard::default();
        (Self { inner, heard: heard.clone() }, heard)
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Listening<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = polled {
            let read = &buf.filled()[before..];
            if !read.is_empty() {
                self.heard.record(read);
            }
        }
        polled
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Listening<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(chunks: &[&[u8]]) -> Heard {
        let heard = Heard::default();
        for chunk in chunks {
            heard.record(chunk);
        }
        heard
    }

    #[test]
    fn a_notice_before_the_identification_is_what_the_server_said() {
        let notice = heard(&[
            b"Access to the system has been closed for security reasons. For more information see:\r\n",
            b"https://example.org/service-breaks/\r\n\r\n",
        ]);
        assert_eq!(
            notice.said().as_deref(),
            Some(
                "Access to the system has been closed for security reasons. \
                 For more information see: https://example.org/service-breaks/"
            )
        );
    }

    #[test]
    fn only_what_comes_before_the_identification_counts() {
        let split = heard(&[b"Exceeded Max", b"Startups\r\nSS", b"H-2.0-OpenSSH_9.6\r\nkex"]);
        assert_eq!(split.said().as_deref(), Some("Exceeded MaxStartups"));
        assert_eq!(heard(&[b"SSH-2.0-OpenSSH_9.6\r\n"]).said(), None);
        assert_eq!(heard(&[]).said(), None);
    }

    #[test]
    fn what_is_shown_is_printable_and_short() {
        let hostile = heard(&[b"\x1b]0;owned\x07Closed\x1b[2J\r\n"]);
        assert_eq!(hostile.said().as_deref(), Some("]0;ownedClosed[2J"));
        let long = heard(&[&[b'a'; 3000]]);
        let said = long.said().unwrap();
        assert_eq!(said.chars().count(), SHOWN + 1);
        assert!(said.ends_with('…'));
    }
}
