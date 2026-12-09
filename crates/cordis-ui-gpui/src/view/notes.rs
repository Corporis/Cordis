//! Notices a plugin asked the host to show in the window (`Host::notice`),
//! stacked at the window's top right: the newest first, four at most, each
//! gone after six seconds or when dismissed. A click on one opens its plugin
//! and hands it the notice's activation. They are not the system's
//! notifications, which Cordis never doubles here. Each is drawn as a menu
//! ([`crate::menu`]), so it looks like the host picker and plugin lists.
//!
//! The text is the plugin's; the chrome adds no words of its own. The
//! terminal's surface covers this rect and has to leave it clear
//! ([`notes_frame`]).

use std::time::Duration;

use gpui::{ClickEvent, Context, Stateful, div, prelude::*, px};

use super::{ChromeEvent, ChromeView, Ink};
use crate::icons::{Icon, Style, icon};
use crate::menu::{
    MENU_ROW, MenuText, menu_action, menu_frame, menu_height, menu_row, menu_text, menu_text_height,
};
use cordis_ui::{Chrome, Rect};

/// How many notes stand at once.
const KEPT: usize = 4;
/// How long one stays (`PluginNoteStack.stays`).
const STAYS: Duration = Duration::from_secs(6);
/// A menu's width.
const WIDTH: f32 = 340.0;
const TOP: f32 = Chrome::TAB + Chrome::SPACE_GROUP;
/// The body wraps to this many lines before it is cut short.
const BODY_LINES: usize = 2;
/// What a plugin said, and which plugin a click opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The plugin's name; empty draws no line for it.
    pub source: String,
    pub title: String,
    pub body: String,
    /// The plugin a click opens; empty for a note nothing opens.
    pub plugin: String,
    /// Handed to that plugin when the note is clicked.
    pub activation: Option<String>,
}

impl Note {
    /// A card's height: the menu's frame and padding round one row that
    /// holds the name, the title, and two lines of body when there is one.
    fn height(&self) -> f32 {
        let source = if self.source.is_empty() {
            0.0
        } else {
            menu_text_height(MenuText::Detail, 1) + Chrome::SPACE_TIGHT
        };
        let body = if self.body.is_empty() {
            0.0
        } else {
            Chrome::SPACE_TIGHT + menu_text_height(MenuText::Detail, BODY_LINES)
        };
        let text = (source + menu_text_height(MenuText::Title, 1) + body).max(MENU_ROW);
        menu_height(text + 2.0 * Chrome::SPACE_SMALL, false, false, f32::INFINITY)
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
    note_layout(width, f32::INFINITY, notes).map(|(frame, _)| frame)
}

/// Fit whole cards, newest first, above the bottom edge of the usable area.
fn note_layout(width: f32, bottom: f32, notes: &Notes) -> Option<(Rect, usize)> {
    let mut height = 0.0;
    let mut count = 0;
    for (_, note) in &notes.shown {
        let gap = if count == 0 { 0.0 } else { Chrome::SPACE_SMALL };
        let next = height + gap + note.height();
        if TOP + next > bottom {
            break;
        }
        height = next;
        count += 1;
    }
    if count == 0 {
        return None;
    }
    let card = WIDTH.min((width - 2.0 * Chrome::SPACE_GROUP).max(0.0));
    Some((Rect { x: width - Chrome::SPACE_GROUP - card, y: TOP, width: card, height }, count))
}

fn note_bottom(height: f32) -> f32 {
    if cfg!(windows) { height - Chrome::STATUS - Chrome::SPACE_GROUP } else { f32::INFINITY }
}

/// Each painted card's bounds in window points.
#[cfg(windows)]
pub fn note_card_frames(width: f32, height: f32, notes: &Notes) -> impl Iterator<Item = Rect> + '_ {
    note_layout(width, note_bottom(height), notes).into_iter().flat_map(|(frame, count)| {
        notes.shown[..count].iter().scan(frame.y, move |top, (_, note)| {
            let card = Rect { y: *top, height: note.height(), ..frame };
            *top += card.height + Chrome::SPACE_SMALL;
            Some(card)
        })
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
    let (frame, count) =
        note_layout(view.workspace.width, note_bottom(view.workspace.height), &view.notes)?;
    let cards: Vec<_> = view.notes.shown[..count]
        .iter()
        .enumerate()
        .map(|(row, (id, note))| card(view, row, *id, note, frame.width, cx))
        .collect();
    Some(
        div()
            .debug_selector(|| "notes".to_owned())
            .absolute()
            .when(!cfg!(windows), |stack| stack.occlude())
            .left(px(frame.x))
            .top(px(frame.y))
            .w(px(frame.width))
            .flex()
            .flex_col()
            .gap(px(Chrome::SPACE_SMALL))
            .children(cards),
    )
}

/// One note: a menu holding one row, so it is drawn as the host picker and
/// a plugin's list are, in the same frame, fill, type and controls.
fn card(
    view: &ChromeView,
    row: usize,
    id: u64,
    note: &Note,
    width: f32,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.chrome_ink(cx);
    let plugin = note.plugin.clone();
    let activation = note.activation.clone();
    let opens = !plugin.is_empty();
    let line = menu_row(
        ("note", id as usize),
        "note",
        false,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.dismiss_note(id, cx);
            if !plugin.is_empty() {
                this.send(ChromeEvent::OpenNote(plugin.clone(), activation.clone()), cx);
            }
        }),
    )
    .debug_selector(move || format!("note-{row}"))
    .items_start()
    .py(px(Chrome::SPACE_SMALL))
    .when(opens, |line| line.cursor_pointer())
    .child(note_text(ink, note))
    .child(dismiss(view, row, id, cx));
    menu_frame(ink, view.popover_fill(cx))
        .w(px(width))
        .h(px(note.height()))
        .child(div().size_full().p(px(Chrome::SPACE_SMALL)).child(line))
}

fn note_text(ink: Ink, note: &Note) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(Chrome::SPACE_TIGHT))
        .when(!note.source.is_empty(), |text| {
            text.child(menu_text(ink, &note.source, MenuText::Detail, 1))
        })
        .child(menu_text(ink, &note.title, MenuText::Title, 1))
        .when(!note.body.is_empty(), |text| {
            text.child(menu_text(ink, &note.body, MenuText::Detail, BODY_LINES))
        })
}

/// The ✕, named on hover: the footer button of every menu.
fn dismiss(
    view: &ChromeView,
    row: usize,
    id: u64,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.chrome_ink(cx);
    menu_action(
        ("dismiss-note", id as usize),
        "dismiss-note",
        "Dismiss",
        icon(view.symbols.as_deref(), Icon::Close, Style::Symbol, ink.subtle, ink.subtle_alpha),
        true,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| this.dismiss_note(id, cx)),
    )
    .debug_selector(move || format!("dismiss-note-{row}"))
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
            activation: None,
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
        #[cfg(windows)]
        {
            let cards: Vec<_> = note_card_frames(1100.0, 700.0, &notes).collect();
            assert_eq!(cards.len(), 4);
            assert_eq!(cards[0].y, frame.y);
            assert_eq!(cards[3].y + cards[3].height, frame.y + frame.height);
            for pair in cards.windows(2) {
                assert_eq!(pair[0].y + pair[0].height + Chrome::SPACE_SMALL, pair[1].y);
            }
        }
    }
}
