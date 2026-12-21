//! Corporis desktop. Edit Cordis/shared/desktop/form.rs and run scripts/sync_desktop.py.
//! Sidebar, page title, independent scroll positions and keyboard navigation.
//! The app supplies its tabs, page contents and semantic colours.

use gpui::{
    AnyElement, Context, Div, FocusHandle, FontWeight, KeyDownEvent, Rgba, Role, SharedString,
    Window, div, prelude::*, px,
};

pub const SIDEBAR: f32 = 178.;
const TOP: f32 = 52.;
const INSET: f32 = 20.;

pub struct Tab<S> {
    pub section: S,
    pub id: String,
    pub title: &'static str,
    pub icon: &'static str,
}

pub struct Form<'a, S> {
    pub name: &'static str,
    pub version: &'static str,
    pub focus: &'a FocusHandle,
    pub tabs: &'a [Tab<S>],
    pub selected: S,
    pub window: Rgba,
    pub sidebar: Rgba,
    pub separator: Rgba,
    pub text: Rgba,
    pub secondary: Rgba,
    pub accent: Rgba,
    pub on_accent: Rgba,
    pub selection: Rgba,
}

impl<S: Copy + Eq + 'static> Form<'_, S> {
    pub fn render<V: 'static>(
        self,
        logo: impl IntoElement,
        icon: impl Fn(&'static str, Rgba) -> AnyElement,
        page: Vec<AnyElement>,
        choose: fn(&mut V, S, &mut Context<V>),
        window: &Window,
        cx: &mut Context<V>,
    ) -> Div {
        let keyboard = self.focus.is_focused(window);
        let current = self
            .tabs
            .iter()
            .find(|tab| tab.section == self.selected)
            .expect("selected settings section belongs to the sidebar");
        let rows = self.tabs.iter().map(|tab| {
            let section = tab.section;
            let chosen = section == self.selected;
            let lit = chosen && keyboard;
            let id = tab.id.clone();
            let focus = self.focus.clone();
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .role(Role::Tab)
                .aria_label(tab.title)
                .h(px(32.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(7.))
                .cursor_pointer()
                .when(lit, |row| row.bg(self.accent).text_color(self.on_accent))
                .when(chosen && !keyboard, |row| row.bg(self.selection))
                .child(icon(tab.icon, if lit { self.on_accent } else { self.secondary }))
                .child(tab.title)
                .on_click(cx.listener(move |view, _, window, cx| {
                    focus.focus(window, cx);
                    choose(view, section, cx);
                }))
        });
        let brand = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(6.))
            .pb(px(15.))
            .child(logo)
            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(19.)).child(self.name));
        let sidebar = div()
            .id("sidebar")
            .track_focus(self.focus)
            .flex_none()
            .w(px(SIDEBAR))
            .h_full()
            .flex()
            .flex_col()
            .bg(self.sidebar)
            .border_r_1()
            .border_color(self.separator)
            .child(
                div()
                    .flex_1()
                    .pt(px(TOP))
                    .px(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(brand)
                    .children(rows),
            )
            .child(
                div()
                    .px(px(18.))
                    .pb(px(16.))
                    .text_size(px(11.))
                    .text_color(self.secondary)
                    .child(format!("Version {}", self.version)),
            );
        let column = div()
            .w_full()
            .max_w(px(600.))
            .mx_auto()
            .px(px(INSET))
            .pb(px(INSET))
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(page);
        let detail = div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .bg(self.window)
            .child(
                div()
                    .flex_none()
                    .h(px(TOP))
                    .px(px(INSET))
                    .flex()
                    .items_center()
                    .text_size(px(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(current.title),
            )
            .child(
                div()
                    .id(SharedString::from(format!("detail-{}", current.id)))
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .child(column),
            );
        div()
            .size_full()
            .flex()
            .text_size(px(13.))
            .text_color(self.text)
            .child(sidebar)
            .child(detail)
    }
}

pub fn navigate<S: Copy + Eq>(
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut gpui::App,
    focus: &FocusHandle,
    sections: &[S],
    selected: S,
) -> Option<S> {
    let key = &event.keystroke;
    let next = match key.key.as_str() {
        "tab" if key.modifiers.shift => {
            window.focus_prev(cx);
            None
        }
        "tab" => {
            window.focus_next(cx);
            None
        }
        "w" if key.modifiers.platform => {
            window.remove_window();
            None
        }
        direction @ ("up" | "down") if focus.is_focused(window) => {
            let i = sections.iter().position(|s| *s == selected)?;
            let next = if direction == "up" {
                i.saturating_sub(1)
            } else {
                (i + 1).min(sections.len() - 1)
            };
            Some(sections[next])
        }
        _ => return None,
    };
    cx.stop_propagation();
    next
}
