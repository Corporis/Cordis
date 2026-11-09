//! GPUI paint of the Settings window's content: the Mac `AppSettings`.
//!
//! A sidebar of sections and a grouped form, as the Mac app's
//! `NavigationSplitView` and `.formStyle(.grouped)` draw them: a section's
//! title in the title bar's row, a pushed page under its back button, and
//! rows in rounded groups split by hairlines.
//!
//! The view knows no settings. The host hands it the sections and the page
//! to show as data, and every click is a [`SettingsEvent`] the host answers
//! by handing it the next page. Only the text fields are the view's own,
//! kept per page so typing survives a redraw. This view opens no window.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, Image, IntoElement, MouseButton, Render,
    Subscription, Window, div, img, linear_color_stop, linear_gradient, prelude::*, px, relative,
};

use crate::Chrome;
use crate::field::{FieldEvent, FormStyle, TextField};
use crate::icons::{Icon, Style, Symbols, icon};
use crate::view::{Ink, SYSTEM_FONT, paint, tip};

/// `Chrome.settingsSidebarMin`: the sidebar's width.
pub const SIDEBAR: f32 = 168.0;
/// `Chrome.settingsMinWidth` and `settingsMinHeight`.
pub const MIN_WIDTH: f32 = 660.0;
pub const MIN_HEIGHT: f32 = 500.0;
/// `UIStyle.Mark.icon`: the app's icon in the sidebar's footer.
pub const APP_ICON: f32 = 18.0;
/// The window as it first opens.
pub const WIDTH: f32 = 820.0;
pub const HEIGHT: f32 = 552.0;

/// Body text on a Mac, and the sizes the form's other text uses.
const BODY: f32 = 13.0;
const TITLE2: f32 = 17.0;
const SUBHEADLINE: f32 = 11.0;
const CAPTION: f32 = 10.0;
/// `NSColor.placeholderTextColor` over a dark form: white at this opacity.
const PLACEHOLDER_ALPHA: f32 = 0.25;
/// AppKit's line: ascender to descender, where GPUI's own is taller.
const LINE: f32 = 1.2;
/// How much white the top of a badge's gradient (`Color.gradient`) takes.
const BADGE_SHEEN: f32 = 0.25;
/// Where the first sidebar row starts: under the traffic lights.
const SIDEBAR_TOP: f32 = 52.0;
const SIDEBAR_ROW: f32 = 35.0;
const SIDEBAR_INSET: f32 = 10.0;
const SIDEBAR_RADIUS: f32 = 8.0;
/// `UIStyle.Mark.badge` and `badgeRadius`.
const BADGE: f32 = 23.0;
const BADGE_RADIUS: f32 = 5.0;
/// `UIStyle.Space.wide`, `page`, `section`.
const WIDE: f32 = 28.0;
const PAGE: f32 = 24.0;
const SECTION: f32 = 16.0;
/// A pushed page's toolbar: the back button's row.
const TOOLBAR: f32 = 52.0;
/// A grouped form's spacing, measured off the Mac app: above the first
/// section, between sections, and from a section's header to its group.
const FORM_TOP: f32 = 21.5;
const FORM_GAP: f32 = 31.5;
const HEADER_GAP: f32 = 10.5;
/// A push button's row: taller than a text row.
const BUTTON_ROW_PAD: f32 = 11.0;
/// The grouped form's margins, row height and corner.
const FORM_INSET: f32 = 20.0;
const FORM_ROW: f32 = 36.0;
const FORM_ROW_INSET: f32 = 10.0;
const PANEL_RADIUS: f32 = 10.0;
/// `UIStyle.controlHeight`: an icon-only action's square.
const CONTROL: f32 = 22.0;
const BUTTON_HEIGHT: f32 = 23.0;
const BUTTON_RADIUS: f32 = 6.0;

/// The colours a form needs beyond the chrome's [`Ink`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettingsInk {
    pub chrome: Ink,
    /// `Theme.window`: behind the form.
    pub window: u32,
    /// A group's fill.
    pub group: u32,
    /// The selected sidebar row's fill, and its opacity.
    pub selection: u32,
    pub selection_alpha: f32,
    /// A push button's fill.
    pub control: u32,
    pub control_alpha: f32,
    pub success: u32,
    pub danger: u32,
}

