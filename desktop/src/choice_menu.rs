//! Desktop command and context menus, drawn from the core's existing menu entries.
use cordis_desktop_core::tab_menu::Entry;
use cordis_ui_gpui::{
    Ink,
    menu::{self, MenuText},
};
use gpui::{
    App, Bounds, Context, FocusHandle, KeyDownEvent, Pixels, Point, Role, ScrollHandle, Window,
    WindowBounds, WindowKind, WindowOptions, div, point, prelude::*, px, size,
};
use tokio::sync::oneshot;

pub(crate) struct Anchor {
    control: Bounds<Pixels>,
    above: bool,
    align_right: bool,
}

impl Anchor {
    pub(crate) fn at(position: Point<Pixels>) -> Self {
        Self {
            control: Bounds::new(position, size(px(0.), px(0.))),
            above: false,
            align_right: false,
        }
    }
    #[cfg(windows)]
    pub(crate) fn below(control: Bounds<Pixels>) -> Self {
        Self { control, above: false, align_right: true }
    }
    #[cfg(windows)]
    pub(crate) fn button(rect: cordis_ui::Rect, above: bool) -> Self {
        Self {
            control: Bounds::new(
                point(px(rect.x), px(rect.y)),
                size(px(rect.width), px(rect.height)),
            ),
            above,
            align_right: true,
        }
    }
    pub(crate) fn show(
        self,
        entries: &[Entry],
        owner: &Window,
        cx: &mut App,
    ) -> oneshot::Receiver<usize> {
        let display = owner.display(cx);
        let mut anchor = self;
        anchor.control.origin += owner.bounds().origin;
        anchor.show_on_screen(entries, display, Some(owner.window_handle()), cx)
    }
    pub(crate) fn show_on_screen(
        self,
        entries: &[Entry],
        display: Option<std::rc::Rc<dyn gpui::PlatformDisplay>>,
        owner: Option<gpui::AnyWindowHandle>,
        cx: &mut App,
    ) -> oneshot::Receiver<usize> {
        let (answer, choice) = oneshot::channel();
        if entries.is_empty() {
            return choice;
        }
        let Some(display) = display else {
            return choice;
        };
        let visible = display.visible_bounds();
        let width = px(300.).min(visible.size.width);
        let limit = visible.size.height.min(px(480.));
        let height = px(Self::list_height(entries)).min(limit);
        let expanded = px(Self::expanded_height(entries)).min(limit);
        let origin = self.control.origin;
        let x =
            if self.align_right { origin.x + self.control.size.width - width } else { origin.x };
        let below = origin.y + self.control.size.height;
        let above = origin.y - expanded;
        let y = if self.above && above >= visible.top()
            || below + expanded > visible.bottom() && above >= visible.top()
        {
            above
        } else {
            below
        };
        let origin = point(
            x.clamp(visible.left(), visible.right() - width),
            y.clamp(visible.top(), visible.bottom() - expanded),
        );
        let bounds = Bounds::new(origin, size(width, height));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id: Some(display.id()),
            titlebar: None,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let entries = entries.to_vec();
        let _ = cx.open_window(options, move |window, cx| {
            cx.new(|cx| ChoiceMenu::new(entries, answer, limit, owner, window, cx))
        });
        choice
    }
    fn expanded_height(entries: &[Entry]) -> f32 {
        entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Submenu { entries, .. } => Some(
                    Self::expanded_height(entries).max(Self::list_height(entries) + menu::MENU_ROW),
                ),
                _ => None,
            })
            .fold(Self::list_height(entries), f32::max)
    }
    fn list_height(entries: &[Entry]) -> f32 {
        entries
            .iter()
            .map(
                |e| if matches!(e, Entry::Separator) { menu::MENU_DIVIDER } else { menu::MENU_ROW },
            )
            .sum::<f32>()
            + 12.
    }
}

struct ChoiceMenu {
    entries: Vec<Entry>,
    parents: Vec<(Vec<Entry>, usize)>,
    selected: Option<usize>,
    answer: Option<oneshot::Sender<usize>>,
    limit: Pixels,
    focus: FocusHandle,
    owner: Option<gpui::AnyWindowHandle>,
    scroll: ScrollHandle,
}

fn enabled(entry: &Entry) -> bool {
    match entry {
        Entry::Item { enabled, .. } => *enabled,
        Entry::Submenu { entries, .. } => !entries.is_empty(),
        Entry::Separator => false,
    }
}

impl ChoiceMenu {
    fn new(
        entries: Vec<Entry>,
        answer: oneshot::Sender<usize>,
        limit: Pixels,
        owner: Option<gpui::AnyWindowHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe_window_activation(window, |this, window, _| {
            if !window.is_window_active() {
                this.answer.take();
                window.remove_window();
            }
        })
        .detach();
        let selected = entries.iter().position(enabled);
        Self {
            entries,
            parents: vec![],
            selected,
            answer: Some(answer),
            limit,
            focus,
            owner,
            scroll: ScrollHandle::new(),
        }
    }
    fn close(&mut self, window: &mut Window, cx: &mut App) {
        self.answer.take();
        window.remove_window();
        if let Some(owner) = self.owner {
            let _ = owner.update(cx, |_, window, _| window.activate_window());
        }
    }

