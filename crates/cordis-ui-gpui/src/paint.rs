//! Paint pieces the chrome, the panels and Settings share.

use gpui::{
    App, ClickEvent, Context, FontWeight, IntoElement, Render, Role, SharedString, Stateful,
    Window, div, prelude::*, px, rgb,
};

use crate::menu::{MenuText, menu_fill, menu_surface, menu_text};
use crate::view::Ink;
use cordis_ui::{Chrome, Rect};

pub(crate) fn rule(horizontal: bool, ink: Ink) -> gpui::Div {
    let accent = rgb(ink.accent);
    if horizontal {
        div().absolute().bottom(px(0.0)).left(px(0.0)).right(px(0.0)).h(px(Chrome::RULE)).bg(accent)
    } else {
        div().absolute().top(px(0.0)).bottom(px(0.0)).left(px(0.0)).w(px(Chrome::RULE)).bg(accent)
    }
}

/// A name on hover (`.help`): the chrome says nothing until asked. Drawn as
/// a menu is ([`crate::menu`]): the same frame, fill, padding and type, so a
/// tooltip, a menu and a notice read as one family. Opaque even over glass:
/// it floats over whatever text is under the pointer.
struct Tip {
    text: SharedString,
    ink: Ink,
}

/// Reports a tooltip's painted bounds to a host with native child surfaces.
#[cfg(windows)]
pub struct TooltipLayout(pub fn(&Window, gpui::Bounds<gpui::Pixels>, &mut App));

#[cfg(windows)]
impl gpui::Global for TooltipLayout {}

/// A tooltip wraps rather than running across the window, and stops here.
const TIP_WIDTH: f32 = 320.0;
const TIP_LINES: usize = 4;

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let card = tip_card(self.ink, &self.text);
        #[cfg(windows)]
        let card = card.when_some(
            _cx.try_global::<TooltipLayout>().map(|layout| layout.0),
            |card, report| {
                div().relative().child(card).child(
                    gpui::canvas(
                        move |bounds, window, cx| report(window, bounds, cx),
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .left_0()
                    .top_0()
                    .size_full(),
                )
            },
        );
        card
    }
}

/// A tooltip's card, for a host that places one itself: what a hovered
/// terminal link says it does.
pub fn tip_card(ink: Ink, text: &str) -> gpui::Div {
    menu_surface(ink, menu_fill(ink, false, 1.0))
        .font_family(SYSTEM_FONT)
        .max_w(px(TIP_WIDTH))
        .px(px(Chrome::SPACE_GROUP))
        .py(px(Chrome::SPACE_SMALL))
        .child(
            menu_text(ink, text, MenuText::Detail, TIP_LINES)
                .text_color(paint(ink.text, ink.text_alpha)),
        )
}

/// A control's name, shown on hover.
pub fn tip(
    text: impl Into<SharedString>,
    ink: Ink,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip { text: text.clone(), ink }).into()
}

/// A chrome control. Contrast themes use an edge for selection and hover.
pub(crate) fn hit(
    id: impl Into<gpui::ElementId>,
    selector: &'static str,
    selected: bool,
    ink: Ink,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    let mut el = div()
        .id(id)
        .role(Role::Button)
        .debug_selector(move || selector.to_owned())
        .on_click(click)
        .rounded(px(Chrome::ROW_RADIUS));
    if ink.contrast.is_some() {
        el = el.border_1().border_color(gpui::transparent_black());
        el = if selected {
            el.relative().children(selection_outline(ink))
        } else {
            el.hover(move |style| style.border_color(rgb(ink.text)))
        };
    } else if selected {
        el = el.bg(rgb(ink.accent).opacity(Chrome::SELECTION_OPACITY));
    } else {
        el = el.hover(move |style| style.bg(rgb(ink.text).opacity(HOVER_OPACITY)));
    }
    el
}

/// A selection edge that stays legible alongside the system's window colours.
pub fn selection_outline(ink: Ink) -> Option<Stateful<gpui::Div>> {
    ink.contrast.map(|_| {
        div()
            .id("contrast-selection-outline")
            .debug_selector(|| "contrast-selection-outline".to_owned())
            .absolute()
            .left_0()
            .top_0()
            .right_0()
            .bottom_0()
            .border_1()
            .border_color(rgb(ink.accent))
            .rounded(px(Chrome::ROW_RADIUS))
    })
}

/// Empty titlebar, to the right of the chips. The window moves from here;
/// the view hears the press.
pub(crate) fn drag_strip(height: f32) -> Stateful<gpui::Div> {
    div().id("titlebar-drag").debug_selector(|| "titlebar-drag".to_owned()).h(px(height)).flex_1()
}

