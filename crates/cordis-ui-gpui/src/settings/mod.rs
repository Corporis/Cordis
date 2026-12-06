//! GPUI paint of the Settings window's content: the Mac `AppSettings`.
//!
//! A sidebar of sections and a grouped form, as System Settings draws one:
//! the page's title in the title bar's row (beside a back button when the
//! page was pushed), and under it a column of groups. A group is an
//! optional header, its rows in a rounded card split by hairlines, the
//! buttons that end it standing under the card at its trailing edge, and
//! its notes set small beneath.
//!
//! The view knows no settings. The host hands it the sections and the page
//! to show as data, and every click or key is a [`SettingsEvent`] the host
//! answers by handing it the next page. Only the text fields and what has
//! keyboard focus are the view's own, kept per page so typing survives a
//! redraw. This view opens no window.

mod controls;
mod rows;

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, FontWeight, Image, IntoElement,
    KeyDownEvent, Render, Role, Subscription, Window, div, img, linear_color_stop, linear_gradient,
    prelude::*, px, relative,
};

use crate::field::{FieldEvent, FormStyle, TextField};
use crate::icons::{Icon, Style, Symbols, icon};
use crate::paint::{SYSTEM_FONT, paint};
use crate::view::Ink;
use controls::{footer_button, push_button};
use rows::row;

mod phone;
use cordis_ui::Chrome;
use cordis_ui::{Group, Page, Row, SectionRow, SettingsEvent, Tone};
pub use phone::PhoneSettings;

/// `Chrome.settingsSidebarMin`: the sidebar's width.
pub const SIDEBAR: f32 = 168.0;
/// `Chrome.settingsMinWidth` and `settingsMinHeight`.
pub const MIN_WIDTH: f32 = 660.0;
pub const MIN_HEIGHT: f32 = 500.0;
/// The app's icon in the sidebar's footer.
pub const APP_ICON: f32 = 18.0;
/// The window as it first opens.
pub const WIDTH: f32 = 820.0;
pub const HEIGHT: f32 = 552.0;

/// What a form is measured in: the type scale, a row and its controls,
/// and the rhythm between groups. A Mac's, or a phone's (UIKit's grouped
/// table: 44-point rows, 17-point text, its switch).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Metrics {
    /// The type scale: the body, the title bar's title, a section's
    /// header, what is said under a group, and the smallest words.
    pub(super) body: f32,
    pub(super) title: f32,
    pub(super) header: f32,
    pub(super) footnote: f32,
    pub(super) caption: f32,
    /// Rhythm: tight inside a group, generous between groups.
    pub(super) group_gap: f32,
    pub(super) header_gap: f32,
    /// A row: its least height, and the inset of its content and hairline.
    pub(super) row: f32,
    pub(super) row_inset: f32,
    pub(super) card_radius: f32,
    /// Controls: one height for fields, pop-ups, buttons and wells.
    pub(super) control: f32,
    pub(super) control_radius: f32,
    /// A text field's width at a row's end.
    pub(super) field_width: f32,
    /// The switch's track; its knob is inset from it.
    pub(super) switch_width: f32,
    pub(super) switch_height: f32,
}

impl Metrics {
    pub(super) const MAC: Self = Self {
        body: 13.0,
        title: 15.0,
        header: 12.0,
        footnote: 11.0,
        caption: 10.0,
        group_gap: 22.0,
        header_gap: 6.0,
        row: 34.0,
        row_inset: 12.0,
        card_radius: 10.0,
        control: 22.0,
        control_radius: 6.0,
        field_width: 240.0,
        switch_width: 32.0,
        switch_height: 18.0,
    };

    pub(super) const PHONE: Self = Self {
        body: 17.0,
        title: 17.0,
        header: 13.0,
        footnote: 13.0,
        caption: 12.0,
        group_gap: 28.0,
        header_gap: 7.0,
        row: 44.0,
        row_inset: 16.0,
        card_radius: 10.0,
        control: 32.0,
        control_radius: 8.0,
        field_width: 190.0,
        switch_width: 51.0,
        switch_height: 31.0,
    };
}