    fn resize(&self, window: &mut Window) {
        let back = if self.parents.is_empty() { 0. } else { menu::MENU_ROW };
        let height = px(Anchor::list_height(&self.entries) + back).min(self.limit);
        window.resize(size(window.viewport_size().width, height));
    }
    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match &self.entries[index] {
            Entry::Item { enabled: true, choice, .. } => {
                if let Some(answer) = self.answer.take() {
                    let _ = answer.send(*choice);
                }
                self.close(window, cx);
            }
            Entry::Submenu { entries, .. } if !entries.is_empty() => {
                let children = entries.clone();
                let parent = std::mem::replace(&mut self.entries, children);
                self.parents.push((parent, index));
                self.selected = self.entries.iter().position(enabled);
                self.scroll = ScrollHandle::new();
                self.resize(window);
                cx.notify();
            }
            _ => {}
        }
    }
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((parent, index)) = self.parents.pop() {
            self.entries = parent;
            self.selected = Some(index);
            self.resize(window);
            self.scroll.scroll_to_item(index);
            cx.notify();
        } else {
            self.close(window, cx);
        }
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        match key {
            "up" | "down" => {
                let len = self.entries.len();
                let start = self.selected.unwrap_or_default();
                self.selected = (1..=len)
                    .map(|d| if key == "up" { (start + len - d) % len } else { (start + d) % len })
                    .find(|i| enabled(&self.entries[*i]));
            }
            "home" => self.selected = self.entries.iter().position(enabled),
            "end" => self.selected = self.entries.iter().rposition(enabled),
            "enter" | "space" => {
                if let Some(i) = self.selected {
                    self.pick(i, window, cx);
                }
            }
            "right" => {
                if let Some(i) = self.selected
                    && matches!(self.entries[i], Entry::Submenu { .. })
                {
                    self.pick(i, window, cx);
                }
            }
            "escape" | "left" => self.back(window, cx),
            text if !event.keystroke.modifiers.modified() && text.chars().count() == 1 => {
                let len = self.entries.len();
                let start = self.selected.unwrap_or_default();
                if let Some(index) = (1..=len).map(|d| (start + d) % len).find(|&i| {
                    let entry = &self.entries[i];
                    enabled(entry)
                        && match entry {
                            Entry::Item { title, .. } | Entry::Submenu { title, .. } => {
                                title.to_lowercase().starts_with(&text.to_lowercase())
                            }
                            Entry::Separator => false,
                        }
                }) {
                    self.selected = Some(index);
                }
            }
            _ => return,
        }
        if let Some(i) = self.selected {
            self.scroll.scroll_to_item(i);
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for ChoiceMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = crate::platform::contrast_ink()
            .unwrap_or_else(|| Ink::for_appearance(window.appearance()));
        let rows = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let (title, checked, submenu) = match entry {
                    Entry::Item { title, checked, .. } => (title, *checked, false),
                    Entry::Submenu { title, .. } => (title, false, true),
                    Entry::Separator => return menu::menu_divider(ink).into_any_element(),
                };
                let enabled = enabled(entry);
                let row = if enabled {
                    menu::menu_row(
                        index,
                        "command-menu-item",
                        self.selected == Some(index),
                        ink,
                        cx.listener(move |this, _, window, cx| this.pick(index, window, cx)),
                    )
                } else {
                    menu::menu_line(index).opacity(0.5)
                };
                row.role(Role::MenuItem)
                    .aria_label(title.clone())
                    .child(div().w(px(12.)).child(if checked { "✓" } else { "" }))
                    .child(
                        menu::menu_label(
                            ink,
                            title.split('\t').next().unwrap_or(title),
                            MenuText::Title,
                        )
                        .flex_1(),
                    )
                    .children(
                        title
                            .split_once('\t')
                            .map(|(_, shortcut)| menu::menu_label(ink, shortcut, MenuText::Detail)),
                    )
                    .when(submenu, |row| row.child("›"))
                    .into_any_element()
            })
            .collect();
        menu::menu_frame(ink, menu::menu_fill(ink, false, 1.))
            .size_full()
            .flex()
            .flex_col()
            .p(px(4.))
            .id("desktop-command-menu")
            .role(Role::Menu)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .when(!self.parents.is_empty(), |menu| {
                menu.child(
                    menu::menu_row(
                        "back",
                        "command-menu-back",
                        false,
                        ink,
                        cx.listener(|this, _, window, cx| this.back(window, cx)),
                    )
                    .child("‹ Back"),
                )
            })
            .child(
                menu::menu_list("command-menu-list", rows)
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll(),
            )
    }
}

#[cfg(all(test, feature = "snapshot"))]
mod tests {
    use super::*;
    #[gpui::test]
    fn keyboard_selection_returns_the_nested_action_index(cx: &mut gpui::TestAppContext) {
        let entries = vec![Entry::Submenu {
            title: "File".into(),
            entries: vec![
                Entry::Item { title: "Closed".into(), enabled: false, checked: false, choice: 8 },
                Entry::Separator,
                Entry::Item { title: "Open".into(), enabled: true, checked: true, choice: 19 },
            ],
        }];
        let (send, mut reply) = oneshot::channel();
        let (_, cx) = cx.add_window_view(|window, cx| {
            ChoiceMenu::new(entries, send, px(300.), None, window, cx)
        });
        cx.simulate_keystrokes("right left right enter");
        assert_eq!(reply.try_recv().ok(), Some(19));
    }
    #[gpui::test]
    fn escape_cancels_without_choosing_the_highlighted_entry(cx: &mut gpui::TestAppContext) {
        let entries =
            vec![Entry::Item { title: "Quit".into(), enabled: true, checked: false, choice: 1 }];
        let (send, mut reply) = oneshot::channel();
        let (_menu, cx) = cx.add_window_view(|window, cx| {
            ChoiceMenu::new(entries, send, px(300.), None, window, cx)
        });
        cx.simulate_keystrokes("escape");
        assert!(matches!(reply.try_recv(), Err(oneshot::error::TryRecvError::Closed)));
    }
}
