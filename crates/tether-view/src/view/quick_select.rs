//! Quick Select over the screen in view ([`crate::hints`]): letters on
//! every link, path, hash and address; typing a label copies what it is
//! on, and Shift with it opens a link. Escape, a key no label starts
//! with, or new output on screen leaves it.

use gpui::{Context, KeyDownEvent};
use tether_core::terminal::Link;

use super::{TerminalEvent, TerminalView};
use crate::hints::{self, Hint};

/// The labels up, and what has been typed of one.
pub(super) struct Picking {
    pub(super) hints: Vec<Hint>,
    typed: String,
}

impl TerminalView {
    /// Puts labels on what may be picked from the screen in view, or takes
    /// them away when they are up. `false` when there is nothing to pick.
    pub fn quick_select(&mut self, cx: &mut Context<Self>) -> bool {
        if self.picking.take().is_some() {
            self.full_redraw = true;
            cx.notify();
            return false;
        }
        let hints = self.pickable();
        if hints.is_empty() {
            return false;
        }
        self.picking = Some(Picking { hints, typed: String::new() });
        self.full_redraw = true;
        cx.notify();
        true
    }

    /// Whether labels are up.
    pub fn quick_selecting(&self) -> bool {
        self.picking.is_some()
    }

    /// Links first, then hashes and addresses no link covers; labelled
    /// from the bottom, where the newest output is.
    fn pickable(&self) -> Vec<Hint> {
        let Some(frame) = self.frame.as_ref() else { return Vec::new() };
        let mut found: Vec<(u16, u16, u16, String, Option<Link>)> = Vec::new();
        for (row, line) in frame.lines.iter().enumerate() {
            let Ok(row) = u16::try_from(row) else { break };
            let mut covered = 0;
            for start in hints::word_starts(line) {
                if start < covered {
                    continue;
                }
                let Some(link) = self.link_at_cell((row, start)) else { continue };
                let Some(span) = link.spans.iter().find(|span| span.row == row).copied() else {
                    continue;
                };
                covered = span.end;
                let first = link.spans.first().copied();
                let seen = found.iter().any(|(_, _, _, _, other)| {
                    other.as_ref().is_some_and(|other| other.spans.first().copied() == first)
                });
                if !seen {
                    found.push((row, span.start, span.end, link.text.clone(), Some(link)));
                }
            }
            for (start, end, text) in hints::tokens(line) {
                let overlaps = found
                    .iter()
                    .any(|(at, from, to, _, _)| *at == row && start < *to && *from < end);
                if !overlaps {
                    found.push((row, start, end, text, None));
                }
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let labels = hints::labels(found.len());
        found
            .into_iter()
            .zip(labels)
            .map(|((row, start, end, text, link), label)| Hint {
                label,
                row,
                start,
                end,
                text,
                link,
            })
            .collect()
    }

    /// A key while labels are up: `true` when it was theirs.
    pub(super) fn pick_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(picking) = self.picking.as_mut() else { return false };
        let key = event.keystroke.key.as_str();
        let letter = (key.len() == 1)
            .then(|| key.chars().next())
            .flatten()
            .filter(char::is_ascii_alphabetic)
            .map(|letter| letter.to_ascii_lowercase());
        let Some(letter) = letter.filter(|_| !event.keystroke.modifiers.platform) else {
            self.leave_picking(cx);
            return true;
        };
        picking.typed.push(letter);
        let typed = picking.typed.clone();
        let open = event.keystroke.modifiers.shift;
        if let Some(hint) = picking.hints.iter().find(|hint| hint.label == typed).cloned() {
            self.leave_picking(cx);
            match hint.link.filter(|_| open) {
                Some(link) => cx.emit(TerminalEvent::LinkActivated(link)),
                None => cx.emit(TerminalEvent::Picked(hint.text)),
            }
        } else if !picking.hints.iter().any(|hint| hint.label.starts_with(typed.as_str())) {
            self.leave_picking(cx);
        }
        true
    }

    pub(super) fn leave_picking(&mut self, cx: &mut Context<Self>) {
        if self.picking.take().is_some() {
            self.full_redraw = true;
            cx.notify();
        }
    }
}