/// `NSColor.placeholderTextColor`: the text colour at this opacity.
const PLACEHOLDER_ALPHA: f32 = 0.35;
/// AppKit's line: ascender to descender, where GPUI's own is taller.
const LINE: f32 = 1.2;
/// How much white the top of a badge's gradient (`Color.gradient`) takes.
const BADGE_SHEEN: f32 = 0.25;
/// Where the first sidebar row starts: under the traffic lights.
const SIDEBAR_TOP: f32 = 52.0;
const SIDEBAR_ROW: f32 = 35.0;
const SIDEBAR_INSET: f32 = 10.0;
const SIDEBAR_RADIUS: f32 = 8.0;
/// A sidebar badge, and its corners.
const BADGE: f32 = 23.0;
const BADGE_RADIUS: f32 = 5.0;
/// The title bar's row over the form: as tall as the sidebar's top, so the
/// title sits level with the traffic lights.
const TOOLBAR: f32 = SIDEBAR_TOP;
/// The form's column: never wider than this, centred in the window.
const COLUMN: f32 = 600.0;
const COLUMN_INSET: f32 = 20.0;
/// The space under a group, before what is said under it.
const UNDER_CARD: f32 = 8.0;
/// A shortcut well's width.
const WELL_WIDTH: f32 = 96.0;
/// The switch's knob inset in its track, and the off track's ink.
const SWITCH_INSET: f32 = 2.0;
const SWITCH_OFF_ALPHA: f32 = 0.18;
/// The keyboard focus ring: its width and opacity over the accent.
const RING: f32 = 2.0;
const RING_ALPHA: f32 = 0.55;

/// The colours a form needs beyond the chrome's [`Ink`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettingsInk {
    pub chrome: Ink,
    /// `Theme.window`: behind the form, and inside a text field.
    pub window: u32,
    /// A group's fill.
    pub group: u32,
    /// The selected sidebar row's fill, and its opacity.
    pub selection: u32,
    pub selection_alpha: f32,
    /// A push button's and a pop-up's fill.
    pub control: u32,
    pub control_alpha: f32,
    /// How much of [`Self::window`] lies over the sidebar's material: what
    /// the system's sidebar material tints, so the desktop shows only
    /// faintly and the two columns read as one window. 1 when the system
    /// asks for no transparency.
    pub sidebar_alpha: f32,
}

