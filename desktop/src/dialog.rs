//! Application dialogs drawn within their owning GPUI window, the same on
//! every platform: a popover over the window in its chrome's ink — a
//! workspace's terminal theme — holding the app's icon beside a bold title,
//! the fields, and the buttons Settings ends a page with
//! ([`cordis_ui_gpui::controls`]).
use crate::commands::{Slots, key_binding};
use cordis_desktop_core::{
    dialog::{Buttons, Dialog, FieldKind, Reply, Role, Shortcut},
    keys::KeyBinding,
};
use cordis_ui::Chrome;
use cordis_ui_gpui::controls::{
    BUTTON_MIN_WIDTH, ButtonRole, ControlInk, ControlSize, LINE, button, checkbox, field_frame,
    focus_ring,
};
use cordis_ui_gpui::menu::{Layer, menu_surface, surface_fill};
use cordis_ui_gpui::{FieldEvent, FormStyle, Ink, Prompt, SYSTEM_FONT, TextField};
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Global, ImageSource, KeyDownEvent, Pixels, PromptLevel, PromptResponse, WeakEntity,
    Window, div, img, prelude::*, px, rgb,
};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroize;

struct Question {
    dialog: Dialog,
    slots: Option<Slots>,
    answer: Option<oneshot::Sender<Option<Reply>>>,
}
impl Drop for Question {
    fn drop(&mut self) {
        for field in &mut self.dialog.fields {
            field.initial.zeroize();
        }
        if let Some(answer) = self.answer.take() {
            let _ = answer.send(None);
        }
    }
}
enum Request {
    Ask(AnyWindowHandle, Box<Question>),
    Dismiss(AnyWindowHandle),
}
thread_local! { static REQUESTS:RefCell<Option<mpsc::UnboundedSender<Request>>>=const {RefCell::new(None)}; }

#[derive(Default)]
struct Queue {
    pending: HashMap<AnyWindowHandle, VecDeque<Question>>,
    active: HashMap<AnyWindowHandle, WeakEntity<Sheet>>,
    /// Where each window's dialog card was last laid out: what it covers.
    cards: HashMap<AnyWindowHandle, Bounds<Pixels>>,
    building: Option<Question>,
}
impl Global for Queue {}

pub(crate) fn install(cx: &mut App) {
    let (send, mut requests) = mpsc::unbounded_channel();
    REQUESTS.with_borrow_mut(|sender| *sender = Some(send));
    cx.set_global(Queue::default());
    cx.set_prompt_builder(|level, title, detail, buttons, handle, window, cx| {
        let Some(question) = cx.global_mut::<Queue>().building.take() else {
            return gpui::fallback_prompt_renderer(
                level, title, detail, buttons, handle, window, cx,
            );
        };
        let sheet = cx.new(|cx| Sheet::new(question, cx));
        cx.global_mut::<Queue>().active.insert(window.window_handle(), sheet.downgrade());
        handle.with_view(sheet, window, cx)
    });
    cx.spawn(async move |cx| {
        while let Some(request) = requests.recv().await {
            cx.update(|cx| match request {
                Request::Ask(owner, question) => {
                    cx.global_mut::<Queue>().pending.entry(owner).or_default().push_back(*question);
                    show_next(owner, cx);
                }
                Request::Dismiss(owner) => {
                    if let Some(sheet) =
                        cx.global::<Queue>().active.get(&owner).and_then(WeakEntity::upgrade)
                    {
                        sheet.update(cx, |sheet, cx| sheet.finish(None, cx));
                    }
                }
            });
        }
    })
    .detach();
}

