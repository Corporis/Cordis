//! Application dialogs drawn within their owning GPUI window.
use crate::commands::{Slots, key_binding};
use cordis_desktop_core::{
    dialog::{Dialog, FieldKind, Reply, Role, Shortcut},
    keys::KeyBinding,
};
use cordis_ui_gpui::{FieldEvent, FormStyle, Ink, TextField};
use gpui::{
    AnyWindowHandle, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    KeyDownEvent, PromptLevel, PromptResponse, WeakEntity, Window, div, prelude::*, px, rgb,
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
    Ask(AnyWindowHandle, Question),
    Dismiss(AnyWindowHandle),
}
thread_local! { static REQUESTS:RefCell<Option<mpsc::UnboundedSender<Request>>>=const {RefCell::new(None)}; }

#[derive(Default)]
struct Queue {
    pending: HashMap<AnyWindowHandle, VecDeque<Question>>,
    active: HashMap<AnyWindowHandle, WeakEntity<Sheet>>,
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
        let sheet = cx.new(|cx| Sheet::new(question, window, cx));
        cx.global_mut::<Queue>().active.insert(window.window_handle(), sheet.downgrade());
        handle.with_view(sheet, window, cx)
    });
    cx.spawn(async move |cx| {
        while let Some(request) = requests.recv().await {
            cx.update(|cx| match request {
                Request::Ask(owner, question) => {
                    cx.global_mut::<Queue>().pending.entry(owner).or_default().push_back(question);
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
            cx.global_mut::<Queue>().active.remove(&owner);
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
    send(Request::Ask(window.window_handle(), question));
    reply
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
    fields: Vec<Entity<TextField>>,
    focus: FocusHandle,
    buttons: Vec<FocusHandle>,
    detail_focus: FocusHandle,
    detail_scroll: gpui::ScrollHandle,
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
    fn new(mut question: Question, window: &Window, cx: &mut Context<Self>) -> Self {
        let ink = crate::platform::contrast_ink()
            .unwrap_or_else(|| Ink::for_appearance(window.appearance()));
        let mut fields = Vec::new();
        for field in &mut question.dialog.fields {
            let style = FormStyle {
                placeholder: field.placeholder.clone(),
                secure: field.kind != FieldKind::Text,
                subtle: ink.subtle,
                subtle_alpha: ink.subtle_alpha,
                leading: true,
            };
            let text = cx.new(|cx| {
                TextField::form(&field.initial, style, ink.text, ink.accent, cx)
                    .with_contrast(ink.contrast)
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
        Self {
            question,
            fields,
            buttons,
            focus: cx.focus_handle(),
            detail_focus: cx.focus_handle(),
            detail_scroll: gpui::ScrollHandle::new(),
        }
    }
    fn finish(&mut self, selected: Option<usize>, cx: &mut Context<Self>) {
        let Some(answer) = self.question.answer.take() else {
            return;
        };
        let reply = selected.map(|action| Reply {
            action,
            values: self.fields.iter().map(|field| field.read(cx).text().to_owned()).collect(),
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
                .chain(dialog.button_order().into_iter().map(|i| self.buttons[i].clone()))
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
                "c" if (if cfg!(windows) {
                    key.modifiers.control
                } else {
                    key.modifiers.platform
                }) =>
                {
                    if let Some(detail) = &dialog.detail {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(detail.clone()));
                    }
                    cx.stop_propagation();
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

impl Render for Sheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = crate::platform::contrast_ink()
            .unwrap_or_else(|| Ink::for_appearance(window.appearance()));
        for field in &self.fields {
            field.update(cx, |field, cx| field.set_ink(ink, cx));
        }
        let dialog = &self.question.dialog;
        let width = (window.viewport_size().width - px(24.)).clamp(px(1.), px(464.));
        let details = dialog.detail.as_ref().map(|detail| {
            div()
                .id("dialog-detail")
                .tab_index(0)
                .track_focus(&self.detail_focus)
                .track_scroll(&self.detail_scroll)
                .max_h(px(210.))
                .overflow_y_scroll()
                .font_family(cordis_ui_gpui::MONO_FONT)
                .text_size(px(12.))
                .children(detail.lines().map(|line| {
                    div()
                        .when(line.starts_with('+'), |row| row.text_color(rgb(0x29864b)))
                        .when(line.starts_with('-'), |row| row.text_color(rgb(0xbb493f)))
                        .child(line.to_owned())
                }))
        });
        let fields = self.fields.iter().zip(&dialog.fields).map(|(field, description)| {
            div().flex().flex_col().gap(px(3.)).child(description.placeholder.clone()).child(
                div()
                    .h(px(30.))
                    .px(px(6.))
                    .border_1()
                    .border_color(rgb(ink.separator))
                    .rounded(px(4.))
                    .child(field.clone()),
            )
        });
        let actions = dialog.button_order().into_iter().map(|i| {
            let action = &dialog.actions[i];
            div()
                .id(("dialog-action", i))
                .role(gpui::Role::Button)
                .aria_label(action.title.clone())
                .track_focus(&self.buttons[i])
                .tab_index(0)
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(ink.separator))
                .px(px(12.))
                .py(px(4.))
                .cursor_pointer()
                .when(default_button(dialog) == Some(i), |button| {
                    button.border_color(rgb(ink.accent))
                })
                .focus_visible(|style| style.border_color(rgb(ink.accent)))
                .when(action.role == Role::Destructive, |button| button.text_color(rgb(0xc64539)))
                .child(action.title.clone())
                .on_click(cx.listener(move |this, _, _, cx| this.finish(Some(i), cx)))
        });
        div()
            .id("workspace-question")
            .role(gpui::Role::Dialog)
            .aria_label(dialog.title.clone())
            .size_full()
            .occlude()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .flex()
            .justify_center()
            .items_center()
            .bg(gpui::black().opacity(0.25))
            .child(
                div()
                    .id("question-content")
                    .w(width)
                    .max_h(window.viewport_size().height - px(12.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(16.))
                    .rounded(px(8.))
                    .text_size(px(13.))
                    .bg(rgb(ink.surface))
                    .text_color(rgb(ink.text))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_size(px(16.))
                            .child(dialog.title.clone()),
                    )
                    .children(dialog.message.clone())
                    .children(details)
                    .children(fields)
                    .child(div().flex().flex_wrap().justify_end().gap(px(6.)).children(actions)),
            )
    }
}

#[cfg(all(test, feature = "snapshot"))]
mod tests {
    use super::*;
    use cordis_desktop_core::dialog::{Action, Field};
    #[gpui::test]
    fn prompts_stay_on_their_owner_and_advance_in_order(cx: &mut gpui::TestAppContext) {
        cx.update(install);
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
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
        cx.simulate_input("123456");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            login.try_recv().unwrap(),
            Some(Reply { action: 1, values: vec!["123456".to_owned()] })
        );
        cx.simulate_keystrokes("enter");
        assert!(matches!(close.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        cx.simulate_keystrokes("escape");
        assert_eq!(close.try_recv().unwrap().unwrap().action, 0);
        assert!(!cx.update(|window, _| window.has_active_prompt()));
    }
    #[gpui::test]
    fn dismissing_restores_the_original_field_focus(cx: &mut gpui::TestAppContext) {
        cx.update(install);
        let (original, cx) =
            cx.add_window_view(|window, cx| TextField::new("tab", 0, 0x327ecc, window, cx));
        let mut answer = cx.update(|window, _| ask(window, &Dialog::notice("Active jobs", "")));
        cx.run_until_parked();
        assert!(!cx.update(|window, cx| original.read(cx).focus_handle().is_focused(window)));
        cx.simulate_keystrokes("escape");
        assert!(answer.try_recv().unwrap().is_some());
        assert!(cx.update(|window, cx| original.read(cx).focus_handle().is_focused(window)));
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
