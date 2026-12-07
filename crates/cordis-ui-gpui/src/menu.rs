//! The popover menu that opens over the status bar. The host picker is one;
//! a plugin's list over its status meter is another ([`MenuView`]). Both are
//! built from these parts, so they cannot drift apart: the frame, the rows
//! with their dot and label, the hairline between groups, and the footer of
//! icon buttons.
//!
//! [`MenuView`]: crate::MenuView

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, Rgba, Stateful, Window, div, prelude::*,
    px, rgb,
};

use crate::paint::{DETAIL_LINE, MONO_FONT, TITLE_LINE, UI_ROW, hit, paint, tip};
use crate::view::Ink;
use cordis_ui::{Chrome, Rect};

/// One row of a menu.
pub const MENU_ROW: f32 = UI_ROW;

/// How far above the status bar a menu's bottom edge sits.
pub const MENU_GAP: f32 = Chrome::SPACE_SMALL;

/// What a [`menu_divider`] takes, with its margins.
pub const MENU_DIVIDER: f32 = Chrome::SPACE_SMALL * 2.0 + Chrome::HAIRLINE;

/// A menu's fill: the surface, as translucent over glass as the terminal's
/// background, so the window's backdrop shows through it as through the grid.
pub fn menu_fill(ink: Ink, glass: bool, glass_opacity: f32) -> Rgba {
    paint(ink.surface, if glass { glass_opacity.clamp(0.0, 1.0) } else { 1.0 })
}

/// How tall a menu draws: its hairline frame and padding, a search row when
/// there is one, the list up to `max_list`, and the footer when there is one.
pub fn menu_height(list: f32, search: bool, footer: bool, max_list: f32) -> f32 {
    let frame = Chrome::HAIRLINE * 2.0 + Chrome::SPACE_SMALL * 2.0;
    let search = if search { UI_ROW + Chrome::SPACE_SMALL } else { 0.0 };
    let footer = if footer { Chrome::SPACE_SMALL * 2.0 + Chrome::HAIRLINE + UI_ROW } else { 0.0 };
    frame + search + list.min(max_list) + footer
}

/// The menu itself: a hairline border, not a fill showing round the body — a
/// body that lets the backdrop through would let that fill through too. It
/// stops presses reaching what is under it.
pub fn menu_frame(ink: Ink, fill: Rgba) -> gpui::Div {
    menu_surface(ink, fill).occlude()
}

/// A menu's look without its hold on the pointer: what a tooltip is drawn as.
pub fn menu_surface(ink: Ink, fill: Rgba) -> gpui::Div {
    div()
        .rounded(px(Chrome::POPOVER_RADIUS))
        .border_1()
        .border_color(paint(ink.separator, ink.separator_alpha))
        .bg(fill)
}

/// [`menu_frame`] placed at `rect`.
pub fn menu_at(rect: Rect, ink: Ink, fill: Rgba) -> gpui::Div {
    menu_frame(ink, fill)
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.width))
        .h(px(rect.height))
}

/// The inside: an optional search, the scrolling list, an optional footer.
pub fn menu_body(
    search: Option<gpui::Div>,
    list: Stateful<gpui::Div>,
    footer: Option<gpui::Div>,
) -> gpui::Div {
    div()
        .size_full()
        .p(px(Chrome::SPACE_SMALL))
        .flex()
        .flex_col()
        .children(search)
        .child(list.flex_1().min_h(px(0.0)).flex().flex_col().overflow_y_scroll())
        .children(footer)
}

/// The list's own scrolling column, by `id`.
pub fn menu_list(id: &'static str, rows: Vec<AnyElement>) -> Stateful<gpui::Div> {
    div().id(id).debug_selector(move || id.to_owned()).children(rows)
}

/// A row that is chosen when pressed: a wash under the pointer, the accent
/// when `highlighted`. Its contents go leading to trailing.
pub fn menu_row(
    id: impl Into<ElementId>,
    selector: &'static str,
    highlighted: bool,
    ink: Ink,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    let selected = highlighted && (cfg!(windows) || ink.contrast.is_some());
    let row = hit(id, selector, selected, ink, click).when(highlighted && !selected, |row| {
        row.bg(rgb(ink.accent).opacity(Chrome::SELECTION_OPACITY))
    });
    row_metrics(row)
}