fn show_next(owner: AnyWindowHandle, cx: &mut App) {
    let queue = cx.global_mut::<Queue>();
    if queue.active.contains_key(&owner) {
        return;
    }
    let Some(pending) = queue.pending.get_mut(&owner) else {
        return;
    };
    let question = pending.pop_front();
    if pending.is_empty() {
        queue.pending.remove(&owner);
    }
    let Some(question) = question else {
        return;
    };
    let prompt = owner.update(cx, move |_, window, cx| {
        cx.global_mut::<Queue>().building = Some(question);
        let done = window.prompt(PromptLevel::Info, "", None, &[] as &[&str], cx);
        window.refresh();
        done
    });
    let Ok(prompt) = prompt else {
        cx.global_mut::<Queue>().pending.remove(&owner);
        return;
    };
    cx.spawn(async move |cx| {
        let _ = prompt.await;
        cx.update(|cx| {
            let queue = cx.global_mut::<Queue>();
            queue.active.remove(&owner);
            queue.cards.remove(&owner);
            let _ = owner.update(cx, |_, window, _| window.refresh());
            show_next(owner, cx);
        });
    })
    .detach();
}

pub fn ask(window: &Window, dialog: &Dialog) -> oneshot::Receiver<Option<Reply>> {
    enqueue(window, dialog, None)
}
#[cfg(windows)]
pub(crate) fn ask_with_confirmation(
    window: &Window,
    dialog: &Dialog,
    slots: Slots,
) -> oneshot::Receiver<Option<Reply>> {
    enqueue(window, dialog, Some(slots))
}
fn enqueue(
    window: &Window,
    dialog: &Dialog,
    slots: Option<Slots>,
) -> oneshot::Receiver<Option<Reply>> {
    let (answer, reply) = oneshot::channel();
    let question = Question { dialog: dialog.clone(), slots, answer: Some(answer) };
    send(Request::Ask(window.window_handle(), Box::new(question)));
    reply
}
/// The card of the dialog `window` shows, in window points, once it has been
/// laid out: what a native surface under it leaves open. The rest of the
/// window stays as it was — a dialog dims nothing.
pub(crate) fn card(window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
    cx.try_global::<Queue>()?.cards.get(&window.window_handle()).copied()
}

/// Keeps where the card is; a card that moved draws the window again, so
/// what it covers follows it.
fn place_card(card: Option<Bounds<Pixels>>, window: &mut Window, cx: &mut App) {
    let Some(card) = card else { return };
    if !cx.has_global::<Queue>() {
        return;
    }
    let owner = window.window_handle();
    if cx.global_mut::<Queue>().cards.insert(owner, card) != Some(card) {
        window.defer(cx, |window, _| window.refresh());
    }
}

pub fn dismiss(window: &Window) {
    send(Request::Dismiss(window.window_handle()));
}
fn send(request: Request) {
    REQUESTS.with_borrow(|sender| {
        if let Some(sender) = sender {
            let _ = sender.send(request);
        }
    });
}