/// One section in the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct SectionRow {
    pub title: String,
    pub icon: Icon,
    /// The badge's colour.
    pub tint: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Secondary,
    Warning,
    Danger,
}

/// One row of a group.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// Opens a page (`NavigationLink`): a title, a mark after it, a chevron.
    Link {
        id: String,
        title: String,
        icon: Option<Icon>,
        mark: Option<(Icon, Tone)>,
        help: Option<String>,
    },
    /// `LabeledContent`: a name and what it is.
    Value { label: String, value: String },
    /// A `LabeledContent` that is a button: the editor's Key. A click is a
    /// [`SettingsEvent::Link`].
    Press { id: String, label: String, value: String },
    /// A value with icon-only actions after it (`SettingsAction`), each named on hover.
    Actions { label: String, value: String, actions: Vec<RowAction> },
    /// A push button.
    Button { id: String, title: String, destructive: bool },
    /// A labelled text field.
    Field { id: String, label: String, value: String, placeholder: String, secure: bool },
    /// Icon-only choices with a hairline under the chosen one.
    Choice { id: String, options: Vec<(Icon, String)>, selected: usize },
    /// A labelled pop-up: the host shows the menu.
    Picker { id: String, label: String, value: String },
    /// Text standing alone: a problem.
    Note { text: String, tone: Tone },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowAction {
    pub id: String,
    pub icon: Icon,
    pub help: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Group {
    pub header: Option<String>,
    pub rows: Vec<Row>,
}

/// A button under the form: Cancel, Save.
#[derive(Clone, Debug, PartialEq)]
pub struct Footer {
    pub id: String,
    pub title: String,
    /// Return's, and drawn in the accent.
    pub default: bool,
    pub enabled: bool,
}

/// What the detail column shows.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Page {
    /// Identifies the page: its fields are kept while it stays the same.
    pub key: String,
    pub title: String,
    pub subtitle: String,
    /// Pushed over the list: a back button, and the title under the toolbar.
    pub back: bool,
    pub groups: Vec<Group>,
    pub buttons: Vec<Footer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsEvent {
    Section(usize),
    Back,
    Link(String),
    Action(String),
    Button(String),
    /// A field's text after an edit.
    Changed(String, String),
    Chose(String, usize),
    Picker(String),
    /// Return in a field: the default button.
    Submit,
    /// Escape in a field.
    Cancel,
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
        }
    }

    /// Shows `page`. Another page's fields start again from what it says.
    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if page.key != self.fields_of {
            self.fields.clear();
            self.fields_of = page.key.clone();
        }
        self.page = page;
        cx.notify();
    }

    /// The text field for `id`, made from the row the first time it is drawn.
    fn field(
        &mut self,
        id: &str,
        value: &str,
        placeholder: &str,
        secure: bool,
        cx: &mut Context<Self>,
    ) -> Entity<TextField> {
        if let Some((field, _)) = self.fields.get(id) {
            return field.clone();
        }
        let chrome = self.ink.chrome;
        let style = FormStyle {
            placeholder: placeholder.to_owned(),
            secure,
            subtle: chrome.subtle,
            subtle_alpha: PLACEHOLDER_ALPHA,
        };
        let field = cx.new(|cx| TextField::form(value, style, chrome.text, chrome.accent, cx));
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

    fn symbol(&self, which: Icon, rgb: u32, alpha: f32) -> AnyElement {
        icon(self.symbols.as_deref(), which, Style::Symbol, rgb, alpha)
    }

    fn tone(&self, tone: Tone) -> gpui::Rgba {
        let ink = self.ink;
        match tone {
            Tone::Secondary => paint(ink.chrome.subtle, ink.chrome.subtle_alpha),
            Tone::Warning => paint(ink.chrome.warning, 1.0),
            Tone::Danger => paint(ink.danger, 1.0),
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = self.ink;
        div()
            .flex()
            .flex_row()
            .size_full()
            .font_family(SYSTEM_FONT)
            .text_size(px(BODY))
            .line_height(relative(LINE))
            .text_color(paint(ink.chrome.text, ink.chrome.text_alpha))
            .child(sidebar(self, cx))
            .child(detail(self, cx))
    }
}

fn sidebar(view: &mut SettingsView, cx: &mut Context<SettingsView>) -> impl IntoElement {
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
            div()
                .id(("section", index))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(Chrome::SPACE_INLINE))
                .h(px(SIDEBAR_ROW))
                .px(px(Chrome::SPACE_INLINE))
                .rounded(px(SIDEBAR_RADIUS))
                .when(selected, |row| row.bg(paint(ink.selection, ink.selection_alpha)))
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
        .py(px(PANEL_RADIUS))
        .border_t_1()
        .border_color(paint(ink.chrome.separator, ink.chrome.separator_alpha))
        .children(view.app_icon.clone().map(|image| img(image).flex_none().size(px(APP_ICON))))
        .child(div().text_size(px(CAPTION)).font_weight(FontWeight::MEDIUM).child("Tether"))
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(CAPTION))
                .text_color(paint(ink.chrome.subtle, ink.chrome.subtle_alpha * 0.7))
                .child(format!("v{}", view.version)),
        );
    // Over the window's material a sidebar's labels draw vibrant: full white.
    div()
        .flex_none()
        .w(px(SIDEBAR))
        .h_full()
        .flex()
        .flex_col()
        .text_color(paint(ink.chrome.text, 1.0))
        .child(div().flex_none().h(px(SIDEBAR_TOP)))
        .child(div().flex().flex_col().gap(px(0.0)).px(px(SIDEBAR_INSET)).children(rows))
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

