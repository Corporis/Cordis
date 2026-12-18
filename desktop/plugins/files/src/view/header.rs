//! The row of controls, and under it the path — or the find field in its
//! place (`MacHeader`).

use std::sync::Arc;

use std::f32::consts::PI;

use cordis_plugin::text;
use cordis_ui::phone::Touch;
use cordis_ui::{Chrome, Icon};
use cordis_ui_gpui::grouped::{self, ListInk, ListPhone};
use cordis_ui_gpui::{
    Ink, Style, Symbols, TextField, panel_busy, panel_button, panel_mark, panel_toolbar,
};
use gpui::{
    App, ClickEvent, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    Transformation, Window, div, prelude::*, px, radians, svg,
};

use super::{FilesView, color};
use cordis_plugin_files_core::model::{Face, Inner};
use cordis_plugin_files_core::paths::Base;

/// The panels' bar of controls, with the panels' buttons and marks: a
/// plugin that paints itself still looks like the ones the host draws. On
/// a phone the same controls float at the foot, in the capsule every phone
/// screen keeps its controls in.
pub(super) fn toolbar(
    inner: &Arc<Inner>,
    face: &Face,
    ink: Ink,
    symbols: Option<&dyn Symbols>,
    phone: Option<ListPhone>,
    cx: &mut Context<FilesView>,
) -> gpui::Div {
    let controls = controls(inner, face, ink, symbols, phone.is_some(), cx);
    match phone {
        Some(phone) => grouped::dock(controls, phone.bottom, ListInk::of(cx)),
        None => panel_toolbar().children(controls),
    }
}

fn controls(
    inner: &Arc<Inner>,
    face: &Face,
    ink: Ink,
    symbols: Option<&dyn Symbols>,
    phone: bool,
    cx: &mut Context<FilesView>,
) -> Vec<gpui::AnyElement> {
    let (back, up, home, add, refresh, hidden) =
        (inner.clone(), inner.clone(), inner.clone(), inner.clone(), inner.clone(), inner.clone());
    let terminal = Arc::clone(inner);
    let above = face.directory.as_deref().is_some_and(|directory| directory != "/");
    let (hidden_mark, hidden_help) = if face.hidden {
        (Icon::Eye, "Hide Hidden Files")
    } else {
        (Icon::EyeOff, "Show Hidden Files")
    };
    // A phone's bar draws its marks in the text's colour, as its bars do.
    let mark = |name: &str, fallback: Option<Icon>, enabled: bool| {
        if !phone {
            return panel_mark(symbols, name, fallback, enabled, ink);
        }
        let alpha = if enabled { ink.text_alpha } else { ink.text_alpha * Touch::DIMMED };
        grouped::mark(symbols, name, fallback, Style::Bar, (ink.text, alpha))
    };
    // Where the platform has no `arrow.up`, the chevron down, turned.
    let up_mark = match symbols {
        Some(_) => mark("arrow.up", None, above),
        None => up_glyph(above, ink).into_any_element(),
    };
    let refresh = if face.loading {
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .when(phone, |busy| busy.size(px(Touch::TARGET)))
            .child(panel_busy(ink))
            .into_any_element()
    } else {
        button("files-refresh", mark("arrow.clockwise", None, true), "Refresh", true, ink, cx, {
            move |_, _, _| refresh.reload()
        })
        .into_any_element()
    };
    vec![
        button(
            "files-back",
            mark("chevron.left", None, face.can_go_back),
            "Back",
            face.can_go_back,
            ink,
            cx,
            move |_, _, _| back.go_back(),
        )
        .into_any_element(),
        button("files-up", up_mark, "Enclosing Folder", above, ink, cx, move |_, _, _| up.go_up())
            .into_any_element(),
        button(
            "files-home",
            mark(Icon::Home.system_name(), None, true),
            "Home",
            true,
            ink,
            cx,
            move |_, _, _| home.go_home(),
        )
        .into_any_element(),
        button(
            "files-terminal-directory",
            mark("scope", Some(Icon::Terminal), true),
            "Go to Terminal Working Directory",
            true,
            ink,
            cx,
            move |_, _, _| terminal.go_to_terminal(),
        )
        .into_any_element(),
        button(
            "files-add",
            mark("plus", None, true),
            "Add files or folder",
            true,
            ink,
            cx,
            move |_, _, _| add.add_menu(),
        )
        .into_any_element(),
        refresh,
        button(
            "files-hidden",
            mark(hidden_mark.system_name(), None, true),
            hidden_help,
            true,
            ink,
            cx,
            move |_, _, _| hidden.toggle_hidden(),
        )
        .into_any_element(),
    ]
}

