//! A one-line text field: a chip being renamed, or a row of a form.
//!
//! A rename is focused as it opens: Return submits, Escape cancels, and
//! losing the focus submits, as the Mac chip's `TextField` does. A form's
//! field waits for a click, reports every change, and shows its prompt
//! while empty; a secure one shows a dot per character. Typing and an
//! input method's composing text arrive through GPUI's input handler;
//! editing keys are `editing`'s, and the Edit menu's verbs reach the
//! focused field as [`edit`] actions. The clipboard is GPUI's, as the host
//! hands it to every view. A touch screen has no Edit menu and no ⌘V: a
//! form field pressed and held shows its own, over the field.

use std::ops::Range;

use gpui::{
    Anchor, Bounds, ClickEvent, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, KeyDownEvent, LongPressEvent, Pixels, Render, Role, Stateful, Subscription,
    TouchPhase, UTF16Selection, Window, anchored, canvas, deferred, div, prelude::*, px, rgb,
};

use crate::editing::{self, History, Op, edit};
use tether_ui::{Chrome, Line};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldEvent {
    Submit(String),
    Cancel,
    /// A form field's text, after an edit.
    Changed(String),
}

/// How a form field shows itself.
#[derive(Clone, Debug, PartialEq)]
pub struct FormStyle {
    pub placeholder: String,
    pub secure: bool,
    /// The prompt's colour, and its opacity.
    pub subtle: u32,
    pub subtle_alpha: f32,
    /// Text starts at the leading edge, as a search's; a settings value sits
    /// at the trailing edge.
    pub leading: bool,
}

pub struct TextField {
    line: Line,
    focus: FocusHandle,
    text: u32,
    accent: u32,
    done: bool,
    form: Option<FormStyle>,
    history: History,
    /// The touch Edit menu, open over the field at these bounds.
    menu: Option<Bounds<Pixels>>,
    _blur: Option<Subscription>,
}

/// The touch Edit menu's verbs, in the order a phone's has them.
const MENU: [(&str, Op); 5] = [
    ("Cut", Op::Cut),
    ("Copy", Op::Copy),
    ("Select", Op::SelectWord),
    ("Select All", Op::SelectAll),
    ("Paste", Op::Paste),
];

impl EventEmitter<FieldEvent> for TextField {}

impl TextField {
    /// Focused, with `text` selected. `color` is the text's, `accent` the selection's.
    pub fn new(
        text: &str,
        color: u32,
        accent: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let blur = cx.on_blur(&focus, window, |this, _, cx| this.finish(true, cx));
        Self {
            line: Line::selected(text),
            focus,
            text: color,
            accent,
            done: false,
            form: None,
            history: History::default(),
            menu: None,
            _blur: Some(blur),
        }
    }

    /// A form's field: not focused until clicked, and never finished.
    pub fn form(
        text: &str,
        style: FormStyle,
        color: u32,
        accent: u32,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut line = Line::selected(text);
        line.end(false);
        Self {
            line,
            focus: cx.focus_handle(),
            text: color,
            accent,
            done: false,
            form: Some(style),
            history: History::default(),
            menu: None,
            _blur: None,
        }
    }

    pub fn text(&self) -> &str {
        self.line.text()
    }

    /// Holds `text` now, the caret at its end. Told to nobody: whoever
    /// sets it already knows.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.history.settle();
        let mut line = Line::selected(text);
        line.end(false);
        self.line = line;
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub(crate) fn set_colors(
        &mut self,
        text: u32,
        accent: u32,
        subtle: u32,
        cx: &mut Context<Self>,
    ) {
        self.text = text;
        self.accent = accent;
        if let Some(form) = &mut self.form {
            form.subtle = subtle;
        }
        cx.notify();
    }

    fn changed(&self, cx: &mut Context<Self>) {
        if self.form.is_some() {
            cx.emit(FieldEvent::Changed(self.line.text().to_owned()));
        }
    }