pub(crate) fn named(ink: &Ink, text: &str, size: f32, medium: bool, bright: bool) -> gpui::Div {
    let mut label = div()
        .flex_none()
        .text_size(px(size))
        .line_height(px(if size >= Chrome::TITLE { TITLE_LINE } else { DETAIL_LINE }))
        .text_color(paint(ink.text, if bright { ink.text_alpha } else { ink.subtle_alpha }))
        .child(text.to_owned());
    if medium {
        label = label.font_weight(FontWeight::MEDIUM);
    }
    label
}

pub(crate) fn at(rect: Rect) -> gpui::Div {
    div().absolute().left(px(rect.x)).top(px(rect.y)).w(px(rect.width)).h(px(rect.height))
}

pub(crate) fn bar(y: f32, width: f32, height: f32) -> gpui::Div {
    div().absolute().left(px(0.0)).top(px(y)).w(px(width)).h(px(height))
}

pub(crate) fn hairline(width: f32, top: bool, color: gpui::Rgba) -> gpui::Div {
    let mut line = div().absolute().left(px(0.0)).w(px(width)).h(px(Chrome::HAIRLINE)).bg(color);
    line = if top { line.top(px(0.0)) } else { line.bottom(px(0.0)) };
    line
}

pub(crate) fn paint(color: u32, alpha: f32) -> gpui::Rgba {
    rgb(color).opacity(alpha)
}

pub(crate) fn detail_width(text: &str, window: &Window) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let run = gpui::TextRun {
        len: text.len(),
        font: gpui::font(SYSTEM_FONT),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let width = window
        .text_system()
        .shape_line(text.to_owned().into(), px(Chrome::DETAIL), &[run], None)
        .width;
    f32::from(width).ceil()
}

pub(crate) const TITLE_LINE: f32 = 16.0;
pub(crate) const DETAIL_LINE: f32 = 14.0;
/// How much a hovered control is washed.
pub(crate) const HOVER_OPACITY: f32 = 0.06;
/// A row's height on a Mac.
pub(crate) const UI_ROW: f32 = 22.0;
/// GPUI's portable name for the platform UI font: SF on a Mac, Segoe on Windows.
pub(crate) const SYSTEM_FONT: &str = ".SystemUIFont";
/// A monospaced face for paths, ports, fingerprints, and previews.
#[cfg(windows)]
pub const MONO_FONT: &str = "Consolas";
#[cfg(not(windows))]
pub const MONO_FONT: &str = "Menlo";

#[cfg(all(test, windows))]
mod tests {
    use std::time::Duration;

    use gpui::{Bounds, Modifiers, Pixels, TestAppContext, canvas, point, size};

    use super::*;

    #[gpui::test]
    fn a_status_tooltip_reports_its_flipped_bounds_during_the_frame(cx: &mut TestAppContext) {
        #[derive(Default)]
        struct Workspace {
            measured: Option<Bounds<Pixels>>,
            painted: Option<Bounds<Pixels>>,
        }

        impl Render for Workspace {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let workspace = cx.entity().downgrade();
                div()
                    .relative()
                    .size_full()
                    .child(
                        div()
                            .id("test-status-control")
                            .absolute()
                            .bottom_0()
                            .right_0()
                            .size(px(30.0))
                            .tooltip(tip("Settings", Ink::for_dark(true))),
                    )
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |_, (), _, cx| {
                                workspace
                                    .update(cx, |workspace, _| {
                                        workspace.painted = workspace.measured.take();
                                    })
                                    .unwrap();
                            },
                        )
                        .absolute()
                        .size(px(0.0)),
                    )
            }
        }

        cx.update(|cx| {
            cx.set_global(TooltipLayout(|window, bounds, cx| {
                window.root::<Workspace>().flatten().unwrap().update(cx, |workspace, _| {
                    workspace.measured = Some(bounds);
                });
            }));
        });
        let (workspace, cx) = cx.add_window_view(|_, _| Workspace::default());
        cx.simulate_resize(size(px(500.0), px(300.0)));
        cx.run_until_parked();

        let at = point(px(485.0), px(292.0));
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let bounds = cx
            .update(|_, cx| workspace.read(cx).painted)
            .expect("tooltips are measured before the root paints");
        assert!(bounds.right() <= at.x && bounds.bottom() <= at.y);
        assert!(bounds.size.width > px(1.0) && bounds.size.height > px(1.0));

        cx.simulate_mouse_move(point(px(200.0), px(140.0)), None, Modifiers::default());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.update(|_, cx| workspace.read(cx).painted.is_none()));
    }
}