fn up_glyph(enabled: bool, ink: Ink) -> gpui::Svg {
    let alpha =
        if enabled { ink.subtle_alpha } else { ink.subtle_alpha * Chrome::DISABLED_OPACITY };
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
    let control = if grouped::list_phone(cx).is_some() {
        grouped::button(id, name, mark)
    } else {
        panel_button(id, mark, name, enabled, ink)
    };
    control.when(enabled, |control| {
        control.on_click(cx.listener(move |_, event, window, cx| on(event, window, cx)))
    })
}

/// The path, or while finding, the field that replaces it.
pub(super) fn middle(
    inner: &Arc<Inner>,
    face: &Face,
    find: Option<&Entity<TextField>>,
    ink: Ink,
    phone: bool,
    #[cfg(windows)] breadcrumbs: &mut Breadcrumbs,
    cx: &mut Context<FilesView>,
) -> gpui::AnyElement {
    match find {
        // The field keeps ↑ and ↓ for itself; here they move through the matches.
        Some(field) => div()
            .flex()
            .items_center()
            .h(px(if phone { Touch::TARGET } else { Chrome::UI_ROW }))
            .px(px(if phone { Touch::MARGIN * 2. } else { Chrome::SPACE_INLINE }))
            .capture_key_down(cx.listener(FilesView::find_key_down))
            .gap(px(Chrome::SPACE_TIGHT))
            .child(find_glyph(face.find_base, ink))
            .child(div().flex_1().min_w(px(0.0)).child(field.clone()))
            .into_any_element(),
        None => crumbs(
            inner,
            face.directory.as_deref(),
            ink,
            phone,
            #[cfg(windows)]
            breadcrumbs,
        ),
    }
}

/// Where what is typed is looked up (`FindQuery.symbol`): the rows here,
/// home (the Home control's mark), or the shell's directory.
fn find_glyph(base: Option<Base>, ink: Ink) -> gpui::Svg {
    let icon = match base.unwrap_or(Base::Here) {
        Base::Here => Icon::Files,
        Base::Home => Icon::Home,
        Base::Shell => Icon::Terminal,
    };
    glyph(icon).flex_none().text_color(color(ink.subtle, ink.subtle_alpha))
}

#[cfg(windows)]
#[derive(Default)]
pub(super) struct Breadcrumbs {
    scroll: gpui::ScrollHandle,
    directory: Option<String>,
}