    fn finish(&mut self, submit: bool, cx: &mut Context<Self>) {
        if self.form.is_some() {
            cx.emit(if submit {
                FieldEvent::Submit(self.line.text().to_owned())
            } else {
                FieldEvent::Cancel
            });
            return;
        }
        if self.done {
            return;
        }
        self.done = true;
        cx.emit(if submit {
            FieldEvent::Submit(self.line.text().to_owned())
        } else {
            FieldEvent::Cancel
        });
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // Text goes to the input handler; other chords to whoever owns them.
        let Some(op) = editing::op(&event.keystroke) else { return };
        // Keys an input method is composing with are its own.
        if self.line.marked().is_some() && !matches!(op, Op::Submit | Op::Cancel) {
            return;
        }
        self.apply(op, cx);
        cx.stop_propagation();
    }

    pub(crate) fn apply(&mut self, op: Op, cx: &mut Context<Self>) {
        // Selecting from the touch menu keeps it up, now offering what a
        // selection can do; anything else puts it away.
        let menu = self.menu.take();
        if matches!(op, Op::SelectWord | Op::SelectAll) {
            self.menu = menu;
        }
        match op {
            Op::Submit => self.finish(true, cx),
            Op::Cancel => self.finish(false, cx),
            Op::Move(toward, extend) => {
                self.history.settle();
                editing::move_to(&mut self.line, toward, extend);
            }
            Op::Delete(toward) => self.edit(cx, |line| editing::delete(line, toward)),
            Op::SelectAll => self.line.select_all(),
            Op::SelectWord => {
                self.history.settle();
                self.line.word_left(false);
                self.line.word_right(true);
            }
            Op::Copy => {
                if let Some(text) = self.selected_text() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }
            Op::Cut => {
                if let Some(text) = self.selected_text() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    self.edit(cx, |line| drop(line.cut()));
                }
            }
            Op::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let first = text.lines().next().unwrap_or_default().to_owned();
                    self.edit(cx, |line| line.insert(&first));
                }
            }
            Op::Undo | Op::Redo => {
                let step = if op == Op::Undo {
                    self.history.undo(&self.line)
                } else {
                    self.history.redo(&self.line)
                };
                if let Some(line) = step {
                    self.line = line;
                    self.changed(cx);
                }
            }
        }
        cx.notify();
    }

    /// What ⌘C and ⌘X take: the selection, never a secure field's.
    fn selected_text(&self) -> Option<String> {
        let secure = self.form.as_ref().is_some_and(|style| style.secure);
        let selected = &self.line.text()[self.line.selection()];
        (!secure && !selected.is_empty()).then(|| selected.to_owned())
    }

    /// One step that can be undone, reported when it changed the text.
    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Line)) {
        let before = self.line.clone();
        change(&mut self.line);
        if self.line.text() != before.text() {
            self.history.record(&before, false);
            self.changed(cx);
        }
    }

    /// The Edit menu, while this field has the keyboard.
    fn edit_actions(field: Stateful<gpui::Div>, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        field
            .on_action(cx.listener(|this, _: &edit::Undo, _, cx| this.apply(Op::Undo, cx)))
            .on_action(cx.listener(|this, _: &edit::Redo, _, cx| this.apply(Op::Redo, cx)))
            .on_action(cx.listener(|this, _: &edit::Cut, _, cx| this.apply(Op::Cut, cx)))
            .on_action(cx.listener(|this, _: &edit::Copy, _, cx| this.apply(Op::Copy, cx)))
            .on_action(cx.listener(|this, _: &edit::Paste, _, cx| this.apply(Op::Paste, cx)))
            .on_action(
                cx.listener(|this, _: &edit::SelectAll, _, cx| this.apply(Op::SelectAll, cx)),
            )
    }

    /// What the touch Edit menu offers now, as a phone's does: Cut and Copy
    /// for a selection a field may give away, Select while nothing is
    /// selected, Select All while not everything is. Paste always — asking
    /// the clipboard whether it holds text would tell the person Tether
    /// read it.
    fn menu_verbs(&self) -> Vec<(&'static str, Op)> {
        let selected = self.selected_text().is_some();
        let empty = self.line.selection().is_empty() && !self.line.text().is_empty();
        let unselected = self.line.selection().len() < self.line.text().len();
        MENU.into_iter()
            .filter(|(_, op)| match op {
                Op::Cut | Op::Copy => selected,
                Op::SelectWord => empty,
                Op::SelectAll => unselected,
                _ => true,
            })
            .collect()
    }

    /// The touch Edit menu over the field at `over`: its verbs in a row, as
    /// a phone shows them. Pressing anywhere else puts it away.
    fn edit_menu(&self, over: Bounds<Pixels>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let verbs = self.menu_verbs();
        let last = verbs.len().saturating_sub(1);
        let items = verbs.into_iter().enumerate().map(|(index, (title, op))| {
            div()
                .id(("edit-menu", index))
                .debug_selector(move || format!("field-menu-{title}"))
                .role(Role::Button)
                .px(px(14.0))
                .h_full()
                .flex()
                .items_center()
                .when(index < last, |item| item.border_r_1().border_color(rgb(MENU_RULE)))
                .active(|item| item.bg(rgb(MENU_PRESSED)))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.apply(op, cx);
                }))
                .child(title)
        });
        deferred(
            anchored()
                .attach(over, Anchor::TopCenter)
                .anchor(Anchor::BottomCenter)
                .offset(gpui::point(px(0.0), px(-6.0)))
                .snap_to_window_with_margin(px(8.0))
                .child(
                    div()
                        .id("edit-menu")
                        .h(px(MENU_HEIGHT))
                        .flex()
                        .flex_row()
                        .rounded(px(MENU_HEIGHT / 2.0))
                        .overflow_hidden()
                        .bg(rgb(MENU_FILL))
                        .text_color(rgb(0xFFFFFF))
                        .text_size(px(15.0))
                        .shadow_lg()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }))
                        .children(items),
                ),
        )
        .with_priority(1)
        .into_any_element()
    }

    fn utf16_range(&self, range: Range<usize>) -> Range<usize> {
        self.line.utf16(range.start)..self.line.utf16(range.end)
    }

    /// An input method's UTF-16 range, as byte offsets on characters.
    fn byte_range(&self, range: Range<usize>) -> Range<usize> {
        self.line.from_utf16(range.start)..self.line.from_utf16(range.end)
    }
}