struct Sheet {
    question: Question,
    /// The app's icon over the title, where the platform has one to show.
    icon: Option<ImageSource>,
    fields: Vec<Entity<TextField>>,
    focus: FocusHandle,
    buttons: Vec<FocusHandle>,
    detail_focus: FocusHandle,
    detail_scroll: gpui::ScrollHandle,
    /// The suppression checkbox, where the dialog has one: ticked, and its
    /// stop for Tab.
    suppressed: bool,
    suppression_focus: FocusHandle,
}
impl EventEmitter<PromptResponse> for Sheet {}
impl Focusable for Sheet {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields
            .first()
            .map_or_else(|| self.focus.clone(), |field| field.read(cx).focus_handle().clone())
    }
}
fn default_button(dialog: &Dialog) -> Option<usize> {
    dialog.default_action().or_else(|| {
        (dialog.actions.len() == 1 && dialog.actions[0].role == Role::Cancel).then_some(0)
    })
}
impl Sheet {
    fn new(mut question: Question, cx: &mut Context<Self>) -> Self {
        // Drawn in the app's style as it renders: a theme chosen while it
        // is open repaints it.
        cordis_ui_gpui::follow_style(cx);
        let mut fields = Vec::new();
        for field in &mut question.dialog.fields {
            let style = FormStyle {
                placeholder: field.placeholder.clone(),
                secure: field.kind != FieldKind::Text,
                prompt: Prompt::Subtle,
                leading: true,
            };
            let text = cx.new(|cx| {
                TextField::form(&field.initial, style, cx).with_focused_placeholder(true)
            });
            field.initial.zeroize();
            cx.subscribe(&text, |this, _, event, cx| match event {
                FieldEvent::Submit(_) => {
                    if let Some(i) = default_button(&this.question.dialog) {
                        this.finish(Some(i), cx);
                    }
                }
                FieldEvent::Cancel => this.finish(this.question.dialog.cancel_action(), cx),
                FieldEvent::Changed(_) => {}
            })
            .detach();
            fields.push(text);
        }
        let buttons = question.dialog.actions.iter().map(|_| cx.focus_handle()).collect();
        #[cfg(not(windows))]
        let icon = crate::platform::app_icon(Chrome::DIALOG_ICON).map(ImageSource::from);
        #[cfg(windows)]
        let icon = crate::platform::settings_icon(cx.svg_renderer()).map(ImageSource::from);
        Self {
            question,
            icon,
            fields,
            buttons,
            focus: cx.focus_handle(),
            detail_focus: cx.focus_handle(),
            detail_scroll: gpui::ScrollHandle::new(),
            suppressed: false,
            suppression_focus: cx.focus_handle(),
        }
    }
    fn finish(&mut self, selected: Option<usize>, cx: &mut Context<Self>) {
        let Some(answer) = self.question.answer.take() else {
            return;
        };
        let suppressed = self.suppressed && self.question.dialog.suppression.is_some();
        let reply = selected.map(|action| Reply {
            action,
            values: self.fields.iter().map(|field| field.read(cx).text().to_owned()).collect(),
            suppressed,
        });
        let _ = answer.send(reply);
        cx.emit(PromptResponse(selected.unwrap_or_default()));
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.prefer_character_input {
            return;
        }
        let key = &event.keystroke;
        let dialog = &self.question.dialog;
        if key.key == "tab"
            && !key.modifiers.control
            && !key.modifiers.alt
            && !key.modifiers.platform
        {
            let order = self
                .fields
                .iter()
                .map(|f| f.read(cx).focus_handle().clone())
                .chain(dialog.detail.as_ref().map(|_| self.detail_focus.clone()))
                .chain(dialog.suppression.as_ref().map(|_| self.suppression_focus.clone()))
                .chain(dialog.buttons().order().iter().map(|i| self.buttons[*i].clone()))
                .collect::<Vec<_>>();
            if !order.is_empty() {
                let focused = order.iter().position(|f| f.is_focused(window));
                let next = if key.modifiers.shift {
                    focused.map_or(order.len() - 1, |i| (i + order.len() - 1) % order.len())
                } else {
                    focused.map_or(0, |i| (i + 1) % order.len())
                };
                window.focus(&order[next], cx);
            }
            cx.stop_propagation();
            return;
        }
        let plain = !key.modifiers.modified();
        let pressed = key_binding(key);
        let focused = self.buttons.iter().position(|f| f.is_focused(window));
        if self.detail_focus.is_focused(window) {
            let scroll = &self.detail_scroll;
            let mut offset = scroll.offset();
            let page = scroll.bounds().size.height;
            match key.key.as_str() {
                "up" => offset.y += px(16.),
                "down" => offset.y -= px(16.),
                "pageup" => offset.y += page,
                "pagedown" => offset.y -= page,
                "home" => offset.y = px(0.),
                "end" => {
                    scroll.scroll_to_bottom();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                _ => {}
            }
            if offset != scroll.offset() {
                scroll.set_offset(offset);
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if plain && key.key == "space" && self.suppression_focus.is_focused(window) {
            cx.stop_propagation();
            if !event.is_held {
                self.toggle_suppressed(cx);
            }
            return;
        }
        // ⌘C copies what the dialog says, as an alert does, unless a
        // field has the caret: there it copies the field's selection.
        let copy = if cfg!(windows) { KeyBinding::CONTROL } else { KeyBinding::COMMAND };
        if pressed == KeyBinding::new("c", copy)
            && !self.fields.iter().any(|field| field.read(cx).focus_handle().is_focused(window))
        {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(dialog.text()));
            cx.stop_propagation();
            return;
        }
        let action = match key.key.as_str() {
            "escape" if plain => dialog.cancel_action(),
            "enter" if plain => focused.or_else(|| default_button(dialog)),
            "space" if plain && focused.is_some() => focused,
            _ => self.shortcut(&pressed),
        };
        if let Some(i) = action {
            cx.stop_propagation();
            if !event.is_held {
                self.finish(Some(i), cx);
            }
        } else if plain && key.key == "enter" {
            cx.stop_propagation();
        }
    }
    fn shortcut(&self, key: &KeyBinding) -> Option<usize> {
        let dialog = &self.question.dialog;
        if let Some(slots) = &self.question.slots {
            return slots
                .iter()
                .flatten()
                .any(|slot| slot == key)
                .then(|| dialog.actions.iter().position(|a| a.role == Role::Destructive))
                .flatten();
        }
        let primary = if cfg!(windows) { KeyBinding::CONTROL } else { KeyBinding::COMMAND };
        dialog.actions.iter().position(|a| {
            a.shortcuts.iter().any(|s| match *s {
                Shortcut::Command(ch) => *key == KeyBinding::new(&ch.to_string(), primary),
                Shortcut::CommandOption(ch) => {
                    *key == KeyBinding::new(&ch.to_string(), primary | KeyBinding::ALT)
                }
                Shortcut::Enter => false,
            })
        })
    }
}

impl Sheet {
    fn toggle_suppressed(&mut self, cx: &mut Context<Self>) {
        self.suppressed = !self.suppressed;
        cx.notify();
    }

    /// The suppression checkbox, over the buttons at the leading edge.
    fn suppression(&self, ink: ControlInk, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let label = self.question.dialog.suppression.clone()?;
        let control = checkbox(ink, size(ink), "dialog-suppression", label, self.suppressed)
            .debug_selector(|| "dialog-suppression".to_owned())
            .tab_index(0)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_suppressed(cx)));
        Some(div().flex().flex_row().child(focus_ring(control, &self.suppression_focus, ink)))
    }