pub struct SettingsView {
    pub sections: Vec<SectionRow>,
    pub selected: usize,
    pub page: Page,
    pub ink: SettingsInk,
    pub symbols: Option<Arc<dyn Symbols>>,
    /// The app's icon in the sidebar's footer, and its version.
    pub app_icon: Option<Arc<Image>>,
    pub version: String,
    fields: HashMap<String, (Entity<TextField>, Subscription)>,
    fields_of: String,
    /// Each focusable control's handle, by its key; kept per page.
    focus: HashMap<String, FocusHandle>,
    /// The sidebar's one focus stop: arrows move through its sections.
    sidebar: Option<FocusHandle>,
    /// The field with the caret, as of this frame: its frame draws the ring.
    focused_field: Option<String>,
    /// On a phone: the list or a pushed page, one at a time.
    pub phone: Option<PhoneSettings>,
    /// The phone's push and pop between the list and a page.
    stack: crate::motion::Stack,
    /// A page inside a section going or coming back, while it slides away:
    /// what it showed and its own fields (`phone::Leaving`).
    leaving: Option<phone::Leaving>,
    /// The push or pop inside a section.
    within: crate::motion::Stack,
    /// Back was asked for: the page that comes next is the one under.
    backing: bool,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        sections: Vec<SectionRow>,
        ink: SettingsInk,
        symbols: Option<Arc<dyn Symbols>>,
    ) -> Self {
        Self {
            sections,
            selected: 0,
            page: Page::default(),
            ink,
            symbols,
            app_icon: None,
            version: String::new(),
            fields: HashMap::new(),
            fields_of: String::new(),
            focus: HashMap::new(),
            sidebar: None,
            focused_field: None,
            phone: None,
            stack: crate::motion::Stack::default(),
            leaving: None,
            within: crate::motion::Stack::default(),
            backing: false,
        }
    }

    /// Shows `page`. Another page's fields start again from what it says.
    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if page.key != self.fields_of {
            let fields = std::mem::take(&mut self.fields);
            let focus = std::mem::take(&mut self.focus);
            phone::leave(self, &page, fields, focus);
            self.fields_of = page.key.clone();
        }
        self.backing = false;
        // A field whose row left the page comes back saying what its row says.
        self.fields.retain(|id, _| {
            page.groups.iter().flat_map(|group| &group.rows).any(|row| match row {
                Row::Field { id: shown, .. } | Row::Search { id: shown, .. } => shown == id,
                _ => false,
            })
        });
        self.page = page;
        cx.notify();
    }

    /// The field `id` holds `text` now, when it is drawn; one not drawn
    /// yet starts from its row.
    pub fn set_field_text(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        if let Some((field, _)) = self.fields.get(id) {
            field.update(cx, |field, cx| field.set_text(text, cx));
        }
    }

    pub fn set_ink(&mut self, ink: SettingsInk, cx: &mut Context<Self>) {
        self.ink = ink;
        let chrome = ink.chrome;
        for (field, _) in self.fields.values() {
            field.update(cx, |field, cx| {
                field.set_colors(chrome.text, chrome.accent, chrome.subtle, cx);
            });
        }
        cx.notify();
    }

    /// The text field for `id`, made from the row the first time it is drawn.
    /// `leading` starts its text at the leading edge, as a search's and a
    /// Mac's boxed field's; a phone's row value sits at the trailing edge.
    fn field(
        &mut self,
        id: &str,
        value: &str,
        placeholder: &str,
        secure: bool,
        leading: bool,
        cx: &mut Context<Self>,
    ) -> Entity<TextField> {
        if let Some((field, _)) = self.fields.get(id) {
            return field.clone();
        }
        let chrome = self.ink.chrome;
        let style = FormStyle {
            placeholder: placeholder.to_owned(),
            secure,
            subtle: chrome.text,
            subtle_alpha: PLACEHOLDER_ALPHA,
            leading,
        };
        let field = cx.new(|cx| TextField::form(value, style, chrome.text, chrome.accent, cx));
        // A field is a stop for Tab like every other control.
        let _ = field.read(cx).focus_handle().clone().tab_stop(true);
        let key = id.to_owned();
        let events = cx.subscribe(&field, move |_, _, event: &FieldEvent, cx| {
            cx.emit(match event {
                FieldEvent::Changed(text) => SettingsEvent::Changed(key.clone(), text.clone()),
                FieldEvent::Submit(_) => SettingsEvent::Submit,
                FieldEvent::Cancel => SettingsEvent::Cancel,
            });
        });
        self.fields.insert(id.to_owned(), (field.clone(), events));
        field
    }

    /// The focus handle of the control `key`, made the first time it is drawn.
    fn focus_handle(&mut self, key: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.focus.entry(key.to_owned()).or_insert_with(|| cx.focus_handle().tab_stop(true)).clone()
    }

    fn sidebar_focus(&mut self, cx: &mut Context<Self>) -> FocusHandle {
        self.sidebar.get_or_insert_with(|| cx.focus_handle().tab_stop(true)).clone()
    }

    /// What this form is measured in: a phone's, or a Mac's.
    fn metrics(&self) -> Metrics {
        if self.phone.is_some() { Metrics::PHONE } else { Metrics::MAC }
    }

    fn symbol(&self, which: Icon, rgb: u32, alpha: f32) -> AnyElement {
        icon(self.symbols.as_deref(), which, Style::Symbol, rgb, alpha)
    }

    fn tone(&self, tone: Tone) -> gpui::Rgba {
        let (rgb, alpha) = self.ink.chrome.tone(tone);
        paint(rgb, alpha)
    }

    fn secondary(&self) -> gpui::Rgba {
        paint(self.ink.chrome.subtle, self.ink.chrome.subtle_alpha)
    }

    /// Tab and Shift-Tab move through the controls; Escape leaves a pushed page.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        match keys.key.as_str() {
            "tab" if !keys.modifiers.control && !keys.modifiers.platform => {
                if keys.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                cx.stop_propagation();
            }
            "escape" if self.page.back => {
                self.backing = true;
                cx.emit(SettingsEvent::Back);
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.metrics();
        let ink = self.ink;
        self.focused_field = self
            .fields
            .iter()
            .find(|(_, (field, _))| field.read(cx).focus_handle().is_focused(window))
            .map(|(id, _)| id.clone());
        if let Some(phone) = self.phone {
            return phone::render(self, phone, window, cx);
        }
        let sidebar_focus = self.sidebar_focus(cx);
        // Nothing has focus when the window opens: the sections take it, so
        // the arrows work at once, as in System Settings.
        if window.focused(cx).is_none() {
            window.focus(&sidebar_focus, cx);
        }
        let sidebar_focused = sidebar_focus.is_focused(window);
        div()
            .flex()
            .flex_row()
            .size_full()
            .font_family(SYSTEM_FONT)
            .text_size(px(m.body))
            .line_height(relative(LINE))
            .text_color(paint(ink.chrome.text, ink.chrome.text_alpha))
            .on_key_down(cx.listener(Self::key_down))
            .child(sidebar(self, sidebar_focus, sidebar_focused, cx))
            .child(detail(self, cx))
    }
}

