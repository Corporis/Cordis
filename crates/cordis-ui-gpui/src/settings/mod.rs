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
#[cfg(windows)]
mod form_focus;
mod rows;
mod slider;

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, FontWeight, Image, IntoElement,
    KeyDownEvent, Render, Role, Subscription, Window, WindowControlArea, div, img,
    linear_color_stop, linear_gradient, prelude::*, px, relative,
};

use crate::controls::{ControlInk, ControlSize, LINE, RING};
use crate::field::{FieldEvent, FormStyle, Prompt, TextField};
use crate::icons::{Icon, Style, Symbols, icon};
use crate::paint::{SYSTEM_FONT, paint, tip};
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
pub const WINDOWS_MIN_WIDTH: f32 = 500.0;
pub const WINDOWS_MIN_HEIGHT: f32 = 300.0;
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
        control: ControlSize::MAC.height,
        control_radius: ControlSize::MAC.radius,
        field_width: 240.0,
        switch_width: 32.0,
        switch_height: 18.0,
    };

    /// A control's height and corner, as the shared controls take them.
    pub(super) fn size(self) -> ControlSize {
        ControlSize { height: self.control, radius: self.control_radius }
    }

    pub(super) const PHONE: Self = Self {
        body: 17.0,
        title: 17.0,
        header: 13.0,
        footnote: 13.0,
        caption: 12.0,
        group_gap: 28.0,
        header_gap: 7.0,
        row: 60.0,
        row_inset: 16.0,
        card_radius: cordis_ui::phone::Touch::CARD_RADIUS,
        control: ControlSize::PHONE.height,
        control_radius: ControlSize::PHONE.radius,
        field_width: 190.0,
        switch_width: 51.0,
        switch_height: 31.0,
    };
}

/// `NSColor.placeholderTextColor`: the text colour at this opacity.
const PLACEHOLDER_ALPHA: f32 = 0.35;
/// How much white the top of a badge's gradient (`Color.gradient`) takes.
const BADGE_SHEEN: f32 = 0.25;
/// Where the first sidebar row starts: under the traffic lights.
const SIDEBAR_TOP: f32 = 52.0;
const SIDEBAR_COMPACT: f32 = 56.0;
const SIDEBAR_ROW: f32 = 35.0;
const SIDEBAR_INSET: f32 = 10.0;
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

/// The colours a form needs beyond the chrome's [`Ink`] (`cordis_ui::ink`).
pub use cordis_ui::ink::SettingsInk;

/// How Settings paints with its ink: the shared controls' colours, the
/// highlight and the focus ring.
pub(super) trait SettingsPaint {
    fn controls(self) -> ControlInk;
    fn highlight(self) -> (u32, u32);
    fn ring(self) -> gpui::Rgba;
}

impl SettingsPaint for SettingsInk {
    /// What the shared controls draw with: a field holds the window's fill.
    fn controls(self) -> ControlInk {
        ControlInk {
            chrome: self.chrome,
            field: self.window,
            control: self.control,
            control_alpha: self.control_alpha,
        }
    }

    fn highlight(self) -> (u32, u32) {
        self.chrome.highlight()
    }

    fn ring(self) -> gpui::Rgba {
        self.controls().ring()
    }
}

pub struct SettingsView {
    pub sections: Vec<SectionRow>,
    pub selected: usize,
    pub page: Page,
    pub symbols: Option<Arc<dyn Symbols>>,
    /// The app's icon in the sidebar's footer, and its version.
    pub app_icon: Option<Arc<Image>>,
    #[cfg(windows)]
    prepared_app_icon: Option<Arc<gpui::RenderImage>>,
    pub version: String,
    /// Settings uses the same in-client controls as the Windows workspace.
    pub caption_buttons: bool,
    fields: HashMap<String, (Entity<TextField>, Subscription)>,
    fields_of: String,
    /// Each focusable control's handle, by its key; kept per page.
    focus: HashMap<String, FocusHandle>,
    /// The sidebar's one focus stop: arrows move through its sections.
    sidebar: Option<FocusHandle>,
    sidebar_scroll: gpui::ScrollHandle,
    sidebar_selection: Option<(usize, gpui::Pixels)>,
    #[cfg(windows)]
    form_scroll: gpui::ScrollHandle,
    #[cfg(windows)]
    form_bounds: form_focus::FormBounds,
    /// The field with the caret, as of this frame: its frame draws the ring.
    focused_field: Option<String>,
    slider_drag: Option<(String, u8)>,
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
    pub fn new(sections: Vec<SectionRow>, symbols: Option<Arc<dyn Symbols>>) -> Self {
        Self {
            sections,
            selected: 0,
            page: Page::default(),
            symbols,
            app_icon: None,
            #[cfg(windows)]
            prepared_app_icon: None,
            version: String::new(),
            caption_buttons: false,
            fields: HashMap::new(),
            fields_of: String::new(),
            focus: HashMap::new(),
            sidebar: None,
            sidebar_scroll: Default::default(),
            sidebar_selection: None,
            #[cfg(windows)]
            form_scroll: Default::default(),
            #[cfg(windows)]
            form_bounds: Default::default(),
            focused_field: None,
            slider_drag: None,
            phone: None,
            stack: crate::motion::Stack::default(),
            leaving: None,
            within: crate::motion::Stack::default(),
            backing: false,
        }
    }

