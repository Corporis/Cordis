//! What a program asks a person's attention for — the bell, a desktop
//! notification (OSC 9, OSC 777) — and the progress it reports (OSC 9;4).
//!
//! The far side is untrusted: its words are kept printable and short, and
//! only so many wait to be taken, so a flood costs nothing.

/// The most notices kept between takes; older ones are dropped first.
const KEPT: usize = 8;
/// The most characters of a title or body kept.
const LONGEST: usize = 256;

/// A program asked for attention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// BEL.
    Bell,
    /// A desktop notification. `title` is empty when the program gave none.
    Message { title: String, body: String },
    /// A command ended, after running this long: the shell's prompt came
    /// back (OSC 133 marks). Only from a shell that marks its prompts; a
    /// frontend chooses which are worth saying.
    Finished(std::time::Duration),
}

/// Work a program says it is doing (OSC 9;4), until it says it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// This much of 100 is done.
    Part(u8),
    /// Going, with no measure of how far.
    Going,
    /// It failed, at this much if it said.
    Failed(Option<u8>),
    /// It is paused, at this much if it said.
    Paused(Option<u8>),
}

/// The notices waiting to be taken.
#[derive(Debug, Default)]
pub(crate) struct Notices(Vec<Notice>);

impl Notices {
    pub(crate) fn bell(&mut self) {
        // A run of bells is one: nobody needs to hear each.
        if self.0.last() != Some(&Notice::Bell) {
            self.push(Notice::Bell);
        }
    }

    pub(crate) fn message(&mut self, title: &str, body: &str) {
        let (title, body) = (clean(title), clean(body));
        if title.is_empty() && body.is_empty() {
            return;
        }
        self.push(Notice::Message { title, body });
    }

    pub(crate) fn finished(&mut self, took: std::time::Duration) {
        self.push(Notice::Finished(took));
    }

    pub(crate) fn take(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.0)
    }

    fn push(&mut self, notice: Notice) {
        if self.0.len() == KEPT {
            self.0.remove(0);
        }
        self.0.push(notice);
    }
}

/// The engine's report as a [`Progress`]; `None` when the work is over.
pub(crate) fn progress(
    state: ghostty_vt::terminal::ProgressState,
    part: Option<u8>,
) -> Option<Progress> {
    use ghostty_vt::terminal::ProgressState;
    let part = part.map(|part| part.min(100));
    match state {
        ProgressState::Remove => None,
        ProgressState::Set => Some(Progress::Part(part.unwrap_or(0))),
        ProgressState::Indeterminate => Some(Progress::Going),
        ProgressState::Error => Some(Progress::Failed(part)),
        ProgressState::Pause => Some(Progress::Paused(part)),
    }
}

/// Printable, on one line, and no longer than [`LONGEST`].
fn clean(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() <= LONGEST {
        return line;
    }
    let cut: String = line.chars().take(LONGEST).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bells_in_a_row_are_one_and_the_oldest_go_first() {
        let mut notices = Notices::default();
        notices.bell();
        notices.bell();
        assert_eq!(notices.take(), [Notice::Bell]);
        for n in 0..KEPT + 2 {
            notices.message("", &format!("n{n}"));
        }
        let kept = notices.take();
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept[0], Notice::Message { title: String::new(), body: "n2".into() });
    }

    #[test]
    fn words_from_the_far_side_are_printable_and_short() {
        assert_eq!(clean("\x1b[2Jdone\r\n\tnow"), "[2Jdone now");
        let long = clean(&"a".repeat(1000));
        assert_eq!(long.chars().count(), LONGEST + 1);
        let mut notices = Notices::default();
        notices.message(" ", "\n");
        assert!(notices.take().is_empty());
    }
}