fn crumbs(
    inner: &Arc<Inner>,
    directory: Option<&str>,
    ink: Ink,
    phone: bool,
    #[cfg(windows)] breadcrumbs: &mut Breadcrumbs,
) -> gpui::AnyElement {
    #[cfg(windows)]
    let reveal_current = if breadcrumbs.directory.as_deref() != directory {
        breadcrumbs.directory = directory.map(str::to_owned);
        breadcrumbs.scroll.set_offset(gpui::Point::default());
        true
    } else {
        false
    };
    let bar = div()
        .id("files-breadcrumbs")
        .debug_selector(|| "files-breadcrumbs".to_owned())
        .min_w(px(0.0))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        // On a phone, the list's section header: where its card is.
        .when(!phone, |bar| bar.h(px(Chrome::UI_ROW)))
        .when(phone, |bar| {
            bar.mt(px(Touch::SECTION_GAP))
                .mb(px(Touch::SECTION_HEADER_GAP))
                .text_size(px(Touch::SECTION_HEADER))
        })
        .when(!cfg!(windows), |bar| {
            bar.px(px(if phone { Touch::MARGIN * 2. } else { Chrome::SPACE_INLINE }))
        })
        .overflow_x_scroll()
        .text_color(color(ink.subtle, ink.subtle_alpha));
    #[cfg(windows)]
    let bar = bar.track_scroll(&breadcrumbs.scroll);
    let mut bar = bar;
    let windows_local = cfg!(windows) && inner.reach().on_this_machine;
    let pieces = directory.map(|path| pieces(path, windows_local)).unwrap_or_default();
    let count = pieces.len();
    #[cfg(windows)]
    if count > 0 {
        // The separators are scroll children too.
        let last = 2 * (count - 1);
        let viewport = breadcrumbs.scroll.bounds();
        let offset = breadcrumbs.scroll.offset().x;
        // Keep the current folder visible when the panel narrows. A user
        // who has scrolled to an ancestor keeps that position.
        let was_visible = breadcrumbs.scroll.bounds_for_item(last).is_some_and(|crumb| {
            crumb.left() + offset >= viewport.left() && crumb.right() + offset <= viewport.right()
        });
        if reveal_current || was_visible {
            breadcrumbs.scroll.scroll_to_item(last);
        }
    }
    for (index, (name, path)) in pieces.into_iter().enumerate() {
        let inner = Arc::clone(inner);
        if index > 0 {
            bar = bar.child(div().flex_none().px(px(Chrome::SPACE_TIGHT)).map(|separator| {
                if windows_local {
                    separator.child(
                        svg()
                            .path(Icon::ChevronRight.path())
                            .size(px(Chrome::CRUMB_CHEVRON))
                            .text_color(color(ink.subtle, ink.subtle_alpha)),
                    )
                } else {
                    separator.child("/")
                }
            }));
        }
        let crumb = div()
            .flex_none()
            .whitespace_nowrap()
            .id(SharedString::from(format!("files-crumb-{index}")))
            .cursor_pointer()
            .when(cfg!(windows) && index + 1 == count, |crumb| {
                crumb.font_weight(FontWeight::SEMIBOLD).text_color(color(ink.text, ink.text_alpha))
            })
            .when(cfg!(windows), |crumb| {
                let display = if windows_local && path == "/" {
                    name.clone()
                } else {
                    let native = inner
                        .shelf()
                        .map_or_else(|| path.clone(), |files| files.clipboard_path(&path));
                    text::display(&native)
                };
                crumb
                    .role(gpui::Role::Button)
                    .aria_label(name.clone())
                    .aria_description(display.clone())
                    .tooltip(cordis_ui_gpui::tip(display, ink))
            })
            .child(name);
        // A crumb is a folder above: a row dropped there moves up to it.
        let crumb = if windows_local && path == "/" {
            crumb
        } else {
            super::list::moves_into(crumb, &inner, &path, ink, false)
        };
        bar = bar.child(crumb.on_click(move |_, _, _| inner.go(path.clone())));
    }
    #[cfg(windows)]
    let bar = div().w_full().flex_none().px(px(Chrome::SPACE_INLINE)).child(bar);
    bar.into_any_element()
}

fn pieces(mut directory: &str, windows_local: bool) -> Vec<(String, String)> {
    let mut path = String::new();
    let mut pieces = Vec::new();
    if windows_local {
        pieces.push(("This PC".into(), "/".into()));
        // A UNC path starts at its share. The server alone is not a folder.
        if let Some(network) = directory.strip_prefix("//")
            && let Some((server, rest)) = network.split_once('/')
        {
            let (share, tail) = rest.split_once('/').unwrap_or((rest, ""));
            path = format!("//{server}/{share}");
            pieces.push((
                format!("{}\\{}", text::display(server), text::display(share)),
                path.clone(),
            ));
            directory = tail;
        }
    } else if directory == "/" {
        return vec![("/".into(), "/".into())];
    }
    for part in directory.split('/').filter(|part| !part.is_empty()) {
        path.push('/');
        path.push_str(part);
        pieces.push((text::display(part), path.clone()));
    }
    pieces
}