    /// A detail — a diff — across the dialog under its text, scrolling
    /// once it is tall.
    fn detail(&self) -> Option<gpui::Stateful<gpui::Div>> {
        self.question.dialog.detail.as_ref().map(|detail| {
            div()
                .id("dialog-detail")
                .w_full()
                .tab_index(0)
                .track_focus(&self.detail_focus)
                .track_scroll(&self.detail_scroll)
                .max_h(px(DETAIL_HEIGHT))
                .overflow_y_scroll()
                .font_family(cordis_ui_gpui::MONO_FONT)
                .text_size(px(Chrome::DETAIL))
                .children(detail.lines().map(|line| {
                    div()
                        .when(line.starts_with('+'), |row| row.text_color(rgb(DIFF_ADDED)))
                        .when(line.starts_with('-'), |row| row.text_color(rgb(DIFF_REMOVED)))
                        .child(line.to_owned())
                }))
        })
    }

    /// The title and the message, beside the app's icon.
    fn text(&self, ink: Ink) -> gpui::Div {
        let dialog = &self.question.dialog;
        // Text no taller than the icon is centred against it.
        let words = div()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(Chrome::DIALOG_ICON))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(Chrome::SPACE_SMALL))
            .child(
                div()
                    .debug_selector(|| "dialog-title".to_owned())
                    .font_weight(FontWeight::BOLD)
                    .child(dialog.title.clone()),
            )
            .children(dialog.message.clone().map(|message| {
                div()
                    .debug_selector(|| "dialog-message".to_owned())
                    .text_size(px(Chrome::TITLE))
                    .text_color(rgb(ink.subtle).opacity(ink.subtle_alpha))
                    .child(message)
            }));
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(Chrome::SPACE_INSET))
            .children(self.icon.clone().map(|icon| {
                div()
                    .debug_selector(|| "dialog-icon".to_owned())
                    .flex_none()
                    .size(px(Chrome::DIALOG_ICON))
                    .child(img(icon).size_full())
            }))
            .child(words)
    }

    /// The fields, stacked, each in Settings' frame; its prompt is its label.
    fn fields(&self, ink: ControlInk, window: &Window, cx: &App) -> gpui::Div {
        let field = |field: &Entity<TextField>| {
            let focused = field.read(cx).focus_handle().is_focused(window);
            field_frame(ink, size(ink), focused).w_full().child(field.clone())
        };
        div().flex().flex_col().gap(px(Chrome::SPACE_GROUP)).children(self.fields.iter().map(field))
    }

    /// The buttons: Cancel then Return's verb, centred under the question,
    /// or stacked across the dialog when there are three or more. Return's
    /// is the accent; a destructive verb is red.
    fn buttons(&self, ink: ControlInk, cx: &mut Context<Self>) -> gpui::Div {
        let dialog = &self.question.dialog;
        let layout = dialog.buttons();
        let stacked = matches!(layout, Buttons::Stack(_));
        let default = default_button(dialog);
        let buttons: Vec<_> = layout
            .order()
            .iter()
            .map(|&i| {
                let action = &dialog.actions[i];
                let role = ButtonRole {
                    default: default == Some(i),
                    destructive: action.role == Role::Destructive,
                    enabled: true,
                };
                let chip = button(ink, size(ink), ("dialog-action", i), action.title.clone(), role)
                    .debug_selector(move || format!("dialog-action-{i}"))
                    .min_w(px(BUTTON_MIN_WIDTH))
                    .when(stacked, |chip| chip.w_full())
                    .tab_index(0)
                    .cursor_pointer()
                    .active(|style| style.opacity(PRESSED_OPACITY))
                    .on_click(cx.listener(move |this, _, _, cx| this.finish(Some(i), cx)));
                focus_ring(chip, &self.buttons[i], ink)
            })
            .collect();
        div()
            .flex()
            .gap(px(Chrome::SPACE_GROUP))
            .map(|row| if stacked { row.flex_col() } else { row.flex_row().justify_center() })
            .children(buttons)
    }
}

