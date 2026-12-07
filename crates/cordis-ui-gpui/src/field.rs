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
use std::rc::Rc;

use gpui::{
    Anchor, Bounds, ClickEvent, Context, EntityInputHandler, EventEmitter, FocusHandle,
    KeyDownEvent, LongPressEvent, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Render,
    Rgba, Role, Stateful, Subscription, TouchPhase, UTF16Selection, Window, anchored, canvas,
    deferred, div, prelude::*, px, rgb,
};

use crate::editing::{self, History, Op, edit};
use crate::view::{Contrast, Ink};
use cordis_ui::{Chrome, Line};

mod layout;
use layout::FieldLayout;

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
    contrast: Option<Contrast>,
    done: bool,
    form: Option<FormStyle>,
    focused_placeholder: bool,
    history: History,
    /// The touch Edit menu, open over the field at these bounds.
    menu: Option<Bounds<Pixels>>,
    layout: Option<Rc<FieldLayout>>,
    #[cfg(windows)]
    ime_position: Option<(Bounds<Pixels>, f32)>,
    scroll: Pixels,
    selection_pointer: Option<Point<Pixels>>,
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
            contrast: None,
            done: false,
            form: None,
            focused_placeholder: false,
            history: History::default(),
            menu: None,
            layout: None,
            #[cfg(windows)]
            ime_position: None,
            scroll: px(0.0),
            selection_pointer: None,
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
            contrast: None,
            done: false,
            form: Some(style),
            focused_placeholder: false,
            history: History::default(),
            menu: None,
            layout: None,
            #[cfg(windows)]
            ime_position: None,
            scroll: px(0.0),
            selection_pointer: None,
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

    /// Applies the platform's selection colours to a newly created field.
    pub fn with_contrast(mut self, contrast: Option<Contrast>) -> Self {
        self.contrast = contrast;
        self
    }

    /// Keeps the prompt visible in a search field that starts focused.
    pub fn with_focused_placeholder(mut self, show: bool) -> Self {
        self.focused_placeholder = show;
        self
    }

    /// Retints an existing field while preserving its edit and selection.
    pub fn set_ink(&mut self, ink: Ink, cx: &mut Context<Self>) {
        if self.text == ink.text
            && self.accent == ink.accent
            && self.contrast == ink.contrast
            && self.form.as_ref().is_none_or(|form| {
                form.subtle == ink.subtle && form.subtle_alpha == ink.subtle_alpha
            })
        {
            return;
        }
        self.contrast = ink.contrast;
        if let Some(form) = &mut self.form {
            form.subtle_alpha = ink.subtle_alpha;
        }
        self.set_colors(ink.text, ink.accent, ink.subtle, cx);
    }

    pub fn set_colors(&mut self, text: u32, accent: u32, subtle: u32, cx: &mut Context<Self>) {
        self.text = text;
        self.accent = accent;
        if let Some(form) = &mut self.form {
            form.subtle = subtle;
        }
        cx.notify();
    }

    fn selection_paint(&self) -> (Rgba, Option<Rgba>) {
        match self.contrast {
            Some(colors) => (rgb(colors.selection), Some(rgb(colors.selected_text))),
            None => (rgb(self.accent).opacity(0.40), None),
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.layout = None;
        self.selection_pointer = None;
        if self.form.is_some() {
            cx.emit(FieldEvent::Changed(self.line.text().to_owned()));
        }
    }

    fn pointer_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        window.request_virtual_keyboard();
        self.selection_pointer = None;
        if self.line.marked().is_none()
            && let Some(layout) = &self.layout
        {
            self.history.settle();
            match event.click_count {
                1 => {
                    self.line.move_to(layout.nearest_byte(event.position), event.modifiers.shift);
                    self.selection_pointer = Some(event.position);
                }
                2 => self.line.select_word_at(layout.hit_byte(event.position)),
                _ => self.line.select_all(),
            }
            window.notify_text_selection_changed(&self.focus);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn pointer_drag(&mut self, point: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(previous) = self.selection_pointer else { return };
        if !self.focus.is_focused(window) || self.line.marked().is_some() {
            self.selection_pointer = None;
            return;
        }
        cx.stop_propagation();
        if previous == point {
            return;
        }
        if let Some(layout) = &self.layout {
            let byte = if point.x < layout.bounds.left() {
                0
            } else if point.x >= layout.bounds.right() {
                self.line.text().len()
            } else {
                layout.nearest_byte(point)
            };
            if byte != self.line.head() {
                self.line.move_to(byte, true);
                window.notify_text_selection_changed(&self.focus);
                cx.notify();
            }
            self.selection_pointer = Some(point);
        }
    }

    fn pointer_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.pointer_drag(event.position, window, cx);
        self.selection_pointer = None;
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
        if cfg!(windows) && event.prefer_character_input {
            return;
        }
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
    /// the clipboard whether it holds text would tell the person Cordis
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
        let selection = self.line.selection();
        Some(UTF16Selection {
            reversed: self.line.head() < selection.end,
            range: self.utf16_range(selection),
        })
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
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.byte_range(range));
        if self.line.marked().is_none() {
            self.history.record(&self.line, true);
        }
        self.line.mark_in(range, text);
        if let (Some(marked), Some(selected)) = (self.line.marked(), selected) {
            let start = self.line.utf16(marked.start);
            let end = self.line.utf16(marked.end);
            let from = self.line.from_utf16(start.saturating_add(selected.start).min(end));
            let to = self.line.from_utf16(start.saturating_add(selected.end).min(end));
            self.line.move_to(from, false);
            self.line.move_to(to, true);
        }
        self.layout = None;
        self.selection_pointer = None;
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(
            self.layout
                .as_ref()
                .map_or(element, |layout| layout.range_bounds(self.byte_range(range))),
        )
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        layout.bounds.contains(&point).then(|| self.line.utf16(layout.nearest_byte(point)))
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = self.menu.map(|over| self.edit_menu(over, cx));
        let form = self.form.as_ref();
        let secure = form.is_some_and(|style| style.secure);
        let held = cx.weak_entity();
        let field = div()
            .id("text-field")
            .debug_selector(|| "text-field".to_owned())
            .role(if secure { Role::PasswordInput } else { Role::TextInput })
            .when_some(form, |field, style| field.aria_placeholder(style.placeholder.clone()))
            .when(!secure, |field| field.aria_value(self.line.text().to_owned()))
            .flex()
            .items_center()
            .overflow_hidden()
            .track_focus(&self.focus)
            .cursor_text()
            .when(form.is_some(), |field| {
                field.w_full().child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            window.on_mouse_event(
                                move |event: &LongPressEvent, phase, window, cx| {
                                    if phase.bubble()
                                        && event.phase == TouchPhase::Started
                                        && bounds.contains(&event.start_position)
                                    {
                                        window.prevent_default();
                                        let _ = held.update(cx, |field, cx| {
                                            window.focus(&field.focus, cx);
                                            window.request_virtual_keyboard();
                                            field.menu = Some(bounds);
                                            cx.notify();
                                        });
                                    }
                                },
                            );
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .when(form.is_none(), |field| field.max_w(px(Chrome::TAB_TITLE_WIDTH)))
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pointer_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::pointer_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::pointer_up));
        Self::edit_actions(field, cx).child(self.line_element(window, cx)).children(menu)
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

    fn location(
        field: &gpui::Entity<TextField>,
        byte: usize,
        cx: &mut gpui::VisualTestContext,
    ) -> Point<Pixels> {
        cx.update(|_, cx| {
            let layout = field.read(cx).layout.as_ref().unwrap();
            let caret = layout.range_bounds(byte..byte);
            gpui::point(caret.left(), caret.center().y)
        })
    }

    #[gpui::test]
    fn pointer_edits_and_reversed_selection_use_the_shaped_unicode_line(cx: &mut TestAppContext) {
        let (field, cx) = focused("ab中文😀末尾", cx);
        let insert = location(&field, "ab中".len(), cx);
        cx.simulate_click(insert, gpui::Modifiers::default());
        cx.simulate_input("X");
        assert_eq!(text(&field, cx), "ab中X文😀末尾");

        let start = location(&field, "ab中X文😀".len(), cx);
        let end = location(&field, "ab".len(), cx);
        cx.simulate_mouse_down(start, MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_move(end, MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, gpui::Modifiers::default());
        let selection = cx.update(|window, cx| {
            field.update(cx, |field, cx| field.selected_text_range(false, window, cx).unwrap())
        });
        assert!(selection.reversed);
        assert_eq!(selection.range, 2..7);
        cx.dispatch_action(edit::Copy);
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()).as_deref(),
            Some("中X文😀")
        );
    }

    #[gpui::test]
    fn double_click_selects_the_word_under_the_glyph(cx: &mut TestAppContext) {
        let (field, cx) = focused("alpha 文件-2", cx);
        let start = location(&field, "alpha ".len(), cx);
        let second = location(&field, "alpha 文".len(), cx);
        let position = gpui::point(start.x + (second.x - start.x) / 2.0, start.y);
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            modifiers: gpui::Modifiers::default(),
            position,
            click_count: 2,
            first_mouse: false,
        });
        cx.dispatch_action(edit::Copy);
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("文件"));
    }

    #[gpui::test]
    fn a_masked_field_maps_pointer_positions_without_copying_its_text(cx: &mut TestAppContext) {
        let (field, cx) = cx.add_window_view(|_, cx| {
            let style = FormStyle { secure: true, ..style() };
            TextField::form("中😀尾", style, 0xFFFFFF, 0x0A84FF, cx)
        });
        cx.run_until_parked();
        let caret = location(&field, "中😀".len(), cx);
        cx.simulate_click(caret, gpui::Modifiers::default());
        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                assert_eq!(field.selected_text_range(false, window, cx).unwrap().range, 3..3,);
            })
        });
        cx.simulate_keystrokes("shift-left");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".into()));
        cx.dispatch_action(edit::Copy);
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("kept"));
        cx.simulate_input("?");
        assert_eq!(text(&field, cx), "中?尾");
    }

    #[gpui::test]
    fn a_long_field_scrolls_to_the_caret_and_reports_the_composition_position(
        cx: &mut TestAppContext,
    ) {
        let (field, cx) = focused("Password-example-with-a-long-prefix-文件名-establish", cx);
        cx.simulate_resize(gpui::size(px(112.0), px(60.0)));
        cx.simulate_keystrokes("home");
        assert_eq!(cx.update(|_, cx| field.read(cx).scroll), px(0.0));
        let start = location(&field, 0, cx);
        let beyond = gpui::point(px(122.0), start.y);
        cx.simulate_mouse_down(start, MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_move(beyond, MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_up(beyond, MouseButton::Left, gpui::Modifiers::default());
        cx.update(|_, cx| {
            let field = field.read(cx);
            assert_eq!(field.line.selection(), 0..field.line.text().len());
        });
        cx.simulate_keystrokes("end");
        assert!(cx.update(|_, cx| field.read(cx).scroll) > px(0.0));

        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.replace_and_mark_text_in_range(None, "東京", Some(1..1), window, cx);
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                let selection = field.selected_text_range(false, window, cx).unwrap();
                let mark = field.marked_text_range(window, cx).unwrap();
                assert_eq!(selection.range, mark.start + 1..mark.start + 1);
                let viewport = field.layout.as_ref().unwrap().bounds;
                let caret =
                    field.bounds_for_range(selection.range.clone(), viewport, window, cx).unwrap();
                assert!(caret.left() < viewport.right());
                assert!(caret.left() > viewport.left());
                assert_eq!(
                    field.character_index_for_point(
                        gpui::point(caret.left(), caret.center().y),
                        window,
                        cx
                    ),
                    Some(selection.range.start),
                );
            })
        });
    }

    #[cfg(windows)]
    #[gpui::test]
    fn a_composing_field_refreshes_the_ime_anchor_after_resize_and_dpi_change(
        cx: &mut TestAppContext,
    ) {
        let (field, cx) = focused("A long prefix before 中文 composition", cx);
        cx.simulate_resize(gpui::size(px(240.0), px(60.0)));
        cx.simulate_keystrokes("end");
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            field.update(cx, |field, cx| {
                field.replace_and_mark_text_in_range(None, "東京😀", Some(2..2), window, cx);
            });
        });
        cx.run_until_parked();

        let anchor = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| field.read(cx).ime_position.expect("a focused composition anchor"))
        };
        let flush = |cx: &mut gpui::VisualTestContext| {
            assert!(cx.update(|window, cx| window.simulate_next_frame(cx)) > 0);
        };
        let (wide, scale) = anchor(cx);
        flush(cx);

        cx.simulate_resize(gpui::size(px(112.0), px(60.0)));
        cx.run_until_parked();
        let (narrow, narrow_scale) = anchor(cx);
        assert!(narrow.left() < wide.left());
        assert_eq!(narrow_scale, scale);
        flush(cx);

        cx.simulate_scale_factor_change(1.25);
        cx.run_until_parked();
        let (scaled, new_scale) = anchor(cx);
        assert_eq!(new_scale, 1.25);
        assert!((scaled.left() - narrow.left()).abs() <= px(1.0));
        flush(cx);

        let other = cx.update(|window, cx| {
            let other = cx.focus_handle();
            window.focus(&other, cx);
            other
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(other.is_focused(window));
            assert!(field.read(cx).ime_position.is_none());
        });
    }

    #[gpui::test]
    fn text_selection_repaints_when_the_contrast_theme_changes(cx: &mut TestAppContext) {
        let (field, cx) = focused("Café 東京", cx);
        cx.simulate_keystrokes("home shift-end");
        let initial_selection = cx.update(|_, cx| field.read(cx).line.selection());
        assert_eq!(initial_selection, 0.."Café 東京".len());
        let selection = |cx: &mut gpui::VisualTestContext, color: u32| {
            cx.update(|window, _| {
                window
                    .painted_quads()
                    .iter()
                    .any(|quad| quad.background.as_solid() == Some(rgb(color).into()))
            })
        };
        let mut ink = Ink::for_dark(true);
        for contrast in [
            Contrast { selection: 0xD6F550, selected_text: 0x201000, disabled: 0xBBBBBB },
            Contrast { selection: 0x143B70, selected_text: 0xFFFFFF, disabled: 0x888888 },
        ] {
            ink.contrast = Some(contrast);
            cx.update(|_, cx| field.update(cx, |field, cx| field.set_ink(ink, cx)));
            cx.run_until_parked();
            assert!(selection(cx, contrast.selection));
            cx.update(|_, cx| {
                let field = field.read(cx);
                assert_eq!(
                    field.selection_paint(),
                    (rgb(contrast.selection), Some(rgb(contrast.selected_text)))
                );
                assert_eq!(field.line.selection(), initial_selection);
                assert_eq!(field.text(), "Café 東京");
            });
        }
        ink.contrast = None;
        cx.update(|_, cx| field.update(cx, |field, cx| field.set_ink(ink, cx)));
        cx.run_until_parked();
        assert!(!selection(cx, 0x143B70));
        cx.simulate_input("renamed");
        assert_eq!(text(&field, cx), "renamed");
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
        cx.simulate_keystrokes("home cmd-v");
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

    #[cfg(windows)]
    #[gpui::test]
    fn windows_fields_support_the_clipboard_word_edits_and_redo(cx: &mut TestAppContext) {
        let (field, cx) = focused("git push origin", cx);
        cx.simulate_keystrokes("end ctrl-backspace");
        assert_eq!(text(&field, cx), "git push ");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(text(&field, cx), "git push origin");
        cx.simulate_keystrokes("ctrl-y ctrl-shift-left ctrl-c end ctrl-v");
        assert_eq!(text(&field, cx), "git push push ");
        cx.simulate_keystrokes("ctrl-a ctrl-x");
        assert_eq!(text(&field, cx), "");
        cx.simulate_keystrokes("shift-insert");
        assert_eq!(text(&field, cx), "git push push ");
        cx.simulate_keystrokes("ctrl-home ctrl-delete");
        assert_eq!(text(&field, cx), " push push ");
    }

    #[cfg(windows)]
    #[gpui::test]
    fn windows_character_input_can_share_a_key_with_an_edit(cx: &mut TestAppContext) {
        let (field, cx) = focused("beta", cx);
        cx.simulate_keystrokes("home");
        let mut keystroke = gpui::Keystroke::parse("alt-d").unwrap();
        keystroke.key_char = Some("ð".to_owned());
        cx.simulate_event(KeyDownEvent { keystroke, is_held: false, prefer_character_input: true });
        assert_eq!(text(&field, cx), "beta");
        cx.simulate_input("ð");
        assert_eq!(text(&field, cx), "ðbeta");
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