/// Marks the keyboard's current row on glass, in addition to the selection tint.
pub fn glass_menu_indicator(ink: Ink, active: bool) -> Option<gpui::Div> {
    (cfg!(windows) && active && ink.contrast.is_none()).then(|| {
        div()
            .absolute()
            .left(px(2.0))
            .top(px(Chrome::SPACE_SMALL))
            .bottom(px(Chrome::SPACE_SMALL))
            .w(px(2.0))
            .rounded(px(1.0))
            .bg(paint(ink.text, ink.text_alpha))
    })
}

/// A row nobody chooses: a section's name, a line of detail. Laid out as
/// [`menu_row`], so its contents line up with the rows around it.
pub fn menu_line(id: impl Into<ElementId>) -> Stateful<gpui::Div> {
    row_metrics(div().id(id))
}

fn row_metrics(row: Stateful<gpui::Div>) -> Stateful<gpui::Div> {
    row.flex_none()
        .min_h(px(UI_ROW))
        .px(px(Chrome::SPACE_GROUP))
        .flex()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
}

/// A row's leading light; `None` leaves its place empty.
pub fn menu_dot(color: Option<Rgba>) -> gpui::Div {
    let dot = div()
        .flex_none()
        .w(px(Chrome::PRESENCE))
        .h(px(Chrome::PRESENCE))
        .rounded(px(Chrome::PRESENCE / 2.0));
    match color {
        Some(color) => dot.bg(color),
        None => dot,
    }
}

/// How a [`menu_label`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuText {
    /// What the row is: a host's name, a job's.
    Title,
    /// Beside it, quieter: what a job is doing, when it changed.
    Detail,
    /// A path or an address, quieter and monospaced.
    Mono,
}

/// Text in a row. Cut short with an ellipsis rather than pushing the row wider.
pub fn menu_label(ink: Ink, text: &str, kind: MenuText) -> gpui::Div {
    let (size, line, alpha) = match kind {
        MenuText::Title => (Chrome::TITLE, TITLE_LINE, ink.text_alpha),
        MenuText::Detail | MenuText::Mono => (Chrome::DETAIL, DETAIL_LINE, ink.subtle_alpha),
    };
    let label = div()
        .min_w(px(0.0))
        .truncate()
        .text_size(px(size))
        .line_height(px(line))
        .text_color(paint(if kind == MenuText::Title { ink.text } else { ink.subtle }, alpha))
        .child(text.to_owned());
    if kind == MenuText::Mono { label.font_family(MONO_FONT) } else { label }
}

/// Text that may wrap to `lines` lines before it is cut short.
pub fn menu_text(ink: Ink, text: &str, kind: MenuText, lines: usize) -> gpui::Div {
    let label = menu_label(ink, text, kind);
    if lines <= 1 { label } else { label.whitespace_normal().line_clamp(lines) }
}

/// How tall a [`menu_text`] of `kind` is at `lines` lines.
pub fn menu_text_height(kind: MenuText, lines: usize) -> f32 {
    let line = if kind == MenuText::Title { TITLE_LINE } else { DETAIL_LINE };
    line * lines as f32
}

/// A section's name, over the rows that belong to it.
pub fn menu_section(ink: Ink, text: &str) -> gpui::Div {
    menu_label(ink, text, MenuText::Detail).font_weight(FontWeight::SEMIBOLD)
}

/// The hairline between two groups of rows.
pub fn menu_divider(ink: Ink) -> gpui::Div {
    div()
        .flex_none()
        .my(px(Chrome::SPACE_SMALL))
        .h(px(Chrome::HAIRLINE))
        .bg(paint(ink.separator, ink.separator_alpha))
}

/// Under the list, over a hairline: the menu's own controls.
pub fn menu_footer(ink: Ink) -> gpui::Div {
    div()
        .flex_none()
        .mt(px(Chrome::SPACE_SMALL))
        .pt(px(Chrome::SPACE_SMALL))
        .border_t_1()
        .border_color(paint(ink.separator, ink.separator_alpha))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
}

/// One of the footer's icon buttons, named on hover. A disabled one is faint
/// and does nothing.
pub fn menu_action(
    id: impl Into<ElementId>,
    selector: &'static str,
    help: &str,
    mark: AnyElement,
    enabled: bool,
    ink: Ink,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    hit(id, selector, false, ink, move |event, window, cx| {
        cx.stop_propagation();
        if enabled {
            click(event, window, cx);
        }
    })
    .aria_label(help.to_owned())
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .size(px(UI_ROW))
    .when(!enabled, |action| action.opacity(DISABLED_OPACITY))
    .tooltip(tip(help.to_owned(), ink))
    .child(mark)
}

/// A disabled control is drawn this faint.
const DISABLED_OPACITY: f32 = 0.4;
