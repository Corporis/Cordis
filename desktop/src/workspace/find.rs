//! Find in the terminal in front: the host bar asks, its terminal looks.

use gpui::{Context, Window};
use tether_core::terminal::Found;

use super::Desktop;
use tether_desktop_core::split::PaneId;

impl Desktop {
    /// The host bar becomes a find field for the terminal in front, or
    /// takes the keyboard back if it already is one.
    pub(super) fn begin_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.shown().filter(|id| self.terminals.live(*id).is_some()) else {
            return;
        };
        if self.finding.is_some_and(|finding| finding != id) {
            self.end_find(window, cx);
        }
        self.finding = Some(id);
        self.chrome.update(cx, |view, cx| view.begin_find("", window, cx));
    }

    /// ⌘G and ⇧⌘G: the next match, or the field when there is no search.
    pub(super) fn find_step(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.finding else { return self.begin_find(window, cx) };
        let Some(pane) = self.terminals.live(id) else { return self.end_find(window, cx) };
        let found = pane.view.update(cx, |view, cx| view.find_step(older, cx));
        self.show_found(found, cx);
    }

    /// What the field holds now, looked for.
    pub(super) fn find_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(pane) = self.finding.and_then(|id| self.terminals.live(id)) else { return };
        let found = pane.view.update(cx, |view, cx| view.find(Some(text), cx));
        let found = (!text.is_empty()).then_some(found);
        self.chrome.update(cx, |view, cx| view.set_find_count(found.map(count), cx));
    }

    /// The search ends: its marks go, and the terminal has the keyboard.
    pub(super) fn end_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_finding(cx);
        window.focus(&self.focus, cx);
    }

    pub(super) fn stop_finding(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = self.finding.take().and_then(|id| self.terminals.live(id)) {
            pane.view.update(cx, |view, cx| view.find(None, cx));
        }
        self.chrome.update(cx, |view, cx| view.end_find(cx));
    }

    /// Output came while looking: the count follows it.
    pub(super) fn found_changed(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self.finding != Some(id) {
            return;
        }
        let Some(pane) = self.terminals.live(id) else { return };
        let found = pane.view.read(cx).found();
        self.show_found(found, cx);
    }

    /// Another terminal came in front, or the one searched went: the
    /// search was that one's.
    pub(super) fn follow_find(&mut self, cx: &mut Context<Self>) {
        if self.finding.is_some_and(|id| self.shown() != Some(id)) {
            self.stop_finding(cx);
        }
    }

    fn show_found(&mut self, found: Found, cx: &mut Context<Self>) {
        let empty = self.chrome.read(cx).finding.as_ref().is_some_and(|f| f.count.is_none());
        let count = (!empty || found.total > 0).then(|| count(found));
        self.chrome.update(cx, |view, cx| view.set_find_count(count, cx));
    }
}

/// The chosen match from 1 — the newest first — and how many.
fn count(found: Found) -> (usize, usize) {
    (found.chosen.map_or(0, |chosen| chosen + 1), found.total)
}