fn detail(view: &mut SettingsView, cx: &mut Context<SettingsView>) -> impl IntoElement {
    let ink = view.ink;
    let page = view.page.clone();
    let back = page.back.then(|| {
        div()
            .id("back")
            .absolute()
            .left(px(Chrome::SPACE_INSET))
            .top(px((TOOLBAR - CONTROL) / 2.0))
            .flex()
            .items_center()
            .justify_center()
            .size(px(CONTROL + Chrome::SPACE_GROUP))
            .rounded(px(BUTTON_RADIUS))
            .child(view.symbol(Icon::ChevronLeft, ink.chrome.text, ink.chrome.text_alpha))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Back)))
    });
    let heading = div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(Chrome::SPACE_SMALL))
        .px(px(WIDE))
        .pt(px(if page.back { TOOLBAR + PAGE } else { SECTION }))
        .pb(px(PANEL_RADIUS))
        .child(
            div().text_size(px(TITLE2)).font_weight(FontWeight::SEMIBOLD).child(page.title.clone()),
        )
        .child(
            div()
                .text_size(px(SUBHEADLINE))
                .text_color(paint(ink.chrome.subtle, ink.chrome.subtle_alpha))
                .child(page.subtitle.clone()),
        );
    let groups: Vec<AnyElement> = page
        .groups
        .iter()
        .enumerate()
        .map(|(index, group)| self::group(view, index, group, cx))
        .collect();
    let footer = (!page.buttons.is_empty()).then(|| {
        div()
            .flex_none()
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(Chrome::SPACE_GROUP))
            .px(px(SECTION))
            .pb(px(SECTION))
            .pt(px(Chrome::SPACE_GROUP))
            .children(page.buttons.iter().map(|button| footer_button(view, button, cx)))
    });
    div()
        .relative()
        .flex_1()
        .h_full()
        .flex()
        .flex_col()
        .bg(paint(ink.window, 1.0))
        .children(back)
        .child(heading)
        .child(
            div()
                .id("form")
                .flex_1()
                .overflow_y_scroll()
                .px(px(FORM_INSET))
                .pb(px(FORM_INSET))
                .children(groups),
        )
        .children(footer)
}