#[test]
fn windows_breadcrumbs_link_to_drives_and_whole_network_shares() {
    let crumbs = |path| pieces(path, true);
    assert_eq!(crumbs("/"), [("This PC".into(), "/".into())]);
    assert_eq!(
        crumbs("/C:/Users"),
        [
            ("This PC".into(), "/".into()),
            ("C:".into(), "/C:".into()),
            ("Users".into(), "/C:/Users".into())
        ]
    );
    assert_eq!(
        crumbs("//nas/shared/Projects"),
        [
            ("This PC".into(), "/".into()),
            ("nas\\shared".into(), "//nas/shared".into()),
            ("Projects".into(), "//nas/shared/Projects".into()),
        ]
    );
    assert_eq!(pieces("/", false), [("/".into(), "/".into())]);
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use cordis_plugin::testing::{Blank, FakeHost, FakeShelf, block_on};
    use gpui::{TestAppContext, point, size};

    #[gpui::test]
    fn a_long_path_scrolls_both_ways_and_keeps_its_offset_on_redraw(cx: &mut TestAppContext) {
        let path = "/a-long-component/another-long-component/a-third-component/last";
        let shelf = FakeShelf::new(path);
        let surface = Blank::shared();
        *surface.directory.lock().unwrap() = Some(path.to_owned());
        let inner = Arc::new(Inner::new(Arc::new(FakeHost::default()), surface, Some(shelf)));
        block_on(inner.open_browser());
        let (view, cx) = cx.add_window_view(|_, cx| FilesView::new(inner, cx));
        cx.simulate_resize(size(px(200.0), px(280.0)));
        cx.run_until_parked();
        let pointer = point(px(85.0), cx.debug_bounds("files-breadcrumbs").unwrap().center().y);
        let scroll = |x, y| gpui::ScrollEvent {
            position: pointer,
            delta: gpui::ScrollDelta::Pixels(point(px(x), px(y))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        };
        // Start from the leading edge even when a Windows view opens on the current folder.
        cx.simulate_event(scroll(1000.0, 0.0));
        cx.run_until_parked();
        let first = cx.debug_bounds("files-crumb-0").unwrap();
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

    #[cfg(windows)]
    #[gpui::test]
    fn windows_breadcrumbs_reveal_the_current_folder_on_open_and_navigation(
        cx: &mut TestAppContext,
    ) {
        use cordis_plugin::FileKind;
        use std::sync::atomic::Ordering;

        let path = "/C:/Users/Example/Very long parent folder/An equally long parent/Current";
        let next = "/C:/Projects/A deep project/Another long folder/Artifacts/Output";
        let shelf = FakeShelf::new(path);
        shelf.local.store(true, Ordering::Relaxed);
        shelf.put(next, FakeShelf::entry(next, "readme.txt", FileKind::File, 0));
        let surface = Blank::shared();
        *surface.directory.lock().unwrap() = Some(path.to_owned());
        let inner = Arc::new(Inner::new(Arc::new(FakeHost::default()), surface, Some(shelf)));
        block_on(inner.open_browser());
        let (view, cx) = cx.add_window_view(|_, cx| FilesView::new(Arc::clone(&inner), cx));
        cx.simulate_resize(size(px(240.0), px(280.0)));
        cx.run_until_parked();

        let visible = |cx: &mut gpui::VisualTestContext, selector| {
            let bar = cx.debug_bounds("files-breadcrumbs").unwrap();
            let crumb = cx.debug_bounds(selector).unwrap();
            assert!(
                crumb.left() >= bar.left() && crumb.right() <= bar.right(),
                "{crumb:?} in {bar:?}"
            );
        };
        visible(cx, "files-crumb-6");
        let bar = cx.debug_bounds("files-breadcrumbs").unwrap();
        cx.simulate_event(gpui::ScrollEvent {
            position: bar.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(1000.0), px(0.0))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
        visible(cx, "files-crumb-0");
        cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        visible(cx, "files-crumb-0");

        block_on(inner.list(next.to_owned()));
        cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        visible(cx, "files-crumb-6");
    }
}
