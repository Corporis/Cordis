//! Keys and the input method, as the Mac `KeyCaptureView` is their client.
//!
//! A key goes to the terminal as `keys` maps it. Text the input method
//! commits is typed, as a key with that text. Text it is still composing is
//! kept here and drawn at the cursor, not sent: a candidate has not been
//! chosen. Its candidates open at the cursor's cell.

use std::ops::Range;

use cordis_core::terminal::{Input, Key, KeyAction, Modifiers};
use gpui::{
    Bounds, Context, EntityInputHandler, KeyDownEvent, KeyUpEvent, Keystroke, Pixels,
    UTF16Selection, Window, point, px, size,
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
        #[cfg(windows)]
        if route_native_text(event, prefers_native_text(event), &mut self.native_text_pending) {
            return;
        }
        let action = if event.is_held { KeyAction::Repeat } else { KeyAction::Press };
        if let Some(input) = keys::input(stroke(&event.keystroke, action), self.option_as_meta) {
            self.type_input(input, cx);
            cx.stop_propagation();
        }
    }

    /// A key coming up: news only to a program that asked the Kitty
    /// protocol to report releases, and nothing on the wire otherwise.
    pub(super) fn key_up(
        &mut self,
        event: &KeyUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stroke = stroke(&event.keystroke, KeyAction::Release);
        if let Some(input) = keys::input(stroke, self.option_as_meta) {
            self.type_input(input, cx);
        }
    }

    /// A modifier key going down or up, while this view has the keyboard:
    /// a key of its own to a program that asked for every key.
    pub(super) fn modifier_keys(
        &mut self,
        held: gpui::Modifiers,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let now = Modifiers { shift: held.shift, alt: held.alt, control: held.control };
        let before = std::mem::replace(&mut self.held, now);
        if !self.focus.is_focused(window) {
            return;
        }
        for input in keys::modifier_keys(before, now) {
            self.type_input(input, cx);
        }
    }

    fn set_marked(&mut self, marked: &str, _cx: &mut Context<Self>) {
        if self.marked == marked {
            return;
        }
        self.marked = marked.to_owned();
        #[cfg(windows)]
        {
            self.marked_selection = marked_selection(marked, None);
            _cx.notify();
        }
        #[cfg(not(windows))]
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

/// Whether the window should leave this key to the native text handler.
/// A Windows layout can report AltGr as Ctrl+Alt, so check the right Alt
/// key before treating such a chord as composed text.
#[cfg(windows)]
pub fn prefers_native_text(event: &KeyDownEvent) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_RMENU};

    windows_prefers_text(event, || {
        // SAFETY: this reads the current GUI thread's key state for this event.
        unsafe { GetKeyState(i32::from(VK_RMENU)) < 0 }
    })
}

#[cfg(not(windows))]
pub fn prefers_native_text(_: &KeyDownEvent) -> bool {
    false
}

#[cfg(windows)]
fn windows_prefers_text(event: &KeyDownEvent, right_alt: impl FnOnce() -> bool) -> bool {
    let m = event.keystroke.modifiers;
    event.prefer_character_input && (!(m.control && m.alt) || right_alt())
}

