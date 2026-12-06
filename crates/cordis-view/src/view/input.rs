//! Keys and the input method, as the Mac `KeyCaptureView` is their client.
//!
//! A key goes to the terminal as `keys` maps it. Text the input method
//! commits is typed, as a key with that text. Text it is still composing is
//! kept here and drawn at the cursor, not sent: a candidate has not been
//! chosen. Its candidates open at the cursor's cell.

use std::ops::Range;

use cordis_core::terminal::{Input, Key, Modifiers};
use gpui::{
    Bounds, Context, EntityInputHandler, KeyDownEvent, Keystroke, Pixels, UTF16Selection, Window,
    point, px, size,
};

use super::TerminalView;
use crate::keys::{self, Stroke};

impl TerminalView {
    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pick_key(event, cx) {
            cx.stop_propagation();
            return;
        }
        if let Some(input) = keys::input(stroke(&event.keystroke)) {
            self.type_input(input, cx);
            cx.stop_propagation();
        }
    }

    fn set_marked(&mut self, marked: &str) {
        if self.marked == marked {
            return;
        }
        self.marked = marked.to_owned();
        if let (Some(caret), Some(row)) = (self.caret(), self.grid.line_points()) {
            self.layer.preedit(&self.marked, caret, row, self.grid.scale);
        }
    }

    fn utf16_len(&self) -> usize {
        self.marked.encode_utf16().count()
    }

    /// The text the input method edits: the anchor, then what it is
    /// composing.
    fn document(&self) -> String {
        format!("{ANCHOR}{}", self.marked)
    }
}

/// Before the composing text, on a touch screen: a character for the
/// software keyboard's delete key to take, which is how its Backspace
/// reaches the terminal — with nothing to delete, the keyboard sends
/// nothing. A Mac's keys arrive as keys, so there it is nothing.
const ANCHOR: &str = if cfg!(target_os = "ios") { " " } else { "" };
/// Whether letting go of the mark commits it: a touch screen's keyboard.
const UNMARK_COMMITS: bool = cfg!(target_os = "ios");

/// The anchor's length, in UTF-16.
const ANCHORED: usize = ANCHOR.len();

/// Whether the software keyboard up now composes what it types — pinyin,
/// kana, hangul — rather than committing each letter. Its correction is
/// where its candidates live: any field turning correction off for its
/// own reasons keeps it on for such a keyboard.
pub fn composing_keyboard() -> bool {
    composes(crate::platform::keyboard_language().as_deref())
}

/// Whether a keyboard in `language` composes what it types.
fn composes(language: Option<&str>) -> bool {
    let Some(language) = language else { return false };
    let language = language.to_ascii_lowercase();
    ["zh", "ja", "ko"].iter().any(|prefix| language.starts_with(prefix))
}

/// Whether an edit of `range` takes the anchor: the delete key pressed.
#[cfg(target_os = "ios")]
fn takes_anchor(range: Option<Range<usize>>) -> bool {
    range.is_some_and(|range| range.start < ANCHORED)
}