/// The touch Edit menu: a dark capsule in either appearance, as a phone's.
const MENU_HEIGHT: f32 = 38.0;
const MENU_FILL: u32 = 0x2C2C2E;
const MENU_PRESSED: u32 = 0x48484A;
const MENU_RULE: u32 = 0x48484A;

/// How the host tells whether the software keyboard up now composes what it
/// types (pinyin, kana, hangul). Such a keyboard's candidates live in its
/// correction, which a field otherwise turns off. Unset, nothing composes.
pub struct Keyboard {
    pub composes: fn() -> bool,
}

impl gpui::Global for Keyboard {}

fn composing_keyboard(cx: &gpui::App) -> bool {
    cx.try_global::<Keyboard>().is_some_and(|keyboard| (keyboard.composes)())
}

impl EntityInputHandler for TextField {
    /// The whole text's length: what a touch screen's keyboard edits, and
    /// without which it does not come up.
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.line.utf16(self.line.text().len()))
    }

    /// A host, a user, an address, a search: nothing to capitalise,
    /// correct or suggest. A search's return key says Search.
    fn text_input_configuration(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::TextInputConfiguration {
        let search = self.form.as_ref().is_some_and(|style| style.leading);
        gpui::TextInputConfiguration {
            autocorrect: composing_keyboard(cx),
            autocapitalize: gpui::Autocapitalize::None,
            suggestions: false,
            input_action: if search {
                gpui::TextInputAction::Search
            } else {
                gpui::TextInputAction::Done
            },
        }
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let bytes = self.byte_range(range);
        *adjusted = Some(self.utf16_range(bytes.clone()));
        Some(self.line.text()[bytes].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.utf16_range(self.line.selection()), reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.line.marked().map(|range| self.utf16_range(range))
    }

    /// The mark let go: the composed word stays, as typed — a phone's
    /// Chinese keyboard confirms a word this way — and is the field's text.
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.line.unmark();
        self.changed(cx);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.byte_range(range));
        let before = self.line.clone();
        self.line.insert_in(range, text);
        // A commit continues the step its composing began.
        if before.marked().is_none() {
            self.history.record(&before, true);
        }
        self.changed(cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.byte_range(range));
        if self.line.marked().is_none() {
            self.history.record(&self.line, true);
        }
        self.line.mark_in(range, text);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element)
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        // A secure field draws a dot where each character is.
        let shown: String = match &self.form {
            Some(style) if style.secure => self.line.text().chars().map(|_| '•').collect(),
            _ => self.line.text().to_owned(),
        };
        let at = |byte: usize| -> usize {
            match &self.form {
                Some(style) if style.secure => {
                    let count = self.line.text()[..byte].chars().count();
                    shown.char_indices().nth(count).map_or(shown.len(), |(i, _)| i)
                }
                _ => byte,
            }
        };
        let selection = at(self.line.selection().start)..at(self.line.selection().end);
        let marked = self.line.marked().map(|range| at(range.start)..at(range.end));
        let focus = self.focus.clone();
        let entity = cx.entity();
        let menu = self.menu.map(|over| self.edit_menu(over, cx));
        let text = shown.clone();
        let span = |range: Range<usize>| div().flex_none().child(text[range].to_owned());
        let caret = || {
            div().flex_none().w(px(Chrome::HAIRLINE)).h(px(Chrome::TITLE + 2.0)).bg(rgb(self.text))
        };
        let form = self.form.clone();
        let editing = form.is_none() || focused;
        // What is being composed is underlined; a selection is tinted; an
        // empty one is the caret.
        let (middle, cut) = match marked {
            Some(range) => (span(range.clone()).underline(), range),
            None if selection.is_empty() && editing => (caret(), selection),
            None if selection.is_empty() => (div(), selection),
            None => (span(selection.clone()).bg(rgb(self.accent).opacity(0.40)), selection),
        };
        let prompt = form.as_ref().filter(|_| shown.is_empty() && !focused).map(|style| {
            div()
                .flex_none()
                .text_color(rgb(style.subtle).opacity(style.subtle_alpha))
                .child(style.placeholder.clone())
        });
        let field = div()
            .id("text-field")
            .role(if self.form.as_ref().is_some_and(|style| style.secure) {
                Role::PasswordInput
            } else {
                Role::TextInput
            })
            .when_some(form.as_ref(), |field, style| {
                field.aria_placeholder(style.placeholder.clone())
            })
            .when(!form.as_ref().is_some_and(|style| style.secure), |field| {
                field.aria_value(self.line.text().to_owned())
            })
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down));
        let mut field = Self::edit_actions(field, cx);
        field = match &form {
            None => field.max_w(px(Chrome::TAB_TITLE_WIDTH)),
            Some(style) => field
                .w_full()
                .when(!style.leading, |field| field.justify_end())
                .cursor_text()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        // A touch screen's keyboard comes up for the field
                        // pressed, as a text field's does; elsewhere this
                        // does nothing.
                        window.request_virtual_keyboard();
                        cx.notify();
                    }),
                ),
        };
        field
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        let held = entity.downgrade();
                        let form = form.is_some();
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                        // Pressed and held: the field's own Edit menu.
                        window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                            if !form
                                || !phase.bubble()
                                || event.phase != TouchPhase::Started
                                || !bounds.contains(&event.start_position)
                            {
                                return;
                            }
                            window.prevent_default();
                            let _ = held.update(cx, |this, cx| {
                                window.focus(&this.focus, cx);
                                window.request_virtual_keyboard();
                                this.menu = Some(bounds);
                                cx.notify();
                            });
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(menu)
            .children(prompt)
            .child(span(0..cut.start))
            .child(middle)
            .child(span(cut.end..shown.len()))
    }
}