/// A Mac control, in the style's corners.
fn size(ink: ControlInk) -> ControlSize {
    ControlSize { radius: ink.chrome.radius.control, ..ControlSize::MAC }
}

/// How tall a dialog's detail (a diff) grows before it scrolls.
const DETAIL_HEIGHT: f32 = 210.0;
/// A detail's added and removed lines.
const DIFF_ADDED: u32 = 0x29864B;
const DIFF_REMOVED: u32 = 0xBB493F;
/// How far a dialog keeps from the window's edges.
const WINDOW_MARGIN: f32 = Chrome::MARGIN;
/// A button held down.
const PRESSED_OPACITY: f32 = 0.8;

impl Render for Sheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::current(cx);
        let ink = tokens.chrome;
        let controls = ControlInk::on_surface(ink);
        let dialog = &self.question.dialog;
        let viewport = window.viewport_size();
        let width =
            (viewport.width - px(WINDOW_MARGIN * 2.0)).clamp(px(1.), px(Chrome::DIALOG_WIDTH));
        let title = dialog.title.clone();
        let fields = (!self.fields.is_empty()).then(|| self.fields(controls, window, cx));
        let suppression = self.suppression(controls, cx);
        div()
            .on_children_prepainted(|cards, window, cx| {
                place_card(cards.first().copied(), window, cx);
            })
            .id("workspace-question")
            .role(gpui::Role::Dialog)
            .aria_label(title)
            .size_full()
            .occlude()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .flex()
            .justify_center()
            .items_center()
            .child(
                // Every window the app opens is the app's material: over
                // glass the card is a veil on the window's blur, not an
                // opaque slab on it.
                menu_surface(ink, surface_fill(&tokens, Layer::InWindow))
                    .id("question-content")
                    .debug_selector(|| "dialog-card".to_owned())
                    .w(width)
                    .max_h(viewport.height - px(WINDOW_MARGIN))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(Chrome::SPACE_INSET))
                    .p(px(Chrome::DIALOG_INSET - Chrome::HAIRLINE))
                    .when(ink.contrast.is_none(), |card| card.shadow_md())
                    .font_family(SYSTEM_FONT)
                    .text_size(px(Chrome::MENU_TEXT))
                    .line_height(gpui::relative(LINE))
                    .text_color(rgb(ink.text).opacity(ink.text_alpha))
                    .child(self.text(ink))
                    .children(self.detail())
                    .children(fields)
                    .children(suppression)
                    .child(self.buttons(controls, cx)),
            )
    }
}

