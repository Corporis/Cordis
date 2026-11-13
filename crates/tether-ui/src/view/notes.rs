//! Notes a plugin asked the host to show, stacked at the window's top
//! right (`PluginNoteStack`): the newest first, four at most, each gone
//! after six seconds or when dismissed. A click on one opens its plugin.
//!
//! The text is the plugin's; the chrome adds no words of its own. The
//! terminal's surface covers this rect and has to leave it clear
//! ([`notes_frame`]).

use std::time::Duration;

use gpui::{ClickEvent, Context, Stateful, div, prelude::*, px};

use super::{ChromeEvent, ChromeView};
use crate::icons::{Icon, Style, icon};
use crate::paint::{DETAIL_LINE, TITLE_LINE, hit, named, paint, tip};
use crate::{Chrome, Rect};

/// How many notes stand at once.
const KEPT: usize = 4;
/// How long one stays (`PluginNoteStack.stays`).
const STAYS: Duration = Duration::from_secs(6);
/// `UIStyle.menuWidth`.
const WIDTH: f32 = 340.0;
/// What a plugin said, and which plugin a click opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The plugin's name; empty draws no line for it.
    pub source: String,
    pub title: String,
    pub body: String,
    /// The plugin a click opens; empty for a note nothing opens.
    pub plugin: String,
}

impl Note {
    /// A card's height: the name, the title, and two lines of body when there is one.
    fn height(&self) -> f32 {
        let source = if self.source.is_empty() { 0.0 } else { DETAIL_LINE + Chrome::SPACE_TIGHT };
        let body = if self.body.is_empty() { 0.0 } else { Chrome::SPACE_TIGHT + 2.0 * DETAIL_LINE };
        2.0 * Chrome::SPACE_GROUP + source + TITLE_LINE + body
    }
}

/// The notes on screen, newest first.
#[derive(Default)]
pub struct Notes {
    shown: Vec<(u64, Note)>,
    next: u64,
}

impl Notes {
    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    fn insert(&mut self, note: Note) -> u64 {
        self.next += 1;
        self.shown.insert(0, (self.next, note));
        self.shown.truncate(KEPT);
        self.next
    }

    fn remove(&mut self, id: u64) -> bool {
        let before = self.shown.len();
        self.shown.retain(|(shown, _)| *shown != id);
        self.shown.len() != before
    }
}

/// Where the stack paints in a window `width` wide, or `None` when there is none.
pub fn notes_frame(width: f32, notes: &Notes) -> Option<Rect> {
    if notes.shown.is_empty() {
        return None;
    }
    let cards: f32 = notes.shown.iter().map(|(_, note)| note.height()).sum();
    let gaps = (notes.shown.len() - 1) as f32 * Chrome::SPACE_SMALL;
    let card = WIDTH.min((width - 2.0 * Chrome::SPACE_GROUP).max(0.0));
    Some(Rect {
        x: width - Chrome::SPACE_GROUP - card,
        y: Chrome::TAB + Chrome::SPACE_GROUP,
        width: card,
        height: cards + gaps,
    })
}

impl ChromeView {
    /// Shows `note` on top of the stack until it times out or is dismissed.
    pub fn post_note(&mut self, note: Note, cx: &mut Context<Self>) {
        let id = self.notes.insert(note);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STAYS).await;
            let _ = this.update(cx, |this, cx| this.dismiss_note(id, cx));
        })
        .detach();
        cx.notify();
    }

    fn dismiss_note(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.notes.remove(id) {
            cx.notify();
        }
    }
}

pub(super) fn note_stack(view: &ChromeView, cx: &mut Context<ChromeView>) -> Option<gpui::Div> {
    let frame = notes_frame(view.workspace.width, &view.notes)?;
    let cards: Vec<_> = view
        .notes
        .shown
        .iter()
        .enumerate()
        .map(|(row, (id, note))| card(view, row, *id, note, frame.width, cx))
        .collect();
    Some(
        div()
            .debug_selector(|| "notes".to_owned())
            .absolute()
            .occlude()
            .left(px(frame.x))
            .top(px(frame.y))
            .w(px(frame.width))
            .flex()
            .flex_col()
            .gap(px(Chrome::SPACE_SMALL))
            .children(cards),
    )
}

fn card(
    view: &ChromeView,
    row: usize,
    id: u64,
    note: &Note,
    width: f32,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    let plugin = note.plugin.clone();
    div()
        .id(("note", id as usize))
        .debug_selector(move || format!("note-{row}"))
        .flex()
        .flex_row()
        .items_start()
        .gap(px(Chrome::SPACE_INLINE))
        .w(px(width))
        .h(px(note.height()))
        .p(px(Chrome::SPACE_GROUP))
        .rounded(px(Chrome::POPOVER_RADIUS))
        .bg(view.popover_fill())
        .border_1()
        .border_color(paint(ink.separator, ink.separator_alpha))
        .when(!plugin.is_empty(), |card| {
            card.cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.dismiss_note(id, cx);
                this.send(ChromeEvent::OpenNote(plugin.clone()), cx);
            }))
        })
        .child(note_text(view, note))
        .child(dismiss(view, row, id, cx))
}

fn note_text(view: &ChromeView, note: &Note) -> gpui::Div {
    let ink = view.ink;
    let line = |text: &str, size: f32, height: f32, bright: bool, lines: usize| {
        named(&ink, text, size, false, bright)
            .min_w(px(0.0))
            .max_h(px(height * lines as f32))
            .overflow_hidden()
            .when(lines == 1, |line| line.truncate())
    };
    div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(Chrome::SPACE_TIGHT))
        .when(!note.source.is_empty(), |text| {
            text.child(line(&note.source, Chrome::DETAIL, DETAIL_LINE, false, 1))
        })
        .child(line(&note.title, Chrome::TITLE, TITLE_LINE, true, 1))
        .when(!note.body.is_empty(), |text| {
            text.child(line(&note.body, Chrome::DETAIL, DETAIL_LINE, false, 2))
        })
}

/// The ✕, named on hover.
fn dismiss(
    view: &ChromeView,
    row: usize,
    id: u64,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    hit(
        ("dismiss-note", id as usize),
        "dismiss-note",
        false,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.dismiss_note(id, cx);
        }),
    )
    .debug_selector(move || format!("dismiss-note-{row}"))
    .aria_label("Dismiss")
    .tooltip(tip("Dismiss".to_owned(), ink))
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .size(px(Chrome::ICON))
    .child(icon(
        view.symbols.as_deref(),
        Icon::Close,
        Style::Symbol,
        ink.subtle,
        ink.subtle_alpha,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(title: &str) -> Note {
        Note {
            source: "Ports".into(),
            title: title.into(),
            body: String::new(),
            plugin: "ports".into(),
        }
    }

    #[test]
    fn four_notes_stand_newest_first() {
        let mut notes = Notes::default();
        let first = notes.insert(note("1"));
        for title in ["2", "3", "4", "5"] {
            notes.insert(note(title));
        }
        let titles: Vec<_> = notes.shown.iter().map(|(_, note)| note.title.as_str()).collect();
        assert_eq!(titles, ["5", "4", "3", "2"]);
        assert!(!notes.remove(first));
        let frame = notes_frame(1100.0, &notes).expect("frame");
        assert_eq!(frame.x, 1100.0 - 8.0 - 340.0);
        assert_eq!(frame.height, 4.0 * note("x").height() + 3.0 * Chrome::SPACE_SMALL);
        assert!(notes_frame(1100.0, &Notes::default()).is_none());
    }
}
