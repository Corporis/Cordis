//! The row of controls, and under it the path — or the find field in its
//! place (`MacHeader`).

use std::sync::Arc;

use std::f32::consts::PI;

use gpui::{
    App, ClickEvent, Context, Entity, IntoElement, ParentElement, SharedString, Styled,
    Transformation, Window, div, prelude::*, px, radians, svg,
};
use tether_plugin::text;
use tether_ui::{Chrome, Icon};
use tether_ui_gpui::{
    Ink, Symbols, TextField, panel_busy, panel_button, panel_mark, panel_toolbar,
};

use super::{FilesView, color};
use tether_plugin_files_core::model::{Face, Inner};
use tether_plugin_files_core::paths::{Base, Query};

/// The panels' bar of controls, with the panels' buttons and marks: a
/// plugin that paints itself still looks like the ones the host draws.
pub(super) fn toolbar(
    inner: &Arc<Inner>,
    face: &Face,
    ink: Ink,
    symbols: Option<&dyn Symbols>,
    cx: &mut Context<FilesView>,
) -> gpui::Div {
    let (back, up, home, add, refresh, hidden) =
        (inner.clone(), inner.clone(), inner.clone(), inner.clone(), inner.clone(), inner.clone());
    let terminal = Arc::clone(inner);
    let above = face.directory.as_deref().is_some_and(|directory| directory != "/");
    let (hidden_name, hidden_fallback) =
        if face.hidden { ("eye", Icon::Check) } else { ("eye.slash", Icon::Close) };
    let mark = |name: &str, fallback: Option<Icon>, enabled: bool| {
        panel_mark(symbols, name, fallback, enabled, ink)
    };
    // Where the platform has no `arrow.up`, the chevron down, turned.
    let up_mark = match symbols {
        Some(_) => mark("arrow.up", None, above),
        None => up_glyph(above, ink).into_any_element(),
    };
    let refresh = if face.loading {
        panel_busy(ink)
    } else {
        button("files-refresh", mark("arrow.clockwise", None, true), "Refresh", true, ink, cx, {
            move |_, _, _| refresh.reload()
        })
        .into_any_element()
    };
    panel_toolbar()
        .child(button(
            "files-back",
            mark("chevron.left", None, face.can_go_back),
            "Back",
            face.can_go_back,
            ink,
            cx,
            move |_, _, _| back.go_back(),
        ))
        .child(button("files-up", up_mark, "Enclosing Folder", above, ink, cx, move |_, _, _| {
            up.go_up()
        }))
        .child(button(
            "files-home",
            mark("house", Some(Icon::List), true),
            "Home",
            true,
            ink,
            cx,
            move |_, _, _| home.go_home(),
        ))
        .child(button(
            "files-terminal-directory",
            mark("scope", Some(Icon::Terminal), true),
            "Go to Terminal Working Directory",
            true,
            ink,
            cx,
            move |_, _, _| terminal.go_to_terminal(),
        ))
        .child(button(
            "files-add",
            mark("plus", None, true),
            "Add files or folder",
            true,
            ink,
            cx,
            move |_, _, _| add.add_menu(),
        ))
        .child(refresh)
        .child(button(
            "files-hidden",
            mark(hidden_name, Some(hidden_fallback), true),
            "Hidden Files",
            true,
            ink,
            cx,
            move |_, _, _| hidden.toggle_hidden(),
        ))
}

fn up_glyph(enabled: bool, ink: Ink) -> gpui::Svg {
    let alpha = if enabled { ink.subtle_alpha } else { ink.subtle_alpha * 0.4 };
    glyph(Icon::ChevronDown)
        .with_transformation(Transformation::rotate(radians(PI)))
        .text_color(color(ink.subtle, alpha))
}

/// A bundled mark at the size a control draws it.
fn glyph(icon: Icon) -> gpui::Svg {
    svg().path(icon.path()).size(px(Chrome::DETAIL))
}

/// A panel button that answers a click while enabled.
fn button(
    id: &'static str,
    mark: gpui::AnyElement,
    name: &'static str,
    enabled: bool,
    ink: Ink,
    cx: &mut Context<FilesView>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    panel_button(id, mark, name, enabled, ink).when(enabled, |control| {
        control.on_click(cx.listener(move |_, event, window, cx| on(event, window, cx)))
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

fn crumbs(inner: &Arc<Inner>, directory: Option<&str>, ink: Ink) -> gpui::Stateful<gpui::Div> {
    let mut bar = div()
        .id("files-breadcrumbs")
        .min_w(px(0.0))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .h(px(22.0))
        .px(px(Chrome::SPACE_INLINE))
        .overflow_x_scroll()
        .text_color(color(ink.subtle, ink.subtle_alpha));
    let Some(directory) = directory else {
        return bar;
    };
    for (index, (name, path)) in pieces(directory).into_iter().enumerate() {
        let inner = Arc::clone(inner);
        if index > 0 {
            bar = bar.child(div().flex_none().px(px(Chrome::SPACE_TIGHT)).child("/"));
        }
        let crumb = div()
            .flex_none()
            .whitespace_nowrap()
            .id(SharedString::from(format!("files-crumb-{index}")))
            .debug_selector(move || format!("files-crumb-{index}"))
            .cursor_pointer()
            .child(name);
        // A crumb is a folder above: a row dropped there moves up to it.
        let crumb = super::list::moves_into(crumb, &inner, &path, ink, false);
        bar = bar.child(crumb.on_click(move |_, _, _| inner.go(path.clone())));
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

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use gpui::{TestAppContext, point, size};
    use tether_plugin::testing::{FakeShelf, block_on};

    #[gpui::test]
    fn a_long_path_scrolls_both_ways_and_keeps_its_offset_on_redraw(cx: &mut TestAppContext) {
        let path = "/a-long-component/another-long-component/a-third-component/last";
        let shelf = FakeShelf::new(path);
        let (tab, _, _) = crate::tests::browser(Some(path), Some(shelf));
        block_on(tab.inner.open_browser());
        let (view, cx) = cx.add_window_view(|_, cx| FilesView {
            inner: tab.inner.clone(),
            focus: cx.focus_handle(),
            rename: None,
            find: None,
            find_ticket: 0,
        });
        cx.simulate_resize(size(px(200.0), px(280.0)));
        cx.run_until_parked();
        let first = cx.debug_bounds("files-crumb-0").unwrap();
        let pointer = point(px(85.0), first.center().y);
        let scroll = |x, y| gpui::ScrollEvent {
            position: pointer,
            delta: gpui::ScrollDelta::Pixels(point(px(x), px(y))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        };
        cx.simulate_event(scroll(0.0, -80.0));
        cx.run_until_parked();
        let scrolled = cx.debug_bounds("files-crumb-0").unwrap();
        assert!(scrolled.origin.x < first.origin.x);
        cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("files-crumb-0").unwrap(), scrolled);
        cx.simulate_event(scroll(80.0, 0.0));
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("files-crumb-0").unwrap(), first);
    }
}