/// A dialog drawn as it is asked, in the app's style, answered by nobody:
/// what the snapshot shows.
#[cfg(feature = "snapshot")]
pub(crate) fn sample(dialog: &Dialog, cx: &mut App) -> gpui::AnyView {
    let question = Question { dialog: dialog.clone(), slots: None, answer: None };
    cx.new(|cx| Sheet::new(question, cx)).into()
}

#[cfg(all(test, feature = "snapshot"))]
mod tests {
    use super::*;
    use cordis_desktop_core::dialog::{Action, Field};
    #[gpui::test]
    fn queued_prompts_restore_focus_after_the_last_answer(cx: &mut gpui::TestAppContext) {
        cx.update(install);
        let (original, cx) = cx.add_window_view(|window, cx| TextField::new("tab", window, cx));
        let login = Dialog::new(
            "Connect",
            None,
            vec![Field::new("Code", FieldKind::Code)],
            vec![Action::cancel("Cancel"), Action::confirm("Connect")],
        );
        let destructive = Dialog::confirm("Close?", None, "Close", Role::Destructive, vec![]);
        let (mut login, mut close) =
            cx.update(|window, _| (ask(window, &login), ask(window, &destructive)));
        cx.run_until_parked();
        assert!(cx.update(|window, _| window.has_active_prompt()));
        assert!(!cx.update(|window, cx| original.read(cx).focus_handle().is_focused(window)));
        cx.simulate_input("123456");
        cx.simulate_keystrokes("enter");
        assert_eq!(login.try_recv().unwrap(), Some(Reply::new(1, vec!["123456".to_owned()])));
        cx.simulate_keystrokes("enter");
        assert!(matches!(close.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        cx.simulate_keystrokes("escape");
        assert_eq!(close.try_recv().unwrap().unwrap().action, 0);
        assert!(!cx.update(|window, _| window.has_active_prompt()));
        assert!(cx.update(|window, cx| original.read(cx).focus_handle().is_focused(window)));
    }
    /// The checkbox is a stop for Tab and Space ticks it; the answer says so
    /// whichever button gives it. The card is what the window says it covers.
    #[gpui::test]
    fn a_ticked_checkbox_goes_with_the_answer(cx: &mut gpui::TestAppContext) {
        cx.update(install);
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        cx.simulate_resize(gpui::size(px(640.), px(480.)));
        let paste = Dialog::confirm("Paste multiple lines?", None, "Paste", Role::Confirm, vec![])
            .with_suppression("Don't Ask Again");
        let mut answer = cx.update(|window, _| ask(window, &paste));
        cx.run_until_parked();
        assert!(cx.debug_bounds("dialog-suppression").is_some());
        let drawn = cx.debug_bounds("dialog-card").expect("an alert is drawn");
        assert_eq!(cx.update(|window, cx| card(window, cx)), Some(drawn));
        cx.simulate_keystrokes("tab space enter");
        let reply = answer.try_recv().unwrap().expect("answered");
        assert!(paste.affirms(&reply) && reply.suppressed);
        cx.run_until_parked();
        assert_eq!(cx.update(|window, cx| card(window, cx)), None, "gone with the dialog");
        // Left alone, it is not ticked.
        let mut answer = cx.update(|window, _| ask(window, &paste));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        assert!(!answer.try_recv().unwrap().expect("answered").suppressed);
    }

    /// Asks `dialog` in a roomy window and hands back the drawn card's bounds.
    fn shown<'a>(
        dialog: &Dialog,
        cx: &'a mut gpui::TestAppContext,
    ) -> (&'a mut gpui::VisualTestContext, gpui::Bounds<gpui::Pixels>) {
        cx.update(install);
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        cx.simulate_resize(gpui::size(px(640.), px(480.)));
        let _answer = cx.update(|window, _| ask(window, dialog));
        cx.run_until_parked();
        let card = cx.debug_bounds("dialog-card").expect("an alert is drawn");
        (cx, card)
    }

    #[gpui::test]
    fn a_question_centres_cancel_then_the_verb_under_it(cx: &mut gpui::TestAppContext) {
        let close = Dialog::confirm(
            "Close vim?",
            Some("vim may stop.".into()),
            "Close",
            Role::Destructive,
            vec![],
        );
        let (cx, card) = shown(&close, cx);
        let inset = px(Chrome::DIALOG_INSET);
        assert_eq!(card.size.width, px(Chrome::DIALOG_WIDTH));
        if let Some(icon) = cx.debug_bounds("dialog-icon") {
            assert_eq!(icon.size.width, px(Chrome::DIALOG_ICON));
            assert_eq!(icon.origin, card.origin + gpui::point(inset, inset));
        }
        let title = cx.debug_bounds("dialog-title").expect("title");
        let message = cx.debug_bounds("dialog-message").expect("message");
        assert!(message.top() >= title.bottom());
        let cancel = cx.debug_bounds("dialog-action-0").expect("cancel");
        let verb = cx.debug_bounds("dialog-action-1").expect("verb");
        assert_eq!(cancel.top(), verb.top());
        assert_eq!(cancel.size.height, px(ControlSize::MAC.outer()));
        assert!(cancel.size.width >= px(BUTTON_MIN_WIDTH));
        assert_eq!(verb.left(), cancel.right() + px(Chrome::SPACE_GROUP));
        let (leading, trailing) = (cancel.left() - card.left(), card.right() - verb.right());
        assert!((leading - trailing).abs() <= px(1.0), "{leading:?} either side, not {trailing:?}");
        assert_eq!(verb.bottom(), card.bottom() - inset);
        assert!(cancel.top() > message.bottom());
    }

    #[gpui::test]
    fn a_form_stacks_its_field_across_the_dialog_over_the_buttons(cx: &mut gpui::TestAppContext) {
        let code = Dialog::new(
            "Arrhenius",
            None,
            vec![Field::new("Verification code", FieldKind::Code)],
            vec![Action::cancel("Cancel"), Action::confirm("Continue")],
        );
        let (cx, card) = shown(&code, cx);
        let inset = px(Chrome::DIALOG_INSET);
        assert!(cx.debug_bounds("dialog-message").is_none(), "no message, no line for one");
        let title = cx.debug_bounds("dialog-title").expect("title");
        let field = cx.debug_bounds("text-field").expect("field");
        assert!(field.top() > title.bottom());
        assert!(field.left() > card.left() + inset && field.right() < card.right() - inset);
        let cancel = cx.debug_bounds("dialog-action-0").expect("cancel");
        assert!(cancel.top() > field.bottom());
    }

    #[gpui::test]
    fn three_buttons_stack_the_primary_over_the_rest_and_cancel_last(
        cx: &mut gpui::TestAppContext,
    ) {
        let unsaved = Dialog::new(
            "Unsaved changes",
            None,
            Vec::new(),
            vec![
                Action::cancel("Cancel"),
                Action { title: "Discard".into(), role: Role::Destructive, shortcuts: Vec::new() },
                Action::confirm("Save"),
            ],
        );
        let (cx, card) = shown(&unsaved, cx);
        let [cancel, discard, save] = ["dialog-action-0", "dialog-action-1", "dialog-action-2"]
            .map(|selector| cx.debug_bounds(selector).expect("button"));
        assert!(save.bottom() < discard.top() && discard.bottom() < cancel.top());
        let width = card.size.width - px(Chrome::DIALOG_INSET * 2.0);
        assert!([save, discard, cancel].iter().all(|button| button.size.width == width));
    }

    /// The dialog is the chrome's: its card on the theme's surface, Return's
    /// button in the theme's accent — not a palette of its own.
    #[gpui::test]
    fn a_dialog_is_drawn_in_the_apps_style(cx: &mut gpui::TestAppContext) {
        let ink = Ink { accent: 0xBD93F9, ..Ink::for_dark(true).on(0x282A36) };
        let paste = Dialog::confirm("Paste?", None, "Paste", Role::Confirm, Vec::new());
        let (_, cx) = cx.add_window_view(|_, cx| {
            crate::theme::set_style(ink, None, cx);
            Over(sample(&paste, cx))
        });
        cx.simulate_resize(gpui::size(px(640.), px(480.)));
        cx.run_until_parked();
        let filled = |cx: &mut gpui::VisualTestContext, selector: &'static str, rgb: u32| {
            let bounds = cx.debug_bounds(selector).expect("drawn");
            let fill: gpui::Hsla = gpui::rgb(rgb).into();
            cx.update(|window, _| {
                let at = gpui::point(bounds.left() + px(2.), bounds.top() + px(4.))
                    .scale(window.scale_factor());
                window.painted_quads().iter().any(|quad| {
                    quad.background.as_solid() == Some(fill) && quad.bounds.contains(&at)
                })
            })
        };
        assert!(filled(cx, "dialog-card", 0x282A36));
        assert!(filled(cx, "dialog-action-1", 0xBD93F9));
        // A theme chosen while it is open repaints it.
        let light = Ink { accent: 0xFF8800, ..Ink::for_dark(false).on(0xF7F8FA) };
        cx.update(|_, cx| crate::theme::set_style(light, None, cx));
        cx.run_until_parked();
        assert!(filled(cx, "dialog-card", 0xF7F8FA));
        assert!(filled(cx, "dialog-action-1", 0xFF8800));
    }