#[cfg(all(test, feature = "test-support"))]
mod input {
    use gpui::TestAppContext;

    use super::*;

    fn style() -> FormStyle {
        FormStyle {
            placeholder: String::new(),
            secure: false,
            subtle: 0x999999,
            subtle_alpha: 1.0,
            leading: false,
        }
    }

    fn focused<'a>(
        text: &'static str,
        cx: &'a mut TestAppContext,
    ) -> (gpui::Entity<TextField>, &'a mut gpui::VisualTestContext) {
        let (field, cx) =
            cx.add_window_view(|_, cx| TextField::form(text, style(), 0xFFFFFF, 0x0A84FF, cx));
        cx.update(|window, cx| window.focus(&field.read(cx).focus_handle().clone(), cx));
        cx.run_until_parked();
        (field, cx)
    }

    fn text(field: &gpui::Entity<TextField>, cx: &mut gpui::VisualTestContext) -> String {
        cx.update(|_, cx| field.read(cx).text().to_owned())
    }

    #[gpui::test]
    fn word_keys_undo_and_the_clipboard(cx: &mut TestAppContext) {
        let (field, cx) = focused("git push origin", cx);
        cx.simulate_keystrokes("cmd-right alt-backspace");
        assert_eq!(text(&field, cx), "git push ");
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(text(&field, cx), "git push origin");
        cx.simulate_keystrokes("cmd-shift-z");
        assert_eq!(text(&field, cx), "git push ");
        cx.simulate_keystrokes("alt-b alt-shift-f cmd-x");
        assert_eq!(text(&field, cx), "git  ");
        cx.simulate_keystrokes("ctrl-a cmd-v");
        assert_eq!(text(&field, cx), "pushgit  ");
        cx.simulate_keystrokes("ctrl-w ctrl-u");
        assert_eq!(text(&field, cx), "git  ");
    }

    /// A touch screen has no ⌘V: a field pressed and held shows its own
    /// Edit menu, whose Paste pastes and puts the menu away.
    #[gpui::test]
    fn a_field_pressed_and_held_pastes_from_its_own_menu(cx: &mut TestAppContext) {
        let (field, cx) =
            cx.add_window_view(|_, cx| TextField::form("", style(), 0xFFFFFF, 0x0A84FF, cx));
        cx.simulate_resize(gpui::size(gpui::px(400.0), gpui::px(200.0)));
        cx.run_until_parked();
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("ssh.example.org".into()));
        let at = gpui::point(gpui::px(200.0), gpui::px(10.0));
        cx.simulate_event(gpui::LongPressEvent {
            phase: gpui::TouchPhase::Started,
            start_position: at,
            position: at,
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("field-menu-Copy").is_none(), "nothing selected to copy");
        let paste = cx.debug_bounds("field-menu-Paste").expect("the menu is up").center();
        cx.simulate_click(paste, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(text(&field, cx), "ssh.example.org");
        assert!(cx.debug_bounds("field-menu-Paste").is_none(), "the menu goes once used");
    }

    /// Select from the menu takes the word at the caret and leaves the menu
    /// up, now with Copy: one press and two taps copy a word.
    #[gpui::test]
    fn select_keeps_the_menu_up_to_copy_what_it_took(cx: &mut TestAppContext) {
        let (field, cx) = cx.add_window_view(|_, cx| {
            TextField::form("ada lovelace", style(), 0xFFFFFF, 0x0A84FF, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(400.0), gpui::px(200.0)));
        cx.run_until_parked();
        let at = gpui::point(gpui::px(200.0), gpui::px(10.0));
        cx.simulate_event(gpui::LongPressEvent {
            phase: gpui::TouchPhase::Started,
            start_position: at,
            position: at,
        });
        cx.run_until_parked();
        field.update(cx, |field, _| field.line.end(false));
        cx.run_until_parked();
        assert!(cx.debug_bounds("field-menu-Copy").is_none(), "nothing selected yet");
        let select = cx.debug_bounds("field-menu-Select").expect("Select is offered").center();
        cx.simulate_click(select, gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("field-menu-Select").is_none(), "a word is selected");
        let copy = cx.debug_bounds("field-menu-Copy").expect("the menu stays up").center();
        cx.simulate_click(copy, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()).as_deref(),
            Some("lovelace")
        );
        assert!(cx.debug_bounds("field-menu-Paste").is_none(), "copying puts it away");
        assert_eq!(text(&field, cx), "ada lovelace");
    }

    /// The Edit menu reaches the focused field.
    #[gpui::test]
    fn edit_actions_reach_the_focused_field(cx: &mut TestAppContext) {
        let (field, cx) = focused("lab", cx);
        cx.dispatch_action(edit::SelectAll);
        cx.dispatch_action(edit::Cut);
        assert_eq!(text(&field, cx), "");
        cx.dispatch_action(edit::Paste);
        cx.dispatch_action(edit::Paste);
        assert_eq!(text(&field, cx), "lablab");
        cx.dispatch_action(edit::Undo);
        assert_eq!(text(&field, cx), "lab");
    }

    /// The accent popup names the held letter in UTF-16 units; the field
    /// replaces that letter and reports the text once.
    #[gpui::test]
    fn an_input_method_range_is_replaced(cx: &mut TestAppContext) {
        let (field, cx) =
            cx.add_window_view(|_, cx| TextField::form("😀cafe", style(), 0xFFFFFF, 0x0A84FF, cx));
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = seen.clone();
        cx.update(|_, cx| {
            cx.subscribe(&field, move |_, event: &FieldEvent, _| {
                sink.borrow_mut().push(event.clone())
            })
            .detach();
        });
        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.replace_and_mark_text_in_range(Some(5..6), "é", None, window, cx);
                assert_eq!(field.marked_text_range(window, cx), Some(5..6));
                field.replace_text_in_range(Some(5..6), "é", window, cx);
                field.replace_text_in_range(None, "s", window, cx);
            })
        });
        assert_eq!(
            *seen.borrow(),
            [FieldEvent::Changed("😀café".into()), FieldEvent::Changed("😀cafés".into())]
        );
    }

    /// A phone's Chinese keyboard confirms a word by letting go of the mark,
    /// with nothing inserted after it: the word stays and is reported.
    #[gpui::test]
    fn a_word_confirmed_by_unmarking_is_the_text(cx: &mut TestAppContext) {
        let (field, cx) =
            cx.add_window_view(|_, cx| TextField::form("", style(), 0xFFFFFF, 0x0A84FF, cx));
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = seen.clone();
        cx.update(|_, cx| {
            cx.subscribe(&field, move |_, event: &FieldEvent, _| {
                sink.borrow_mut().push(event.clone())
            })
            .detach();
        });
        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.replace_and_mark_text_in_range(None, "ni", None, window, cx);
                field.replace_and_mark_text_in_range(Some(0..2), "你", None, window, cx);
                field.unmark_text(window, cx);
                assert_eq!(field.marked_text_range(window, cx), None);
            })
        });
        assert_eq!(text(&field, cx), "你");
        assert_eq!(seen.borrow().last(), Some(&FieldEvent::Changed("你".into())));
    }
}
