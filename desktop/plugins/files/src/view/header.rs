//! The row of controls, and under it the path — or the find field in its
//! place (`MacHeader`).

use std::sync::Arc;

use std::f32::consts::PI;

use gpui::{
    App, ClickEvent, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Transformation, Window, div, prelude::*, px, radians, svg,
};
use tether_plugin::text;
use tether_ui::{Chrome, Icon, Ink, TextField};

use super::{FilesView, color};
use crate::model::{Face, Inner};
use crate::paths::{Base, Query};

/// A control that has nowhere to go is drawn this faint, and does nothing.
const DISABLED_OPACITY: f32 = 0.4;

struct Tip {
    text: SharedString,
    ink: Ink,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ink = self.ink;
        div()
            .text_size(px(Chrome::DETAIL))
            .text_color(color(ink.text, ink.text_alpha))
            .px(px(Chrome::SPACE_INLINE))
            .py(px(Chrome::SPACE_TIGHT))
            .rounded(px(Chrome::ROW_RADIUS))
            .bg(color(ink.surface, 1.0))
            .border_1()
            .border_color(color(ink.separator, ink.separator_alpha))
            .child(self.text.clone())
    }
}

/// A control's name, shown on hover.
pub(super) fn tip(
    text: impl Into<SharedString>,
    ink: Ink,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip { text: text.clone(), ink }).into()
}

pub(super) fn toolbar(
    inner: &Arc<Inner>,
    face: &Face,
    ink: Ink,
    cx: &mut Context<FilesView>,
) -> gpui::Div {
    let (back, up, home, add, refresh, hidden) =
        (inner.clone(), inner.clone(), inner.clone(), inner.clone(), inner.clone(), inner.clone());
    let hidden_icon = if face.hidden { Icon::Check } else { Icon::Close };
    let above = face.directory.as_deref().is_some_and(|directory| directory != "/");
    // No arrow up is bundled: the chevron down, turned, is Swift's `arrow.up`.
    let up_glyph =
        glyph(Icon::ChevronDown).with_transformation(Transformation::rotate(radians(PI)));
    div()
        .flex()
        .items_center()
        .h(px(28.0))
        .px(px(Chrome::SPACE_SMALL))
        .gap(px(Chrome::SPACE_TIGHT))
        .child(button("files-back", glyph(Icon::ChevronLeft), "Back", face.can_go_back, ink, cx, {
            move |_, _, _| back.go_back()
        }))
        .child(button("files-up", up_glyph, "Enclosing Folder", above, ink, cx, move |_, _, _| {
            up.go_up()
        }))
        .child(button("files-home", glyph(Icon::List), "Home", true, ink, cx, move |_, _, _| {
            home.go_home()
        }))
        .child(button("files-add", glyph(Icon::Plus), "Add files or folder", true, ink, cx, {
            move |_, _, _| add.add_menu()
        }))
        .child(button("files-refresh", glyph(Icon::Reconnect), "Refresh", true, ink, cx, {
            move |_, _, _| refresh.reload()
        }))
        .child(button("files-hidden", glyph(hidden_icon), "Hidden Files", true, ink, cx, {
            move |_, _, _| hidden.toggle_hidden()
        }))
        .when(face.loading, |bar| {
            bar.child(
                div()
                    .ml_auto()
                    .text_size(px(Chrome::DETAIL))
                    .text_color(color(ink.subtle, ink.subtle_alpha))
                    .child("…"),
            )
        })
}

/// A bundled mark at the size a control draws it.
fn glyph(icon: Icon) -> gpui::Svg {
    svg().path(icon.path()).size(px(Chrome::DETAIL))
}

/// An icon-only control, named on hover. A disabled one is faint and deaf.
pub(super) fn button(
    id: &'static str,
    mark: gpui::Svg,
    name: &'static str,
    enabled: bool,
    ink: Ink,
    cx: &mut Context<FilesView>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let alpha = if enabled { ink.text_alpha } else { ink.text_alpha * DISABLED_OPACITY };
    div()
        .id(id)
        .size(px(Chrome::ICON))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(Chrome::ROW_RADIUS))
        .child(mark.text_color(color(ink.text, alpha)))
        .tooltip(tip(name, ink))
        .when(enabled, |control| {
            control
                .cursor_pointer()
                .on_click(cx.listener(move |_, event, window, cx| on(event, window, cx)))
        })
}

/// The path, or while finding, the field that replaces it.
pub(super) fn middle(
    inner: &Arc<Inner>,
    face: &Face,
    find: Option<&Entity<TextField>>,
    ink: Ink,
) -> gpui::AnyElement {
    let moving = Arc::clone(inner);
    match find {
        // The field keeps ↑ and ↓ for itself; here they move through the matches.
        Some(field) => div()
            .flex()
            .items_center()
            .h(px(22.0))
            .px(px(Chrome::SPACE_INLINE))
            .capture_key_down(move |event, _, cx| {
                let step = match event.keystroke.key.as_str() {
                    "up" => -1,
                    "down" => 1,
                    _ => return,
                };
                moving.move_selection(step);
                cx.stop_propagation();
            })
            .gap(px(Chrome::SPACE_TIGHT))
            .child(find_glyph(face.query.as_deref(), ink))
            .child(div().flex_1().min_w(px(0.0)).child(field.clone()))
            .into_any_element(),
        None => crumbs(inner, face.directory.as_deref(), ink).into_any_element(),
    }
}

/// Where what is typed is looked up (`FindQuery.symbol`): the rows here,
/// home (the Home control's mark), or the shell's directory.
fn find_glyph(query: Option<&str>, ink: Ink) -> gpui::Svg {
    let base = query.and_then(Query::classify).map_or(Base::Here, |query| query.base());
    let icon = match base {
        Base::Here => Icon::Files,
        Base::Home => Icon::List,
        Base::Shell => Icon::Terminal,
    };
    glyph(icon).flex_none().text_color(color(ink.subtle, ink.subtle_alpha))
}

fn crumbs(inner: &Arc<Inner>, directory: Option<&str>, ink: Ink) -> gpui::Div {
    let mut bar = div()
        .flex()
        .items_center()
        .h(px(22.0))
        .px(px(Chrome::SPACE_INLINE))
        .overflow_hidden()
        .text_color(color(ink.subtle, ink.subtle_alpha));
    let Some(directory) = directory else {
        return bar;
    };
    for (index, (name, path)) in pieces(directory).into_iter().enumerate() {
        let inner = Arc::clone(inner);
        bar = bar.child(
            div()
                .id(SharedString::from(format!("files-crumb-{index}")))
                .cursor_pointer()
                .child(name)
                .on_click(move |_, _, _| inner.go(path.clone())),
        );
        bar = bar.child(
            div().px(px(Chrome::SPACE_TIGHT)).text_color(color(ink.separator, 0.4)).child("/"),
        );
    }
    bar
}

fn pieces(directory: &str) -> Vec<(String, String)> {
    if directory == "/" {
        return vec![("/".into(), "/".into())];
    }
    let mut path = String::new();
    let mut pieces = Vec::new();
    for part in directory.split('/').filter(|part| !part.is_empty()) {
        path.push('/');
        path.push_str(part);
        pieces.push((text::display(part), path.clone()));
    }
    pieces
}