    struct Over(gpui::AnyView);
    impl Render for Over {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    #[cfg(windows)]
    #[gpui::test]
    fn closing_accepts_either_configured_chord_but_ignores_autorepeat(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(install);
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        let dialog = Dialog::confirm("Close?", None, "Close", Role::Destructive, vec![]);
        let slots = [
            Some(KeyBinding::new("w", KeyBinding::CONTROL)),
            Some(KeyBinding::new("q", KeyBinding::ALT)),
        ];
        for chord in ["ctrl-w", "alt-q"] {
            let mut answer =
                cx.update(|window, _| ask_with_confirmation(window, &dialog, slots.clone()));
            cx.run_until_parked();
            cx.simulate_event(KeyDownEvent {
                keystroke: gpui::Keystroke::parse(chord).unwrap(),
                is_held: true,
                prefer_character_input: false,
            });
            assert!(matches!(answer.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
            cx.simulate_keystrokes(chord);
            assert_eq!(answer.try_recv().unwrap().unwrap().action, 1);
        }
    }
    #[gpui::test]
    fn dismiss_cancels_the_active_question_and_preserves_a_queued_notice(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(install);
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        let (mut first, mut second) = cx.update(|window, _| {
            let first = ask(window, &Dialog::notice("Connecting", ""));
            let second = ask(window, &Dialog::notice("Done", ""));
            dismiss(window);
            (first, second)
        });
        cx.run_until_parked();
        assert_eq!(first.try_recv().unwrap(), None);
        cx.simulate_keystrokes("enter");
        assert_eq!(second.try_recv().unwrap().unwrap().action, 0);
    }
}