#[cfg(windows)]
fn route_native_text(event: &KeyDownEvent, preferred: bool, pending: &mut bool) -> bool {
    let m = event.keystroke.modifiers;
    let plain_text = !m.control && !m.alt && !m.platform && event.keystroke.key_char.is_some();
    if preferred || (*pending && plain_text) {
        // The layout consumes the second key when its character message is delivered.
        *pending = true;
        return true;
    }
    false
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
        #[cfg(windows)]
        if !self.marked.is_empty() {
            return Some(UTF16Selection { range: self.marked_selection.clone(), reversed: false });
        }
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
        self.set_marked("", cx);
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
        #[cfg(windows)]
        {
            self.native_text_pending = false;
        }
        let composing = !self.marked.is_empty();
        self.set_marked("", cx);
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
        cx: &mut Context<Self>,
    ) {
        self.set_marked(text, cx);
        #[cfg(windows)]
        {
            let selection = marked_selection(text, _selected);
            if self.marked_selection != selection {
                self.marked_selection = selection;
                cx.notify();
            }
        }
    }

    /// `firstRect`: the cursor's cell.
    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        _element: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        #[cfg(windows)]
        if !self.marked.is_empty()
            && let Some(preedit) = self.painted_preedit
        {
            return Some(preedit.caret);
        }
        let caret = self.caret()?;
        let origin = self.bounds.origin;
        let bounds = Bounds::new(
            point(origin.x + px(caret.x), origin.y + px(caret.y)),
            size(px(caret.width), px(caret.height)),
        );
        #[cfg(windows)]
        let bounds = super::windows_preedit::align_ime_caret(bounds, _window.scale_factor());
        Some(bounds)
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
fn stroke(keystroke: &Keystroke, action: KeyAction) -> Stroke<'_> {
    let modifiers = keystroke.modifiers;
    let (left_alt, right_alt) =
        if modifiers.alt { crate::platform::option_sides() } else { (false, false) };
    Stroke {
        key: &keystroke.key,
        key_char: keystroke.key_char.as_deref(),
        shift: modifiers.shift,
        alt: modifiers.alt,
        left_alt,
        right_alt,
        control: modifiers.control,
        platform: modifiers.platform,
        action,
    }
}

/// A UTF-16 offset into `text`, as a byte offset. An offset inside a
/// character moves to that character's end, as GPUI's own text input does.
pub(super) fn byte_offset(text: &str, utf16: usize) -> usize {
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

#[cfg(windows)]
fn marked_selection(text: &str, selection: Option<Range<usize>>) -> Range<usize> {
    let Some(selection) = selection else {
        let end = text.encode_utf16().count();
        return end..end;
    };
    let boundary = |offset| utf16_offset(text, byte_offset(text, offset));
    let (start, end) = (boundary(selection.start), boundary(selection.end));
    start.min(end)..start.max(end)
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

    #[cfg(windows)]
    #[test]
    fn the_windows_ime_selection_uses_utf16_character_boundaries() {
        let text = "你😀好";
        assert_eq!(marked_selection(text, None), 4..4);
        assert_eq!(marked_selection(text, Some(1..1)), 1..1);
        assert_eq!(marked_selection(text, Some(2..2)), 3..3);
        assert_eq!(marked_selection(text, Some(1..10)), 1..4);
        assert_eq!(marked_selection("", Some(1..10)), 0..0);
    }

    #[test]
    fn a_keystroke_maps_as_the_terminal_encodes_it() {
        let meta = keys::OptionAsMeta::BOTH;
        let keystroke = Keystroke::parse("ctrl-c").unwrap();
        let input = keys::input(stroke(&keystroke, KeyAction::Press), meta).unwrap();
        assert!(matches!(input, Input::Key(event) if event.modifiers.control));
        let paste = Keystroke::parse("cmd-v").unwrap();
        assert!(keys::input(stroke(&paste, KeyAction::Press), meta).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_layout_text_waits_for_the_native_text_handler() {
        let event = |key: &'static str, output: &str, preferred| {
            let mut keystroke = Keystroke::parse(key).unwrap();
            keystroke.key_char = Some(output.to_owned());
            KeyDownEvent { keystroke, is_held: false, prefer_character_input: preferred }
        };
        let at = event("ctrl-alt-2", "@", true);
        assert!(windows_prefers_text(&at, || true));
        assert!(!windows_prefers_text(&at, || false));
        assert!(windows_prefers_text(&event("ctrl-alt-7", "{", true), || true));
        assert!(route_native_text(&at, windows_prefers_text(&at, || true), &mut false));

        let dead = event("'", "´", true);
        let composed = event("e", "é", false);
        let mut pending = false;
        assert!(route_native_text(&dead, windows_prefers_text(&dead, || false), &mut pending));
        assert!(route_native_text(&composed, false, &mut pending));
        assert!(!route_native_text(&at, windows_prefers_text(&at, || false), &mut pending));
        // After the character arrives, an ordinary keystroke again carries its modifiers.
        pending = false;
        assert!(!route_native_text(&event("shift-a", "A", false), false, &mut pending));
    }
}
