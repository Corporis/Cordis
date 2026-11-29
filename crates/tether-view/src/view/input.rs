//! Keys and the input method, as the Mac `KeyCaptureView` is their client.
//!
//! A key goes to the terminal as `keys` maps it. Text the input method
//! commits is typed, as a key with that text. Text it is still composing is
//! kept here and drawn at the cursor, not sent: a candidate has not been
//! chosen. Its candidates open at the cursor's cell.

use std::ops::Range;

use gpui::{
    Bounds, Context, EntityInputHandler, KeyDownEvent, Keystroke, Pixels, UTF16Selection, Window,
    point, px, size,
};
use tether_core::terminal::{Input, Modifiers};

use super::TerminalView;
use crate::keys::{self, Stroke};

impl TerminalView {
    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = &self.marked;
        let bytes = byte_offset(marked, range.start)..byte_offset(marked, range.end);
        *adjusted = Some(utf16_offset(marked, bytes.start)..utf16_offset(marked, bytes.end));
        Some(self.marked[bytes].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.utf16_len();
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.utf16_len())
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.set_marked("");
    }

    /// `insertText`: what the input method committed is typed.
    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_marked("");
        if !text.is_empty() {
            self.type_input(Input::typed(text, Modifiers::NONE), cx);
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