fn sidebar(
    view: &mut SettingsView,
    focus: FocusHandle,
    focused: bool,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let m = view.metrics();
    let ink = view.ink;
    let rows: Vec<AnyElement> = view
        .sections
        .iter()
        .enumerate()
        .map(|(index, section)| {
            let selected = index == view.selected;
            let badge = div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(BADGE))
                .rounded(px(BADGE_RADIUS))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(paint(sheen(section.tint), 1.0), 0.0),
                    linear_color_stop(paint(section.tint, 1.0), 1.0),
                ))
                .child(icon(view.symbols.as_deref(), section.icon, Style::Badge, 0xFFFFFF, 1.0));
            // With the keyboard in the list, the selection takes the accent.
            let fill = if focused {
                paint(ink.chrome.accent, 1.0)
            } else {
                paint(ink.selection, ink.selection_alpha)
            };
            div()
                .id(("section", index))
                .role(Role::Tab)
                .aria_label(section.title.clone())
                .aria_selected(selected)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(Chrome::SPACE_INLINE))
                .h(px(SIDEBAR_ROW))
                .px(px(Chrome::SPACE_INLINE))
                .rounded(px(SIDEBAR_RADIUS))
                .when(selected, |row| row.bg(fill))
                .when(selected && focused, |row| row.text_color(paint(0xFFFFFF, 1.0)))
                .child(badge)
                .child(section.title.clone())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Section(index))))
                .into_any_element()
        })
        .collect();
    let footer = div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_GROUP))
        .px(px(Chrome::SPACE_INSET))
        .py(px(m.card_radius))
        .border_t_1()
        .border_color(paint(ink.chrome.separator, ink.chrome.separator_alpha))
        .children(view.app_icon.clone().map(|image| img(image).flex_none().size(px(APP_ICON))))
        .child(div().text_size(px(m.caption)).font_weight(FontWeight::MEDIUM).child("Cordis"))
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(m.caption))
                .text_color(paint(ink.chrome.subtle, ink.chrome.subtle_alpha * 0.7))
                .child(format!("v{}", view.version)),
        );
    let count = view.sections.len();
    let selected = view.selected;
    // The material under a tint of the form's own ground, and the form's ink.
    div()
        .flex_none()
        .w(px(SIDEBAR))
        .h_full()
        .flex()
        .flex_col()
        .bg(paint(ink.window, ink.sidebar_alpha))
        .text_color(paint(ink.chrome.text, ink.chrome.text_alpha))
        .child(div().flex_none().h(px(SIDEBAR_TOP)))
        .child(
            div()
                .id("sections")
                .role(Role::TabList)
                .track_focus(&focus)
                .flex()
                .flex_col()
                .px(px(SIDEBAR_INSET))
                .on_key_down(cx.listener(move |_, event: &KeyDownEvent, _, cx| {
                    let next = match event.keystroke.key.as_str() {
                        "up" => selected.checked_sub(1),
                        "down" => Some(selected + 1).filter(|next| *next < count),
                        _ => return,
                    };
                    if let Some(next) = next {
                        cx.emit(SettingsEvent::Section(next));
                    }
                    cx.stop_propagation();
                }))
                .children(rows),
        )
        .child(div().flex_1())
        .child(footer)
}