#[cfg(not(target_os = "ios"))]
fn takes_anchor(_: Option<Range<usize>>) -> bool {
    false
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let document = self.document();
        let bytes = byte_offset(&document, range.start)..byte_offset(&document, range.end);
        *adjusted = Some(utf16_offset(&document, bytes.start)..utf16_offset(&document, bytes.end));
        Some(document[bytes].to_owned())
    }

    /// The whole text: without it a touch screen's keyboard does not come up.
    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(ANCHORED + self.utf16_len())
    }

    /// Typed at a prompt: nothing to capitalise, correct or suggest — but a
    /// keyboard that composes keeps correction, which is where its candidate
    /// bar lives, or pinyin has nowhere to put a character.
    fn text_input_configuration(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> gpui::TextInputConfiguration {
        gpui::TextInputConfiguration {
            autocorrect: composing_keyboard(),
            autocapitalize: gpui::Autocapitalize::None,
            suggestions: false,
            input_action: gpui::TextInputAction::Unspecified,
        }
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = ANCHORED + self.utf16_len();
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| ANCHORED..ANCHORED + self.utf16_len())
    }

    /// The mark let go. A phone's Chinese keyboard confirms a word this way,
    /// with no `insertText` after it, so there the word is what was typed;
    /// a Mac's input method commits with `insertText`, and its unmark
    /// discards, as the Mac key capture did.
    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let marked = self.marked.clone();
        self.set_marked("");
        if UNMARK_COMMITS && !marked.is_empty() {
            self.type_input(Input::typed(&marked, Modifiers::NONE), cx);
        }
    }

    /// `insertText`: what the input method committed is typed. A
    /// keyboard's return is the Return key, and its delete taking the
    /// anchor is Backspace.
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composing = !self.marked.is_empty();
        self.set_marked("");
        match text {
            "" if !composing && takes_anchor(range) => {
                self.type_input(Input::key(Key::Backspace), cx)
            }
            "" => {}
            "\n" | "\r" => self.type_input(Input::key(Key::Enter), cx),
            text => self.type_input(Input::typed(text, Modifiers::NONE), cx),
        }
    }

    /// `setMarkedText`.
    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _selected: Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.set_marked(text);
    }

    /// `firstRect`: the cursor's cell.
    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        _element: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let caret = self.caret()?;
        let origin = self.bounds.origin;
        Some(Bounds::new(
            point(origin.x + px(caret.x), origin.y + px(caret.y)),
            size(px(caret.width), px(caret.height)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// The key as the terminal encodes it.
fn stroke(keystroke: &Keystroke) -> Stroke<'_> {
    let modifiers = keystroke.modifiers;
    Stroke {
        key: &keystroke.key,
        key_char: keystroke.key_char.as_deref(),
        shift: modifiers.shift,
        alt: modifiers.alt,
        control: modifiers.control,
        platform: modifiers.platform,
    }
}

/// A UTF-16 offset into `text`, as a byte offset. An offset inside a
/// character moves to that character's end, as GPUI's own text input does.
fn byte_offset(text: &str, utf16: usize) -> usize {
    let mut counted = 0;
    for (index, character) in text.char_indices() {
        if counted >= utf16 {
            return index;
        }
        counted += character.len_utf16();
    }
    text.len()
}

fn utf16_offset(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keyboard_that_composes_keeps_its_candidates() {
        for language in ["zh-Hans", "zh-Hant", "ja-JP", "ko-KR"] {
            assert!(composes(Some(language)), "{language}");
        }
        for language in ["en-US", "de-DE", "emoji"] {
            assert!(!composes(Some(language)), "{language}");
        }
        assert!(!composes(None), "a hardware keyboard, or a Mac");
    }

    #[test]
    fn an_offset_inside_a_character_moves_to_its_end() {
        let text = "a😀b";
        assert_eq!(byte_offset(text, 0), 0);
        assert_eq!(byte_offset(text, 1), 1);
        // Half of the emoji's surrogate pair is the whole emoji.
        assert_eq!(byte_offset(text, 2), 5);
        assert_eq!(byte_offset(text, 3), 5);
        assert_eq!(byte_offset(text, 9), text.len());
        assert_eq!(utf16_offset(text, 5), 3);
        assert_eq!(utf16_offset(text, text.len()), 4);
    }

    #[test]
    fn a_keystroke_maps_as_the_terminal_encodes_it() {
        let keystroke = Keystroke::parse("ctrl-c").unwrap();
        let input = keys::input(stroke(&keystroke)).unwrap();
        assert!(matches!(input, Input::Key { modifiers: Modifiers { control: true, .. }, .. }));
        assert!(keys::input(stroke(&Keystroke::parse("cmd-v").unwrap())).is_none());
    }
}