fn group(
    view: &mut SettingsView,
    index: usize,
    group: &Group,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    let rows: Vec<AnyElement> = group
        .rows
        .iter()
        .enumerate()
        .map(|(at, row)| {
            let line = self::row(view, row, cx);
            div()
                .when(at > 0, |cell| {
                    cell.child(
                        div()
                            .mx(px(FORM_ROW_INSET))
                            .h(px(Chrome::HAIRLINE))
                            .bg(paint(ink.chrome.separator, ink.chrome.separator_alpha)),
                    )
                })
                .child(line)
                .into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .pt(px(if index == 0 { FORM_TOP } else { FORM_GAP }))
        .children(group.header.clone().map(|header| {
            div()
                .px(px(FORM_ROW_INSET))
                .pb(px(HEADER_GAP))
                .font_weight(FontWeight::SEMIBOLD)
                .child(header)
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(px(PANEL_RADIUS))
                .bg(paint(ink.group, 1.0))
                .children(rows),
        )
        .into_any_element()
}

/// A row's frame: its height and inset, its content laid out leading to trailing.
fn line() -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_GROUP))
        .min_h(px(FORM_ROW))
        .px(px(FORM_ROW_INSET))
}

fn row(view: &mut SettingsView, row: &Row, cx: &mut Context<SettingsView>) -> AnyElement {
    let ink = view.ink;
    let secondary = paint(ink.chrome.subtle, ink.chrome.subtle_alpha);
    match row {
        Row::Link { id, title, icon, mark, help } => {
            let key = id.clone();
            let mut link = line()
                .id(gpui::ElementId::Name(format!("link-{id}").into()))
                .children(
                    icon.map(|which| view.symbol(which, ink.chrome.text, ink.chrome.text_alpha)),
                )
                .child(div().flex_1().truncate().child(title.clone()))
                .children(mark.map(|(which, tone)| {
                    let color = match tone {
                        Tone::Secondary => ink.success,
                        Tone::Warning => ink.chrome.warning,
                        Tone::Danger => ink.danger,
                    };
                    view.symbol(which, color, 1.0)
                }))
                .child(view.symbol(
                    Icon::ChevronRight,
                    ink.chrome.subtle,
                    ink.chrome.subtle_alpha * 0.7,
                ))
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Link(key.clone()))),
                );
            if let Some(help) = help {
                link = link.tooltip(tip(help.clone(), ink.chrome));
            }
            link.into_any_element()
        }
        Row::Value { label, value } => line()
            .child(div().flex_1().child(label.clone()))
            .child(div().text_color(secondary).truncate().child(value.clone()))
            .into_any_element(),
        Row::Press { id, label, value } => {
            let key = id.clone();
            line()
                .id(gpui::ElementId::Name(format!("press-{id}").into()))
                .child(div().flex_none().child(label.clone()))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .justify_end()
                        .min_w(px(0.0))
                        .text_color(secondary)
                        .truncate()
                        .child(value.clone()),
                )
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Link(key.clone()))))
                .into_any_element()
        }
        Row::Actions { label, value, actions } => line()
            .child(div().flex_none().child(label.clone()))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .text_color(secondary)
                    .truncate()
                    .child(value.clone()),
            )
            .children(actions.iter().map(|action| {
                let key = action.id.clone();
                let alpha = if action.enabled {
                    ink.chrome.text_alpha
                } else {
                    ink.chrome.subtle_alpha * 0.5
                };
                div()
                    .id(gpui::ElementId::Name(format!("action-{}", action.id).into()))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(CONTROL))
                    .child(view.symbol(action.icon, ink.chrome.text, alpha))
                    .tooltip(tip(action.help.clone(), ink.chrome))
                    .when(action.enabled, |button| {
                        button.on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(SettingsEvent::Action(key.clone()))
                        }))
                    })
            }))
            .into_any_element(),
        Row::Button { id, title, destructive } => {
            let key = id.clone();
            line()
                .py(px(BUTTON_ROW_PAD))
                .child(
                    div()
                        .id(gpui::ElementId::Name(format!("button-{id}").into()))
                        .flex_none()
                        .h(px(BUTTON_HEIGHT))
                        .px(px(Chrome::SPACE_INSET))
                        .flex()
                        .items_center()
                        .rounded(px(BUTTON_RADIUS))
                        .bg(paint(ink.control, ink.control_alpha))
                        .when(*destructive, |button| button.text_color(paint(ink.danger, 1.0)))
                        .child(title.clone())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(SettingsEvent::Button(key.clone()))
                        })),
                )
                .into_any_element()
        }
        Row::Field { id, label, value, placeholder, secure } => {
            let field = view.field(id, value, placeholder, *secure, cx);
            line()
                .child(div().flex_none().child(label.clone()))
                .child(div().flex_1().min_w(px(0.0)).child(field))
                .into_any_element()
        }
        Row::Choice { id, options, selected } => line()
            .gap(px(SECTION))
            .children(options.iter().enumerate().map(|(index, (which, title))| {
                let chosen = index == *selected;
                let key = id.clone();
                let (color, alpha) = if chosen {
                    (ink.chrome.text, ink.chrome.text_alpha)
                } else {
                    (ink.chrome.subtle, ink.chrome.subtle_alpha)
                };
                let rule = if chosen {
                    paint(ink.chrome.text, ink.chrome.text_alpha)
                } else {
                    paint(ink.chrome.separator, 0.35)
                };
                div()
                    .id(gpui::ElementId::Name(format!("choice-{id}-{index}").into()))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(Chrome::SPACE_SMALL))
                    .py(px(Chrome::SPACE_GROUP))
                    .child(view.symbol(*which, color, alpha))
                    .child(div().w_full().h(px(Chrome::HAIRLINE)).bg(rule))
                    .tooltip(tip(title.clone(), ink.chrome))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(SettingsEvent::Chose(key.clone(), index))
                    }))
            }))
            .into_any_element(),
        Row::Picker { id, label, value } => {
            let key = id.clone();
            line()
                .id(gpui::ElementId::Name(format!("picker-{id}").into()))
                .child(div().flex_1().child(label.clone()))
                .child(div().child(value.clone()))
                .child(view.symbol(Icon::ChevronDown, ink.chrome.subtle, ink.chrome.subtle_alpha))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Picker(key.clone()))),
                )
                .into_any_element()
        }
        Row::Note { text, tone } => line()
            .py(px(Chrome::SPACE_GROUP))
            .text_color(view.tone(*tone))
            .child(text.clone())
            .into_any_element(),
    }
}

