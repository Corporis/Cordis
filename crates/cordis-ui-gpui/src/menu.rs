//! The popover menu that opens over the status bar. The host picker is one;
//! a plugin's list over its status meter is another ([`MenuView`]). Both are
//! built from these parts, so they cannot drift apart: the frame, the rows
//! with their dot and label, the hairline between groups, and the footer of
//! icon buttons. They are drawn as the host's context menus are: 24-point
//! rows, the highlight inset in rounded corners, and separators inset from
//! either side (`Chrome::MENU_*`), in the chrome's own ink — the theme's
//! surface, its accent for the highlight ([`Ink::highlight`]).
//!
//! [`MenuView`]: crate::MenuView

use cordis_ui::Tokens;
use cordis_ui::ink::system;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, Rgba, Stateful, Window, div, prelude::*,
    px, rgb,
};

use crate::icons::{Style, Symbols, icon};
use crate::paint::{DETAIL_LINE, MONO_FONT, TITLE_LINE, UI_ROW, hit, paint, tip};
use crate::view::Ink;
use cordis_ui::{Chrome, Icon, Rect};

/// One row of a menu.
pub const MENU_ROW: f32 = Chrome::MENU_ROW;

/// The group every [`menu_row`] is, so its text takes the highlight's
/// colour under the pointer with the highlight under it.
pub const MENU_ROW_GROUP: &str = "menu-row";

/// How far above the status bar a menu's bottom edge sits.
pub const MENU_GAP: f32 = Chrome::SPACE_SMALL;

/// What a [`menu_divider`] takes, with its margins.
pub const MENU_DIVIDER: f32 = Chrome::MENU_SEPARATOR;

/// Where a floating surface is drawn, which is what decides its material
/// over glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// A card inside a window — a dialog, the host picker, a note, the
    /// palette, a tip. Its backdrop is already the window's blur under the
    /// theme's tint.
    InWindow,
    /// A menu in a window of its own, which blurs what is behind it itself.
    OwnWindow,
}

/// The fill of every floating surface — menu, dialog, popover — from the
/// app's tokens, and nothing else. Without glass, or under a contrast
/// theme, the opaque surface. Over glass, a menu window is the workspace's
/// own material, the surface at the window's opacity over its blur; a card
/// inside a window is the style's veil of white, since laying the tint a
/// second time would darken it into a slab.
pub fn surface_fill(tokens: &Tokens, layer: Layer) -> Rgba {
    let ink = tokens.chrome;
    match (tokens.glass.filter(|_| ink.contrast.is_none()), layer) {
        (None, _) => paint(ink.surface, 1.0),
        (Some(_), Layer::InWindow) => paint(system::WHITE, tokens.style.veil),
        (Some(opacity), Layer::OwnWindow) => paint(ink.surface, opacity.clamp(0.0, 1.0)),
    }
}