/// `tint` with some white in it: the top of the badge.
fn sheen(tint: u32) -> u32 {
    let lift = |shift: u32| {
        let channel = ((tint >> shift) & 0xFF) as f32;
        ((channel + (255.0 - channel) * BADGE_SHEEN).round() as u32) << shift
    };
    lift(16) | lift(8) | lift(0)
}

/// The title bar's row: Back when the page was pushed, then the title and,
/// for a page about one thing, what that thing is.
fn toolbar(view: &mut SettingsView, page: &Page, cx: &mut Context<SettingsView>) -> gpui::Div {
    let m = view.metrics();
    let ink = view.ink;
    let back = page.back.then(|| {
        let focus = view.focus_handle("back", cx);
        controls::focusable(
            div()
                .id("back")
                .role(Role::Button)
                .aria_label("Back")
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(m.control + Chrome::SPACE_INLINE))
                .rounded(px(m.control_radius))
                .child(view.symbol(Icon::ChevronLeft, ink.chrome.text, ink.chrome.text_alpha))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Back))),
            &focus,
            SettingsEvent::Back,
            ink,
            cx,
        )
    });
    let subtitle = (!page.subtitle.is_empty()).then(|| {
        div()
            .text_size(px(m.footnote))
            .text_color(view.secondary())
            .truncate()
            .child(page.subtitle.clone())
    });
    div()
        .flex_none()
        .h(px(TOOLBAR))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_SMALL))
        .pl(px(if page.back { Chrome::SPACE_INSET } else { COLUMN_INSET + m.row_inset }))
        .pr(px(COLUMN_INSET))
        .children(back)
        .child(
            div()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(m.title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(page.title.clone()),
                )
                .children(subtitle),
        )
}

fn detail(view: &mut SettingsView, cx: &mut Context<SettingsView>) -> impl IntoElement {
    let ink = view.ink;
    let page = view.page.clone();
    let toolbar = toolbar(view, &page, cx);
    let groups: Vec<AnyElement> = page
        .groups
        .iter()
        .enumerate()
        .map(|(index, group)| self::group(view, index, group, cx))
        .collect();
    let footer = (!page.buttons.is_empty()).then(|| {
        column().child(
            div()
                .w_full()
                .max_w(px(COLUMN))
                .flex()
                .flex_row()
                .justify_end()
                .gap(px(Chrome::SPACE_GROUP))
                .py(px(Chrome::SPACE_INSET))
                .children(page.buttons.iter().map(|button| footer_button(view, button, cx))),
        )
    });
    div()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex()
        .flex_col()
        .bg(paint(ink.window, 1.0))
        .child(toolbar)
        .child(
            div()
                .id("form")
                .flex_1()
                .overflow_y_scroll()
                .pb(px(COLUMN_INSET))
                .child(column().children(groups)),
        )
        .children(footer.map(|footer| {
            div()
                .flex_none()
                .border_t_1()
                .border_color(paint(ink.chrome.separator, ink.chrome.separator_alpha))
                .child(footer)
        }))
}