fn footer_button(
    view: &SettingsView,
    button: &Footer,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    let key = button.id.clone();
    let enabled = button.enabled;
    div()
        .id(gpui::ElementId::Name(format!("footer-{}", button.id).into()))
        .flex_none()
        .h(px(BUTTON_HEIGHT))
        .px(px(Chrome::SPACE_INSET))
        .flex()
        .items_center()
        .rounded(px(BUTTON_RADIUS))
        .map(|chip| {
            if button.default && enabled {
                chip.bg(paint(ink.chrome.accent, 1.0)).text_color(paint(0xFFFFFF, 1.0))
            } else {
                chip.bg(paint(ink.control, ink.control_alpha))
            }
        })
        .when(!enabled, |chip| chip.opacity(0.5))
        .child(button.title.clone())
        .when(enabled, |chip| {
            chip.on_click(
                cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Button(key.clone()))),
            )
        })
        .into_any_element()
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
            success: 0x30D158,
            danger: 0xFF453A,
        }
    }

    #[gpui::test]
    fn a_click_on_a_section_a_link_or_a_button_is_an_event(cx: &mut TestAppContext) {
        let sections = vec![
            SectionRow { title: "General".into(), icon: Icon::General, tint: 0x8E8E93 },
            SectionRow { title: "Identities".into(), icon: Icon::Identities, tint: 0x30B0C7 },
        ];
        let page = Page {
            key: "list".into(),
            title: "Identities".into(),
            subtitle: "Hosts".into(),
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
        cx.simulate_click(
            gpui::point(px(60.0), px(SIDEBAR_TOP + SIDEBAR_ROW * 1.5)),
            gpui::Modifiers::none(),
        );
        // The first row of the form: below the heading and the group's top padding.
        let top = SECTION
            + (TITLE2 + SUBHEADLINE) * LINE
            + Chrome::SPACE_SMALL
            + PANEL_RADIUS
            + FORM_TOP
            + FORM_ROW / 2.0;
        cx.simulate_click(gpui::point(px(SIDEBAR + 200.0), px(top)), gpui::Modifiers::none());
        cx.simulate_click(
            gpui::point(px(SIDEBAR + FORM_INSET + 40.0), px(top + FORM_ROW + 8.0)),
            gpui::Modifiers::none(),
        );
        assert_eq!(
            *events.borrow(),
            [
                SettingsEvent::Section(1),
                SettingsEvent::Link("A".into()),
                SettingsEvent::Button("delete".into())
            ]
        );
    }
}