/// How tall a menu draws: its hairline frame and padding, a search row when
/// there is one, the list up to `max_list`, and the footer when there is one.
pub fn menu_height(list: f32, search: bool, footer: bool, max_list: f32) -> f32 {
    let frame = Chrome::HAIRLINE * 2.0 + Chrome::MENU_PADDING * 2.0;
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
        .rounded(px(ink.radius.popover))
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
        .px(px(Chrome::MENU_HIGHLIGHT_INSET))
        .py(px(Chrome::MENU_PADDING))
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

/// A row that is chosen when pressed: the highlight under the pointer, and
/// when `highlighted`, its text in the highlight's ([`highlighted_ink`]). A
/// contrast theme marks it with an edge instead. Its contents go leading to
/// trailing.
pub fn menu_row(
    id: impl Into<ElementId>,
    selector: &'static str,
    highlighted: bool,
    ink: Ink,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    let row = menu_choice(id, selector, highlighted, ink, click);
    if ink.contrast.is_some() || highlighted {
        return row;
    }
    let (highlight, _) = ink.highlight();
    row.group(MENU_ROW_GROUP).hover(move |style| style.bg(rgb(highlight)))
}

/// A [`menu_row`] in a list that keeps its own highlight, moved by the
/// keyboard and the pointer alike: only `highlighted` draws it, so there is
/// never a second one under a pointer the keyboard has left.
pub fn menu_choice(
    id: impl Into<ElementId>,
    selector: &'static str,
    highlighted: bool,
    ink: Ink,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    if ink.contrast.is_some() {
        return row_metrics(hit(id, selector, highlighted, ink, click));
    }
    let row = div()
        .id(id)
        .role(gpui::Role::Button)
        .debug_selector(move || selector.to_owned())
        .on_click(click)
        .when(highlighted, |row| row.bg(rgb(ink.highlight().0)));
    row_metrics(row)
}

/// `ink` for what is drawn on a highlighted row: the highlight's text over
/// it. A contrast theme's row keeps its colours under its edge.
pub fn highlighted_ink(ink: Ink) -> Ink {
    if ink.contrast.is_some() {
        return ink;
    }
    let (_, text) = ink.highlight();
    Ink {
        text,
        subtle: text,
        text_alpha: 1.0,
        subtle_alpha: Chrome::HIGHLIGHT_SUBTLE_OPACITY,
        ..ink
    }
}

/// A row's mark — a check, a submenu's arrow — in the platform's symbols
/// where it has them.
pub fn menu_mark(symbols: Option<&dyn Symbols>, mark: Icon, rgb: u32, alpha: f32) -> AnyElement {
    icon(symbols, mark, Style::Accessory, rgb, alpha)
}

/// Marks the keyboard's current row on glass, in addition to the selection tint.
pub fn glass_menu_indicator(ink: Ink, active: bool) -> Option<gpui::Div> {
    (cfg!(windows) && active && ink.contrast.is_none()).then(|| {
        div()
            .absolute()
            .left(px(Chrome::GLASS_INDICATOR_INSET))
            .top(px(Chrome::SPACE_SMALL))
            .bottom(px(Chrome::SPACE_SMALL))
            .w(px(Chrome::GLASS_INDICATOR_WIDTH))
            .rounded(px(Chrome::GLASS_INDICATOR_WIDTH / 2.0))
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
        .min_h(px(Chrome::MENU_ROW))
        .px(px(Chrome::MENU_TEXT_INSET - Chrome::MENU_HIGHLIGHT_INSET))
        .rounded(px(Chrome::MENU_HIGHLIGHT_RADIUS))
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
        MenuText::Title => (Chrome::MENU_TEXT, TITLE_LINE, ink.text_alpha),
        MenuText::Detail | MenuText::Mono => (Chrome::DETAIL, DETAIL_LINE, ink.subtle_alpha),
    };
    let label = div()
        .min_w(px(0.0))
        .truncate()
        .text_size(px(size))
        .line_height(px(line))
        .text_color(paint(if kind == MenuText::Title { ink.text } else { ink.subtle }, alpha))
        .when(ink.contrast.is_none(), |label| {
            let (_, text) = ink.highlight();
            label.group_hover(MENU_ROW_GROUP, move |style| style.text_color(rgb(text)))
        })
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

/// The hairline between two groups of rows, inset from either side.
pub fn menu_divider(ink: Ink) -> gpui::Div {
    div()
        .flex_none()
        .h(px(Chrome::MENU_SEPARATOR))
        .px(px(Chrome::MENU_SEPARATOR_INSET - Chrome::MENU_HIGHLIGHT_INSET))
        .flex()
        .items_center()
        .child(div().w_full().h(px(Chrome::HAIRLINE)).bg(paint(ink.separator, ink.separator_alpha)))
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

#[cfg(test)]
mod glass_tests {
    use super::*;

    use cordis_ui::{Style, TerminalColors};

    fn tokens(dark: bool, glass: Option<f32>) -> Tokens {
        let terminal = TerminalColors {
            background: if dark { 0x12141A } else { 0xFBFBFC },
            foreground: 0,
            cursor: 0,
            ansi: [0; 16],
        };
        Tokens::resolve(Style::new(dark, terminal, glass), None, false)
    }

    /// A card over glass is the style's faint white veil, never the
    /// theme's tint again; one style's veil is another's.
    #[test]
    fn a_card_over_glass_is_the_styles_veil() {
        for dark in [true, false] {
            let glass = tokens(dark, Some(0.5));
            let fill = surface_fill(&glass, Layer::InWindow);
            assert_eq!((fill.r, fill.g, fill.b), (1.0, 1.0, 1.0));
            assert!((fill.a - glass.style.veil).abs() < 1e-6);
            let veiled = Tokens::resolve(Style { veil: 0.3, ..glass.style }, None, false);
            assert!((surface_fill(&veiled, Layer::InWindow).a - 0.3).abs() < 1e-6);
        }
    }

    /// One rule for every floating surface: opaque without glass or under a
    /// contrast theme; over glass a menu window is the window's material and
    /// a card in a window a veil.
    #[test]
    fn every_floating_surface_takes_its_fill_from_the_glass_token() {
        let opaque = tokens(true, None);
        let glass = tokens(true, Some(0.5));
        let surface = opaque.chrome.surface;
        for layer in [Layer::InWindow, Layer::OwnWindow] {
            assert_eq!(surface_fill(&opaque, layer), paint(surface, 1.0));
        }
        assert_eq!(surface_fill(&glass, Layer::OwnWindow), paint(surface, 0.5));
        let contrast = Ink {
            contrast: Some(crate::Contrast {
                selection: 0x0080ff,
                selected_text: 0xffffff,
                disabled: 0x808080,
            }),
            ..glass.chrome
        };
        let contrast = Tokens::resolve(glass.style, Some(contrast), false);
        for layer in [Layer::InWindow, Layer::OwnWindow] {
            assert_eq!(surface_fill(&contrast, layer), paint(surface, 1.0));
        }
    }
}