/// The form's column: what it holds is centred, and never wider than [`COLUMN`].
fn column() -> gpui::Div {
    div().w_full().flex().flex_col().items_center().px(px(COLUMN_INSET))
}

/// A group: its header, its rows in a card, the buttons that end it under
/// the card, and its notes.
fn group(
    view: &mut SettingsView,
    index: usize,
    group: &Group,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let m = view.metrics();
    let ink = view.ink;
    let notes: Vec<(&str, Tone)> = group
        .rows
        .iter()
        .filter_map(|row| match row {
            Row::Note { text, tone } if !text.is_empty() => Some((text.as_str(), *tone)),
            _ => None,
        })
        .collect();
    let mut body: Vec<&Row> =
        group.rows.iter().filter(|row| !matches!(row, Row::Note { .. })).collect();
    let mut bar: Vec<&Row> = Vec::new();
    while let Some(Row::Button { .. }) = body.last() {
        bar.insert(0, body.pop().expect("a last row"));
    }
    let rows: Vec<AnyElement> = body
        .iter()
        .enumerate()
        .map(|(at, shown)| {
            let line = row(view, shown, cx);
            div()
                .when(at > 0, |cell| {
                    cell.child(
                        div()
                            .mx(px(m.row_inset))
                            .h(px(Chrome::HAIRLINE))
                            .bg(paint(ink.chrome.separator, ink.chrome.separator_alpha)),
                    )
                })
                .child(line)
                .into_any_element()
        })
        .collect();
    let card = (!rows.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .rounded(px(m.card_radius))
            .bg(paint(ink.group, 1.0))
            .border_1()
            .border_color(paint(ink.chrome.separator, ink.chrome.separator_alpha * 0.6))
            .children(rows)
    });
    let bar = (!bar.is_empty()).then(|| {
        div()
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(Chrome::SPACE_GROUP))
            .pt(px(if card.is_some() { UNDER_CARD } else { 0.0 }))
            .children(bar.into_iter().filter_map(|button| match button {
                Row::Button { id, title, destructive } => {
                    Some(push_button(view, id, title, *destructive, cx))
                }
                _ => None,
            }))
    });
    let notes = (!notes.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap(px(Chrome::SPACE_TIGHT))
            .px(px(m.row_inset))
            .pt(px(if card.is_some() || bar.is_some() { Chrome::SPACE_INLINE } else { 0.0 }))
            .text_size(px(m.footnote))
            .children(
                notes
                    .into_iter()
                    .map(|(text, tone)| div().text_color(view.tone(tone)).child(text.to_owned())),
            )
    });
    div()
        .w_full()
        .max_w(px(COLUMN))
        .flex()
        .flex_col()
        .pt(px(if index == 0 { Chrome::SPACE_TIGHT } else { m.group_gap }))
        .children(group.header.clone().map(|header| {
            div()
                .px(px(m.row_inset))
                .pb(px(m.header_gap))
                .text_size(px(m.header))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(view.secondary())
                .child(header)
        }))
        .children(card)
        .children(bar)
        .children(notes)
        .into_any_element()
}

/// A row's frame: its height and inset, its content laid out leading to trailing.
fn line(m: Metrics) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_GROUP))
        .min_h(px(m.row))
        .px(px(m.row_inset))
}