    #[cfg(windows)]
    pub fn set_prepared_app_icon(&mut self, icon: Option<Arc<gpui::RenderImage>>) {
        self.prepared_app_icon = icon;
    }

    fn app_icon_source(&self) -> Option<gpui::ImageSource> {
        #[cfg(windows)]
        if let Some(icon) = &self.prepared_app_icon {
            return Some(icon.clone().into());
        }
        self.app_icon.clone().map(Into::into)
    }

    /// Shows `page`. Another page's fields start again from what it says.
    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if page.key != self.fields_of {
            self.cancel_percentage_preview(cx);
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
        if self.slider_drag.as_ref().is_some_and(|(active, _)| {
            !page
                .groups
                .iter()
                .flat_map(|group| &group.rows)
                .any(|row| matches!(row, Row::Percentage { id, .. } if id == active))
        }) {
            self.cancel_percentage_preview(cx);
        }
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

    pub fn cancel_percentage_preview(&mut self, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.slider_drag.take() {
            cx.emit(SettingsEvent::PreviewPercentage(id, None));
            cx.notify();
        }
    }

    /// Settings' ink: the app's style ([`crate::tokens`]), read as it
    /// draws, never kept.
    pub fn ink(&self, cx: &gpui::App) -> SettingsInk {
        crate::tokens(cx).settings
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
        let style = FormStyle {
            placeholder: placeholder.to_owned(),
            secure,
            prompt: Prompt::Faint(PLACEHOLDER_ALPHA),
            leading,
        };
        let field = cx.new(|cx| TextField::form(value, style, cx));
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

    /// A button's or a field's size, in the style's corners.
    fn control_size(&self, cx: &gpui::App) -> ControlSize {
        ControlSize { radius: self.control_radius(cx), ..self.metrics().size() }
    }

    /// A control's corners: a phone's are UIKit's; a Mac's, the style's.
    fn control_radius(&self, cx: &gpui::App) -> f32 {
        if self.phone.is_some() {
            Metrics::PHONE.control_radius
        } else {
            self.ink(cx).chrome.radius.control
        }
    }

    fn symbol(&self, which: Icon, rgb: u32, alpha: f32) -> AnyElement {
        icon(self.symbols.as_deref(), which, Style::Symbol, rgb, alpha)
    }

    fn tone(&self, tone: Tone, cx: &gpui::App) -> gpui::Rgba {
        let (rgb, alpha) = self.ink(cx).chrome.tone(tone);
        paint(rgb, alpha)
    }

    fn secondary(&self, cx: &gpui::App) -> gpui::Rgba {
        paint(self.ink(cx).chrome.subtle, self.ink(cx).chrome.subtle_alpha)
    }

    fn form_control(&self, element: impl IntoElement, focus: &FocusHandle) -> AnyElement {
        let element = element.into_any_element();
        #[cfg(windows)]
        let element = self.track_form_control(element, focus);
        #[cfg(not(windows))]
        let _ = focus;
        element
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
                #[cfg(windows)]
                self.reveal_focused_control(window, cx);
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
        #[cfg(windows)]
        self.form_bounds.borrow_mut().clear();
        if self.caption_buttons {
            crate::caption::begin_layout(window, cx);
        }
        let m = self.metrics();
        let ink = self.ink(cx);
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
        let viewport = window.viewport_size();
        let compact = self.caption_buttons && viewport.width < px(MIN_WIDTH);
        if self.caption_buttons && self.sidebar_selection != Some((self.selected, viewport.height))
        {
            self.sidebar_selection = Some((self.selected, viewport.height));
            self.sidebar_scroll.scroll_to_item(self.selected);
        }
        div()
            .flex()
            .flex_row()
            .size_full()
            .font_family(SYSTEM_FONT)
            .text_size(px(m.body))
            .line_height(relative(LINE))
            .text_color(paint(ink.chrome.text, ink.chrome.text_alpha))
            .on_key_down(cx.listener(Self::key_down))
            .child(sidebar(self, sidebar_focus, sidebar_focused, compact, cx))
            .child(detail(self, window, cx))
    }
}

fn sidebar(
    view: &mut SettingsView,
    focus: FocusHandle,
    focused: bool,
    compact: bool,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let m = view.metrics();
    let tokens = crate::tokens(cx);
    let ink = tokens.settings;
    let platform = tokens.style.platform;
    let windows = view.caption_buttons;
    let rows: Vec<AnyElement> = view
        .sections
        .iter()
        .enumerate()
        .map(|(index, section)| {
            let selected = index == view.selected;
            let contrast = ink.chrome.contrast.is_some();
            let (highlight, highlighted_text) = ink.highlight();
            let show_highlight = focused || contrast;
            let tinted = platform.tinted_badges && !contrast;
            let badge_text = if tinted {
                cordis_ui::ink::system::WHITE
            } else if selected && show_highlight {
                highlighted_text
            } else {
                ink.chrome.text
            };
            let badge = div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(BADGE))
                .rounded(px(BADGE_RADIUS))
                .when(tinted, |badge| {
                    badge.bg(linear_gradient(
                        180.0,
                        linear_color_stop(paint(sheen(section.tint), 1.0), 0.0),
                        linear_color_stop(paint(section.tint, 1.0), 1.0),
                    ))
                })
                .child(icon(view.symbols.as_deref(), section.icon, Style::Badge, badge_text, 1.0));
            let fill = if show_highlight {
                paint(highlight, 1.0)
            } else {
                paint(ink.selection, ink.selection_alpha)
            };
            let row_focus = focus.clone();
            div()
                .id(("section", index))
                .debug_selector(move || format!("settings-section-{index}"))
                .role(Role::Tab)
                .aria_label(section.title.clone())
                .aria_selected(selected)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(Chrome::SPACE_INLINE))
                .h(px(SIDEBAR_ROW))
                .when(windows, |row| row.flex_none())
                .px(px(Chrome::SPACE_INLINE))
                .rounded(px(platform.sidebar_radius))
                .when(selected, |row| row.bg(fill))
                .when(selected && show_highlight, |row| {
                    row.text_color(paint(highlighted_text, 1.0))
                })
                .child(badge)
                .when_else(
                    compact,
                    |row| row.justify_center().tooltip(tip(section.title.clone(), ink.chrome)),
                    |row| row.child(section.title.clone()),
                )
                .on_click(cx.listener(move |_, _, window, cx| {
                    if windows {
                        window.focus(&row_focus, cx);
                    }
                    cx.emit(SettingsEvent::Section(index));
                }))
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
        .children(view.app_icon_source().map(|image| img(image).flex_none().size(px(APP_ICON))))
        .child(div().text_size(px(m.caption)).font_weight(FontWeight::MEDIUM).child("Cordis"))
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(m.caption))
                .text_color(paint(
                    ink.chrome.subtle,
                    if ink.chrome.contrast.is_some() { 1.0 } else { ink.chrome.subtle_alpha * 0.7 },
                ))
                .child(format!("v{}", view.version)),
        );
    let count = view.sections.len();
    let selected = view.selected;
    // The material under a tint of the form's own ground, and the form's ink.
    div()
        .flex_none()
        .debug_selector(|| "settings-navigation".to_owned())
        .w(px(if compact { SIDEBAR_COMPACT } else { SIDEBAR }))
        .h_full()
        .flex()
        .flex_col()
        .bg(paint(ink.window, ink.sidebar_alpha))
        .text_color(paint(ink.chrome.text, ink.chrome.text_alpha))
        .child(div().id("settings-drag").flex_none().h(px(SIDEBAR_TOP)).when(windows, |title| {
            crate::caption::control_area(
                title.debug_selector(|| "settings-drag".to_owned()),
                WindowControlArea::Drag,
                true,
                cx,
            )
            .flex()
            .items_center()
            .text_size(px(m.footnote))
            .font_weight(FontWeight::MEDIUM)
            .text_color(paint(ink.chrome.subtle, ink.chrome.subtle_alpha))
            .when_else(
                compact,
                |title| {
                    let mark = view.app_icon_source().map_or_else(
                        || view.symbol(Icon::Settings, ink.chrome.subtle, ink.chrome.subtle_alpha),
                        |image| img(image).flex_none().size(px(APP_ICON)).into_any_element(),
                    );
                    title.justify_center().child(mark)
                },
                |title| title.px(px(Chrome::SPACE_INSET + 3.0)).child("Settings"),
            )
        }))
        .child(
            div()
                .id("sections")
                .debug_selector(|| "settings-sections".to_owned())
                .role(Role::TabList)
                .track_focus(&focus)
                .flex()
                .flex_col()
                .px(px(SIDEBAR_INSET))
                .when(windows, |list| {
                    list.aria_orientation(gpui::Orientation::Vertical)
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .track_scroll(&view.sidebar_scroll)
                })
                .on_key_down(cx.listener(move |_, event: &KeyDownEvent, _, cx| {
                    let next = match event.keystroke.key.as_str() {
                        "up" => selected.checked_sub(1),
                        "down" => Some(selected + 1).filter(|next| *next < count),
                        "home" if windows => (count > 0).then_some(0),
                        "end" if windows => count.checked_sub(1),
                        _ => return,
                    };
                    if let Some(next) = next {
                        cx.emit(SettingsEvent::Section(next));
                    }
                    cx.stop_propagation();
                }))
                .children(rows),
        )
        .when(!windows, |sidebar| sidebar.child(div().flex_1()))
        .when(!compact, |sidebar| sidebar.child(footer))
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
fn toolbar(
    view: &mut SettingsView,
    page: &Page,
    window: &Window,
    cx: &mut Context<SettingsView>,
) -> gpui::Div {
    let m = view.metrics();
    let ink = view.ink(cx);
    let back = page.back.then(|| {
        let focus = view.focus_handle("back", cx);
        controls::focusable(
            div()
                .id("back")
                .when(view.caption_buttons, |back| {
                    back.accessibility_id("settings-back")
                        .debug_selector(|| "settings-back".to_owned())
                })
                .role(Role::Button)
                .aria_label("Back")
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(m.control + Chrome::SPACE_INLINE))
                .rounded(px(view.control_radius(cx)))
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
            .text_color(view.secondary(cx))
            .truncate()
            .child(page.subtitle.clone())
    });
    let title = div()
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
        .children(subtitle);
    let custom_caption = view.caption_buttons && !window.is_fullscreen();
    let title = if custom_caption {
        crate::caption::control_area(
            div()
                .id("settings-page-drag")
                .debug_selector(|| "settings-page-drag".to_owned())
                .flex()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .items_center()
                .child(title.flex_1()),
            WindowControlArea::Drag,
            true,
            cx,
        )
        .into_any_element()
    } else {
        title.into_any_element()
    };
    div()
        .flex_none()
        .h(px(TOOLBAR))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_SMALL))
        .pl(px(if page.back { Chrome::SPACE_INSET } else { COLUMN_INSET + m.row_inset }))
        .pr(px(if view.caption_buttons { 0.0 } else { COLUMN_INSET }))
        .children(back)
        .child(title)
        .when(custom_caption, |toolbar| {
            toolbar.child(crate::caption::buttons(ink.chrome, Chrome::TAB, window, cx).self_start())
        })
}

fn detail(
    view: &mut SettingsView,
    window: &Window,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let ink = view.ink(cx);
    let page = view.page.clone();
    let toolbar = toolbar(view, &page, window, cx);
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
    let form = div()
        .id("form")
        .flex_1()
        .overflow_y_scroll()
        .pb(px(COLUMN_INSET))
        .child(column().children(groups));
    #[cfg(windows)]
    let form = form.track_scroll(&view.form_scroll);
    div()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex()
        .flex_col()
        .bg(paint(ink.window, ink.window_alpha))
        .child(toolbar)
        .child(form)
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
    let ink = view.ink(cx);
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
            .bg(paint(ink.group, ink.group_alpha))
            .border_1()
            .border_color(paint(
                ink.chrome.separator,
                ink.chrome.separator_alpha * Chrome::CARD_EDGE,
            ))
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
    let notes =
        (!notes.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(Chrome::SPACE_TIGHT))
                .px(px(m.row_inset))
                .pt(px(if card.is_some() || bar.is_some() { Chrome::SPACE_INLINE } else { 0.0 }))
                .text_size(px(m.footnote))
                .children(notes.into_iter().map(|(text, tone)| {
                    div().text_color(view.tone(tone, cx)).child(text.to_owned())
                }))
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
                .text_color(view.secondary(cx))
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

    #[gpui::test]
    fn windows_settings_keeps_the_caption_controls_at_the_top_right(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let mut view = SettingsView::new(vec![], None);
            view.caption_buttons = true;
            view.show(
                Page {
                    key: "host".into(),
                    title: "An unusually long host name in the page title".repeat(4),
                    subtitle: "A saved remote host".into(),
                    back: true,
                    ..Page::default()
                },
                cx,
            );
            view
        });
        let width = px(WINDOWS_MIN_WIDTH);
        cx.simulate_resize(gpui::size(width, px(WINDOWS_MIN_HEIGHT)));
        cx.run_until_parked();
        let drag = cx.debug_bounds("settings-drag").unwrap();
        let page_drag = cx.debug_bounds("settings-page-drag").unwrap();
        let back = cx.debug_bounds("settings-back").unwrap();
        let minimize = cx.debug_bounds("caption-minimize").unwrap();
        let maximize = cx.debug_bounds("caption-maximize").unwrap();
        let close = cx.debug_bounds("caption-close").unwrap();
        assert!(drag.right() <= minimize.left());
        assert!(back.right() <= page_drag.left());
        assert!(page_drag.size.width >= px(Chrome::WINDOWS_DRAG_WIDTH));
        assert!(page_drag.right() <= minimize.left());
        assert_eq!(page_drag.top(), drag.top());
        assert_eq!(minimize.right(), maximize.left());
        assert_eq!(maximize.right(), close.left());
        assert_eq!(close.right(), width);
        assert_eq!(close.top(), drag.top());
    }

    #[gpui::test]
    fn the_compact_windows_settings_sidebar_keeps_the_selected_section_in_view(
        cx: &mut TestAppContext,
    ) {
        let window = cx.add_window(|_, cx| {
            let sections = (0..10)
                .map(|index| SectionRow {
                    title: format!("Settings section {index}"),
                    icon: Icon::General,
                    tint: 0x8E8E93,
                    hidden: false,
                })
                .collect();
            let mut view = SettingsView::new(sections, None);
            view.caption_buttons = true;
            cx.subscribe(&cx.entity(), |view: &mut SettingsView, _, event, cx| {
                if let SettingsEvent::Section(index) = event {
                    view.selected = *index;
                    cx.notify();
                }
            })
            .detach();
            view
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(WIDTH), px(HEIGHT)));
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("settings-navigation").unwrap().size.width, px(SIDEBAR));
        cx.simulate_keystrokes("end");
        cx.run_until_parked();
        cx.simulate_resize(gpui::size(px(WINDOWS_MIN_WIDTH), px(WINDOWS_MIN_HEIGHT)));
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("settings-navigation").unwrap().size.width, px(SIDEBAR_COMPACT));
        let viewport = cx.debug_bounds("settings-sections").unwrap();
        let last = cx.debug_bounds("settings-section-9").unwrap();
        assert!(last.top() >= viewport.top() && last.bottom() <= viewport.bottom());
        cx.simulate_keystrokes("home");
        cx.run_until_parked();
        let first = cx.debug_bounds("settings-section-0").unwrap();
        assert!(first.top() >= viewport.top() && first.bottom() <= viewport.bottom());
    }

    #[cfg(windows)]
    #[gpui::test]
    fn tab_reveals_an_offscreen_picker_and_anchors_it_to_the_drawn_button(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], None);
            view.caption_buttons = true;
            let mut rows =
                vec![Row::Value { label: "Setting".into(), value: "Default".into() }; 14];
            rows.push(Row::Picker {
                id: "theme".into(),
                label: "Theme".into(),
                value: "Frosted Glass".into(),
            });
            view.show(
                Page {
                    key: "appearance".into(),
                    title: "Appearance".into(),
                    groups: vec![Group { header: None, rows }],
                    ..Page::default()
                },
                cx,
            );
            view
        });
        let view = window.root(cx).unwrap();
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&view, move |_, event: &SettingsEvent, _| {
                events.borrow_mut().push(event.clone());
            })
            .detach();
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(WINDOWS_MIN_WIDTH), px(WINDOWS_MIN_HEIGHT)));
        cx.run_until_parked();
        assert!(view.update(&mut cx, |view, _| view.picker_anchor("theme")).is_none());
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();

        let button = cx.debug_bounds("picker-theme").unwrap();
        assert_eq!(view.update(&mut cx, |view, _| view.picker_anchor("theme")), Some(button));
        cx.simulate_keystrokes("space");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        assert_eq!(
            *events.borrow(),
            [SettingsEvent::Picker("theme".into()), SettingsEvent::Picker("theme".into())]
        );
    }

    #[cfg(windows)]
    #[gpui::test]
    fn tab_keeps_form_controls_visible_without_scrolling_to_the_fixed_footer(
        cx: &mut TestAppContext,
    ) {
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], None);
            view.caption_buttons = true;
            let toggle = |id: &str| Row::Toggle {
                id: id.into(),
                label: id.into(),
                symbol: None,
                on: false,
                help: None,
            };
            let spacer = vec![Row::Value { label: "Setting".into(), value: "Default".into() }; 10];
            let mut rows = vec![toggle("on-top")];
            rows.extend(spacer.clone());
            rows.push(Row::Field {
                id: "host".into(),
                label: "Host".into(),
                value: String::new(),
                placeholder: "Hostname".into(),
                secure: false,
            });
            rows.extend(spacer);
            rows.push(Row::Percentage {
                id: "opacity".into(),
                label: "Background Opacity".into(),
                value: 80,
                min: 50,
                max: 100,
            });
            view.show(
                Page {
                    key: "focus-form".into(),
                    title: "Focus".into(),
                    groups: vec![Group { header: None, rows }],
                    buttons: vec![cordis_ui::Footer {
                        id: "save".into(),
                        title: "Save".into(),
                        default: true,
                        enabled: true,
                    }],
                    ..Page::default()
                },
                cx,
            );
            view
        });
        let view = window.root(cx).unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(WINDOWS_MIN_WIDTH), px(WINDOWS_MIN_HEIGHT)));
        for scale in [1.0, 1.5, 2.0] {
            cx.update(|window, cx| {
                window.set_scale_factor(scale);
                let focus = view.update(cx, |view, cx| view.sidebar_focus(cx));
                window.focus(&focus, cx);
            });
            cx.run_until_parked();

            let assert_focus = |cx: &mut VisualTestContext, key| {
                cx.update(|window, cx| {
                    let view = view.read(cx);
                    let focus = if key == "host" {
                        view.fields[key].0.read(cx).focus_handle()
                    } else {
                        &view.focus[key]
                    };
                    assert!(focus.is_focused(window), "{key} at {scale} scale");
                    let positions = view.form_bounds.borrow();
                    let bounds = positions.get(&gpui::ElementId::from(focus));
                    if key == "footer-save" {
                        assert!(bounds.is_none());
                    } else {
                        let bounds = bounds.unwrap();
                        let viewport = view.form_scroll.bounds();
                        assert!(
                            bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
                            "{key} at {scale} scale: {bounds:?} in {viewport:?}"
                        );
                    }
                    view.form_scroll.offset()
                })
            };
            for key in ["toggle-on-top", "host", "slider-opacity"] {
                cx.simulate_keystrokes("tab");
                cx.run_until_parked();
                assert_focus(&mut cx, key);
            }
            let offset = assert_focus(&mut cx, "slider-opacity");
            cx.simulate_keystrokes("tab");
            cx.run_until_parked();
            assert_eq!(assert_focus(&mut cx, "footer-save"), offset);
            for key in ["slider-opacity", "host", "toggle-on-top"] {
                cx.simulate_keystrokes("shift-tab");
                cx.run_until_parked();
                assert_focus(&mut cx, key);
            }
        }
    }

    /// The host clears a password when Key is chosen; the field that comes
    /// back with Password must say what the host now holds, not what it showed.
    #[gpui::test]
    fn a_field_that_left_the_page_starts_again_from_its_row(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], None);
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
            let mut view = SettingsView::new(sections, None);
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
            let mut view = SettingsView::new(vec![], None);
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
            let mut view = SettingsView::new(vec![], None);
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

    #[gpui::test]
    fn a_percentage_slider_commits_after_drag_and_accepts_keyboard_input(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton, point, size};

        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], None);
            view.caption_buttons = true;
            view.show(
                Page {
                    key: "appearance".into(),
                    groups: vec![Group {
                        header: None,
                        rows: vec![Row::Percentage {
                            id: "opacity".into(),
                            label: "Background Opacity".into(),
                            value: 60,
                            min: 50,
                            max: 100,
                        }],
                    }],
                    ..Page::default()
                },
                cx,
            );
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
        cx.simulate_resize(size(px(WINDOWS_MIN_WIDTH), px(WINDOWS_MIN_HEIGHT)));
        cx.run_until_parked();
        let slider = cx.debug_bounds("slider-opacity").unwrap();
        assert!(slider.left() >= px(0.0) && slider.right() <= px(MIN_WIDTH));
        assert!(slider.size.width >= px(100.0));
        let none = Modifiers::none();
        let preview = |value| SettingsEvent::PreviewPercentage("opacity".into(), value);
        let commit = |value| SettingsEvent::SetPercentage("opacity".into(), value);
        let outside = slider.center() + point(slider.size.width, px(0.));
        cx.simulate_mouse_down(slider.center(), MouseButton::Left, none);
        cx.simulate_mouse_move(outside, Some(MouseButton::Left), none);
        cx.run_until_parked();
        assert_eq!(*events.borrow(), [preview(Some(75)), preview(Some(100))]);
        cx.simulate_mouse_up(outside, MouseButton::Left, none);
        cx.run_until_parked();
        assert_eq!(events.borrow().last(), Some(&commit(100)));
        events.borrow_mut().clear();

        cx.simulate_keystrokes("right home");
        cx.run_until_parked();
        assert_eq!(*events.borrow(), [commit(61), commit(50)]);
        events.borrow_mut().clear();

        cx.simulate_mouse_down(slider.center(), MouseButton::Left, none);
        cx.simulate_keystrokes("escape");
        cx.simulate_mouse_up(slider.center(), MouseButton::Left, none);
        cx.run_until_parked();
        assert_eq!(*events.borrow(), [preview(Some(75)), preview(None)]);
        events.borrow_mut().clear();

        cx.simulate_mouse_down(slider.center(), MouseButton::Left, none);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.show(Page { key: "general".into(), ..Page::default() }, cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(*events.borrow(), [preview(Some(75)), preview(None)]);
    }

    /// On a phone, a page inside a section gives way by sliding: deeper is
    /// a push, Back a pop, and the page going keeps what was typed in it
    /// while it is still on screen.
    #[gpui::test]
    fn phone_groups_preserve_section_ids_and_hide_unavailable_sections(cx: &mut TestAppContext) {
        let sections = [Icon::Appearance, Icon::KeyBindings, Icon::Identities]
            .into_iter()
            .map(|icon| SectionRow {
                icon,
                title: format!("{icon:?}"),
                tint: 0,
                hidden: icon == Icon::KeyBindings,
            })
            .collect();
        let (view, cx) = cx.add_window_view(|_, _| {
            let mut view = SettingsView::new(sections, None);
            view.phone = Some(PhoneSettings { pushed: false, motion: false, sheet: false });
            view
        });
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &SettingsEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach()
        });
        cx.simulate_resize(gpui::size(px(402.), px(874.)));
        cx.run_until_parked();
        let identity = cx.debug_bounds("phone-section-2").unwrap();
        assert!(identity.bottom() < cx.debug_bounds("phone-section-0").unwrap().top());
        assert!(cx.debug_bounds("phone-section-1").is_none());
        cx.simulate_click(identity.center(), gpui::Modifiers::none());
        assert_eq!(*events.borrow(), [SettingsEvent::Section(2)]);
    }

    #[gpui::test]
    fn a_page_inside_a_section_slides_and_keeps_its_fields(cx: &mut TestAppContext) {
        let section = Page { key: "Identities".into(), back: false, ..Page::default() };
        let host = Page { back: true, ..password_page(false, "typed") };
        let window = cx.add_window(|_, cx| {
            let mut view = SettingsView::new(vec![], None);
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
            let mut view = SettingsView::new(vec![], None);
            view.phone = Some(PhoneSettings { pushed: true, motion: false, sheet: false });
            view.show(Page { key: "a".into(), ..Page::default() }, cx);
            view.show(Page { key: "b".into(), back: true, ..Page::default() }, cx);
            view
        });
        let view = window.root(cx).unwrap();
        assert!(view.update(cx, |view, _| view.leaving.is_none()));
    }
}