#[cfg(all(test, feature = "test-support"))]
mod clicks {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    fn ink() -> SettingsInk {
        SettingsInk {
            chrome: Ink {
                text: 0xFFFFFF,
                subtle: 0x999999,
                separator: 0x444444,
                accent: 0x0A84FF,
                surface: 0x222222,
                presence: 0x30D158,
                warning: 0xFF9F0A,
                danger: 0xFF453A,
                text_alpha: 1.0,
                subtle_alpha: 1.0,
                separator_alpha: 1.0,
            },
            window: 0x1E1E1E,
            group: 0x2A2A2A,
            selection: 0xFFFFFF,
            selection_alpha: 0.1,
            control: 0xFFFFFF,
            control_alpha: 0.12,
            sidebar_alpha: 0.78,
        }
    }

    fn password_page(key: bool, value: &str) -> Page {
        let secret = if key {
            Row::Press { id: "key".into(), label: "Key".into(), value: "None".into() }
        } else {
            Row::Field {
                id: "password".into(),
                label: "Password".into(),
                value: value.into(),
                placeholder: String::new(),
                secure: true,
            }
        };
        Page {
            key: "host-A".into(),
            groups: vec![Group { header: None, rows: vec![secret] }],
            ..Page::default()
        }
    }

    /// The host clears a password when Key is chosen; the field that comes
    /// back with Password must say what the host now holds, not what it showed.
    #[gpui::test]
    fn a_field_that_left_the_page_starts_again_from_its_row(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], ink(), None);
            view.show(password_page(false, "saved"), cx);
            view
        });
        let view = window.root(cx).unwrap();
        let text = |cx: &mut TestAppContext, value: &str| {
            view.update(cx, |view, cx| {
                view.field("password", value, "", true, true, cx).read(cx).text().to_owned()
            })
        };
        assert_eq!(text(cx, "saved"), "saved");
        view.update(cx, |view, cx| view.show(password_page(true, ""), cx));
        view.update(cx, |view, cx| view.show(password_page(false, ""), cx));
        assert_eq!(text(cx, ""), "");
    }

    #[gpui::test]
    fn a_click_on_a_section_a_link_or_a_button_is_an_event(cx: &mut TestAppContext) {
        let sections = vec![
            SectionRow {
                title: "General".into(),
                icon: Icon::General,
                tint: 0x8E8E93,
                hidden: false,
            },
            SectionRow {
                title: "Identities".into(),
                icon: Icon::Identities,
                tint: 0x30B0C7,
                hidden: false,
            },
        ];
        let page = Page {
            key: "list".into(),
            title: "Identities".into(),
            subtitle: String::new(),
            back: false,
            groups: vec![Group {
                header: None,
                rows: vec![
                    Row::Link {
                        id: "A".into(),
                        title: "web".into(),
                        icon: None,
                        mark: None,
                        help: None,
                    },
                    Row::Button {
                        id: "delete".into(),
                        title: "Delete Host…".into(),
                        destructive: true,
                    },
                ],
            }],
            buttons: vec![],
        };
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(sections, ink(), None);
            view.show(page, cx);
            view
        });
        let view = window.root(cx).unwrap();
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, event: &SettingsEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach()
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        cx.simulate_click(
            gpui::point(px(60.0), px(SIDEBAR_TOP + SIDEBAR_ROW * 1.5)),
            gpui::Modifiers::none(),
        );
        let link = cx.debug_bounds("link-A").expect("the link is drawn");
        cx.simulate_click(link.center(), gpui::Modifiers::none());
        // The button that ends the group stands under its card.
        let button = cx.debug_bounds("button-delete").expect("the button is drawn");
        assert!(button.top() > link.bottom());
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        assert_eq!(
            *events.borrow(),
            [
                SettingsEvent::Section(1),
                SettingsEvent::Link("A".into()),
                SettingsEvent::Button("delete".into())
            ]
        );
    }

    /// Tab reaches a switch, and Space flips it, as a click would.
    #[gpui::test]
    fn space_on_a_focused_switch_flips_it(cx: &mut TestAppContext) {
        let page = Page {
            key: "general".into(),
            title: "General".into(),
            groups: vec![Group {
                header: Some("Window".into()),
                rows: vec![Row::Toggle {
                    id: "top".into(),
                    label: "Keep Window on Top".into(),
                    symbol: None,
                    on: false,
                    help: None,
                }],
            }],
            ..Page::default()
        };
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], ink(), None);
            view.show(page, cx);
            view
        });
        let view = window.root(cx).unwrap();
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, event: &SettingsEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach()
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        // The sidebar holds focus first; Tab reaches the switch.
        cx.simulate_keystrokes("tab space");
        assert_eq!(*events.borrow(), [SettingsEvent::Toggled("top".into(), true)]);
    }

    /// A stepper's two buttons step down and up.
    #[gpui::test]
    fn a_stepper_steps_both_ways(cx: &mut TestAppContext) {
        let page = Page {
            key: "appearance".into(),
            groups: vec![Group {
                header: None,
                rows: vec![Row::Stepper {
                    id: "size".into(),
                    label: "Size".into(),
                    value: "13 pt".into(),
                }],
            }],
            ..Page::default()
        };
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], ink(), None);
            view.show(page, cx);
            view
        });
        let view = window.root(cx).unwrap();
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, event: &SettingsEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach()
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        for key in ["step-size-down", "step-size-up"] {
            let bounds = cx.debug_bounds(key).expect("the step is drawn");
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        }
        assert_eq!(
            *events.borrow(),
            [SettingsEvent::Step("size".into(), false), SettingsEvent::Step("size".into(), true)]
        );
    }

    /// On a phone, a page inside a section gives way by sliding: deeper is
    /// a push, Back a pop, and the page going keeps what was typed in it
    /// while it is still on screen.
    #[gpui::test]
    fn a_page_inside_a_section_slides_and_keeps_its_fields(cx: &mut TestAppContext) {
        let section = Page { key: "Identities".into(), back: false, ..Page::default() };
        let host = Page { back: true, ..password_page(false, "typed") };
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], ink(), None);
            view.phone = Some(PhoneSettings { pushed: true, motion: true, sheet: false });
            view.show(section.clone(), cx);
            view
        });
        let view = window.root(cx).unwrap();
        let leaving = |cx: &mut TestAppContext| {
            view.update(cx, |view, _| {
                view.leaving.as_ref().map(|leaving| (leaving.page_key(), leaving.forward()))
            })
        };
        view.update(cx, |view, cx| view.show(host.clone(), cx));
        assert_eq!(leaving(cx), Some(("Identities".into(), true)), "deeper is a push");

        view.update(cx, |view, cx| {
            view.field("password", "typed", "", true, true, cx);
            view.backing = true;
            view.show(section.clone(), cx);
        });
        assert_eq!(leaving(cx), Some((host.key.clone(), false)), "Back is a pop");
        let kept = view.update(cx, |view, cx| {
            view.leaving.as_ref().and_then(|leaving| leaving.field_text("password", cx))
        });
        assert_eq!(kept.as_deref(), Some("typed"));
        assert!(view.update(cx, |view, _| view.fields.is_empty()), "the page shown has its own");

        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(500));
        view.update(&mut cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(view.update(&mut cx, |view, _| view.leaving.is_none()), "gone once it has slid");
    }

    #[gpui::test]
    fn without_motion_a_page_changes_in_place(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], ink(), None);
            view.phone = Some(PhoneSettings { pushed: true, motion: false, sheet: false });
            view.show(Page { key: "a".into(), ..Page::default() }, cx);
            view.show(Page { key: "b".into(), back: true, ..Page::default() }, cx);
            view
        });
        let view = window.root(cx).unwrap();
        assert!(view.update(cx, |view, _| view.leaving.is_none()));
    }
}
