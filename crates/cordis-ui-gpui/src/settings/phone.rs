//! Settings on a phone, as the phone app's Settings was: one screen at a
//! time. Sections form an inset grouped list under a centered title, with
//! a back button to dismiss Settings; a section's page is pushed over it, under a
//! bar with the way back. The page is the same groups and rows the window
//! shows, sent as the same [`SettingsEvent`]s.

use cordis_ui::SettingsEvent;
use cordis_ui::{Chrome, Icon};
use gpui::{AnyElement, Context, FontWeight, IntoElement, Role, Window, div, prelude::*, px};
use std::collections::HashMap;
use std::time::Instant;

use cordis_ui::phone::{Depth, Touch};

use super::{SettingsView, group};
use crate::field::TextField;
use crate::icons::{Style, icon, symbol_or};
use crate::paint::{SYSTEM_FONT, paint};

/// A page's heading: UIKit's Title 2.
const TITLE_2: f32 = 22.0;

/// The list's title.
const TITLE: &str = "Settings";

/// Which of a phone's two screens Settings shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhoneSettings {
    /// The page is pushed over the list.
    pub pushed: bool,
    /// Whether a page slides in and out. The host sets it from the system,
    /// off where Reduce Motion is on; unset, pages change in place.
    pub motion: bool,
    /// Shown as a page sheet, its top under the status bar rather than at
    /// the screen's edge: the window's safe area still names the status bar,
    /// which this does not reach, so its top is not inset.
    pub sheet: bool,
}

impl PhoneSettings {
    /// Opened at a page rather than at the list: Add Host, Manage Hosts.
    pub fn at_page(motion: bool) -> Self {
        Self { pushed: true, motion, sheet: false }
    }
}

/// Pushes the page over the list, or pops back to it, sliding as a stack
/// does when there is motion.
fn push(view: &mut SettingsView, pushed: bool) {
    let Some(phone) = &mut view.phone else { return };
    if phone.pushed == pushed {
        return;
    }
    if phone.motion {
        view.stack.set_off(depth_of(phone.pushed), Instant::now());
    }
    phone.pushed = pushed;
}

/// A page inside a section that another replaced, kept while it slides:
/// on under the new one for a push, away off the new one for a pop.
pub(super) struct Leaving {
    page: cordis_ui::Page,
    /// The new page went deeper.
    forward: bool,
    fields: HashMap<String, (gpui::Entity<TextField>, gpui::Subscription)>,
    focus: HashMap<String, gpui::FocusHandle>,
}

#[cfg(all(test, feature = "test-support"))]
impl Leaving {
    pub(super) fn page_key(&self) -> String {
        self.page.key.clone()
    }

    pub(super) fn forward(&self) -> bool {
        self.forward
    }

    pub(super) fn field_text(&self, id: &str, cx: &gpui::App) -> Option<String> {
        self.fields.get(id).map(|(field, _)| field.read(cx).text().to_owned())
    }
}

/// `next` replaces the page shown. Within a section on a phone that moves
/// — deeper, or back — the page shown stays to slide; otherwise its fields
/// are let go with it.
pub(super) fn leave(
    view: &mut SettingsView,
    next: &cordis_ui::Page,
    fields: HashMap<String, (gpui::Entity<TextField>, gpui::Subscription)>,
    focus: HashMap<String, gpui::FocusHandle>,
) {
    view.leaving = None;
    let Some(phone) = view.phone else { return };
    let now = Instant::now();
    let shown = &view.page;
    let within = shown.back || next.back;
    if !phone.motion || !phone.pushed || !within || view.stack.moving(depth_of(true), now) {
        return;
    }
    // Into or out of a section's own page says which way; between two
    // pages inside it, whether Back was asked for does.
    let forward = if shown.back == next.back { !view.backing } else { next.back };
    view.within = crate::motion::Stack::default();
    view.within.set_off(Depth(0.0), now);
    view.leaving = Some(Leaving { page: shown.clone(), forward, fields, focus });
}

/// Where a stack showing the page, or the list, rests.
fn depth_of(pushed: bool) -> Depth {
    Depth(if pushed { 1.0 } else { 0.0 })
}

pub(super) fn render(
    view: &mut SettingsView,
    phone: PhoneSettings,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> gpui::Div {
    let ink = view.ink(cx);
    let edges = window.insets().effective();
    let top = if phone.sheet { 0.0 } else { f32::from(edges.top) };
    let insets = [top, f32::from(edges.right), f32::from(edges.bottom), f32::from(edges.left)];
    let width = f32::from(window.viewport_size().width);
    let now = Instant::now();
    view.stack.frame(now);
    let to = depth_of(phone.pushed);
    let depth = view.stack.depth(to, now);
    if view.stack.moving(to, now) {
        window.request_animation_frame();
    }
    // Both while the page slides: the list under it, moved aside and
    // darkened, cut off where the page begins.
    let under = (depth.value() < 1.0).then(|| {
        let list = list(view, insets, cx);
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(depth.top(width)))
            .overflow_hidden()
            .child(screen(list, ink.window).left(px(depth.under(width))).w(px(width)))
            .when(depth.dim() > 0.0, |clip| {
                clip.child(div().absolute().size_full().bg(gpui::black().opacity(depth.dim())))
            })
    });
    let over = (depth.value() > 0.0).then(|| pages(view, insets, width, depth, window, cx));
    div()
        .size_full()
        .relative()
        .font_family(SYSTEM_FONT)
        .text_color(paint(ink.chrome.text, ink.chrome.text_alpha))
        .bg(paint(ink.window, 1.0))
        .children(under)
        .children(over)
}

/// One of Settings' two screens, laid out over the whole window.
fn screen(content: gpui::Div, fill: u32) -> gpui::Div {
    div().absolute().top_0().bottom_0().flex().flex_col().bg(paint(fill, 1.0)).child(content)
}

/// Group visible sections without changing their host-side indices.
fn list(view: &mut SettingsView, insets: [f32; 4], cx: &mut Context<SettingsView>) -> gpui::Div {
    let ink = view.ink(cx);
    let [top, right, _, left] = insets;
    let done = back_button("settings-done", "Back", view, cx, |_, cx| {
        cx.emit(SettingsEvent::Close);
    });
    let cards = ["Library", "Terminal", "Extensions"]
        .into_iter()
        .enumerate()
        .filter_map(|(category, name)| {
            let rows: Vec<AnyElement> = view
                .sections
                .iter()
                .enumerate()
                .filter(|(_, section)| {
                    !section.hidden
                        && category
                            == match section.icon {
                                Icon::Identities | Icon::Security | Icon::Network => 0,
                                Icon::Files | Icon::Extensions => 2,
                                _ => 1,
                            }
                })
                .enumerate()
                .map(|(at, (index, section))| {
                    let badge = div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(Touch::HOST_TILE))
                        .child(icon(
                            view.symbols.as_deref(),
                            section.icon,
                            Style::Row,
                            ink.chrome.accent,
                            1.0,
                        ));
                    let chevron = symbol_or(
                        view.symbols.as_deref(),
                        "chevron.right",
                        Some(Icon::ChevronRight),
                        Style::Key,
                        ink.chrome.subtle,
                        0.5,
                    );
                    let separator = (at > 0).then(|| {
                        div()
                            .absolute()
                            .top(px(0.0))
                            .left(px(Touch::MARGIN + Touch::HOST_TILE + Touch::ROW_GAP))
                            .right(px(0.0))
                            .h(px(Touch::SEPARATOR))
                            .bg(paint(
                                ink.chrome.separator,
                                ink.chrome.separator_alpha * Touch::SEPARATOR_STRENGTH,
                            ))
                    });
                    div()
                        .id(("phone-section", index))
                        .debug_selector(move || format!("phone-section-{index}"))
                        .role(Role::Button)
                        .aria_label(section.title.clone())
                        .relative()
                        .flex_none()
                        .h(px(68.0))
                        .px(px(Touch::MARGIN))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(Touch::ROW_GAP))
                        .active(|style| style.bg(paint(ink.chrome.text, Touch::PRESSED)))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            push(view, true);
                            cx.emit(SettingsEvent::Section(index));
                        }))
                        .children(separator)
                        .child(badge)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(Touch::BODY))
                                .child(section.title.clone()),
                        )
                        .child(chevron)
                        .into_any_element()
                })
                .collect();
            if rows.is_empty() {
                return None;
            }
            let card = div()
                .flex_none()
                .rounded(px(Touch::CARD_RADIUS))
                .overflow_hidden()
                .bg(paint(ink.group, 1.0))
                .flex()
                .flex_col()
                .children(rows);
            Some(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .mb(px(28.0))
                    .child(
                        div()
                            .px(px(Touch::MARGIN))
                            .mb(px(10.0))
                            .text_size(px(15.0))
                            .text_color(paint(ink.chrome.subtle, ink.chrome.subtle_alpha))
                            .child(name),
                    )
                    .child(card),
            )
        })
        .collect::<Vec<_>>();
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(bar(
            top,
            right,
            left,
            vec![done.into_any_element()],
            Some(TITLE.to_owned()),
            Vec::new(),
        ))
        .child(
            div()
                .id("phone-sections")
                .flex_1()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .pt(px(Touch::MARGIN + 4.0))
                .pl(px(left + Touch::MARGIN))
                .pr(px(right + Touch::MARGIN))
                .pb(px(Touch::MARGIN))
                .children(cards),
        )
        .child(footer(view, insets, cx))
}

/// Under the list, as the phone app's Settings ends: the app's mark, its
/// name and this build.
fn footer(view: &SettingsView, insets: [f32; 4], cx: &gpui::App) -> gpui::Div {
    let ink = view.ink(cx);
    let [_, right, bottom, left] = insets;
    div()
        .flex_none()
        .border_t_1()
        .border_color(paint(ink.chrome.separator, ink.chrome.separator_alpha))
        .bg(paint(ink.group, 1.0))
        .pl(px(left + Touch::MARGIN))
        .pr(px(right + Touch::MARGIN))
        .pt(px(Touch::FOOTER_INSET))
        .pb(px(bottom.max(Touch::FOOTER_INSET)))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_GROUP))
        .children(
            view.app_icon
                .clone()
                .map(|image| gpui::img(image).flex_none().size(px(Touch::FOOTER_ICON))),
        )
        .child(
            div()
                .text_size(px(Touch::CAPTION - 1.0))
                .font_weight(FontWeight::MEDIUM)
                .child("Cordis"),
        )
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(Touch::CAPTION - 2.0))
                .text_color(paint(ink.chrome.subtle, ink.chrome.subtle_alpha * Touch::QUIET))
                .child(format!("v{}", view.version)),
        )
}

/// The section's page where the stack has it — and, while one page inside
/// it gives way to another, both: the one under moved aside and darkened,
/// the one over it sliding.
fn pages(
    view: &mut SettingsView,
    insets: [f32; 4],
    width: f32,
    depth: Depth,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> gpui::Div {
    let fill = view.ink(cx).window;
    let now = Instant::now();
    view.within.frame(now);
    let slide = view.within.depth(Depth(1.0), now);
    if view.within.moving(Depth(1.0), now) {
        window.request_animation_frame();
    } else {
        view.leaving = None;
    }
    let shown = view.page.clone();
    let Some(mut leaving) = view.leaving.take() else {
        return screen(page(view, shown, insets, cx), fill).left(px(depth.top(width))).w(px(width));
    };
    let current = page(view, shown, insets, cx);
    // The leaving page draws with its own fields, then gives them back.
    std::mem::swap(&mut view.fields, &mut leaving.fields);
    std::mem::swap(&mut view.focus, &mut leaving.focus);
    let gone = page(view, leaving.page.clone(), insets, cx);
    std::mem::swap(&mut view.fields, &mut leaving.fields);
    std::mem::swap(&mut view.focus, &mut leaving.focus);
    // Its own ids, apart from the arriving page's, and no touch.
    let gone = div()
        .size_full()
        .flex()
        .flex_col()
        .child(div().id("settings-leaving").size_full().flex().flex_col().child(gone))
        .child(div().absolute().size_full().occlude());
    let (under, over, slide) = if leaving.forward {
        (gone, current, slide)
    } else {
        (current, gone, Depth(1.0 - slide.value()))
    };
    view.leaving = Some(leaving);
    let under = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w(px(slide.top(width)))
        .overflow_hidden()
        .child(screen(under, fill).left(px(slide.under(width))).w(px(width)))
        .when(slide.dim() > 0.0, |clip| {
            clip.child(div().absolute().size_full().bg(gpui::black().opacity(slide.dim())))
        });
    let over = screen(over, fill).left(px(slide.top(width))).w(px(width));
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(depth.top(width)))
        .w(px(width))
        .child(under)
        .child(over)
}

/// A section's page, pushed over the list: back, its title, its groups.
/// A form's buttons are the bar's, as a sheet's are: the one that answers
/// trailing and bold, the other where the way back was.
fn page(
    view: &mut SettingsView,
    page: cordis_ui::Page,
    insets: [f32; 4],
    cx: &mut Context<SettingsView>,
) -> gpui::Div {
    let [top, right, bottom, left] = insets;
    let confirm = page.buttons.iter().find(|button| button.default).cloned();
    let dismiss = (confirm.is_some() && page.buttons.len() == 2)
        .then(|| page.buttons.iter().find(|button| !button.default).cloned())
        .flatten();
    let leading = match &dismiss {
        Some(button) => footer_text(view, button, false, cx),
        None => {
            // A page pushed inside a section goes back within it; a
            // section's own page goes back to the list.
            let label = if page.back { "Back" } else { TITLE };
            bar_back(view, label, page.back, cx).into_any_element()
        }
    };
    let trailing: Vec<AnyElement> =
        confirm.iter().map(|button| footer_text(view, button, true, cx)).collect();
    let groups: Vec<AnyElement> = page
        .groups
        .iter()
        .enumerate()
        .map(|(index, shown)| group(view, index, shown, cx))
        .collect();
    let rest: Vec<AnyElement> = page
        .buttons
        .iter()
        .filter(|button| {
            Some(&button.id) != confirm.as_ref().map(|b| &b.id)
                && Some(&button.id) != dismiss.as_ref().map(|b| &b.id)
        })
        .map(|button| super::footer_button(view, button, cx))
        .collect();
    let footer = (!rest.is_empty()).then(|| {
        div()
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(Chrome::SPACE_GROUP))
            .py(px(Chrome::SPACE_INSET))
            .children(rest)
    });
    // A section's own page opens on its name and what it is for, as the
    // list's large title does; the bar's title is the inline one.
    let m = view.metrics();
    let secondary = view.secondary(cx);
    let heading = (!page.back).then(|| {
        div()
            .flex_none()
            .px(px(Touch::MARGIN / 2.0))
            .pt(px(Chrome::SPACE_GROUP))
            .pb(px(Chrome::SPACE_SMALL))
            .flex()
            .flex_col()
            .gap(px(Chrome::SPACE_TIGHT))
            .child(
                div()
                    .text_size(px(TITLE_2))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(page.title.clone()),
            )
            .children((!page.subtitle.is_empty()).then(|| {
                div().text_size(px(m.footnote)).text_color(secondary).child(page.subtitle.clone())
            }))
    });
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(bar(top, right, left, vec![leading], Some(page.title.clone()), trailing))
        .child(
            div()
                .id("phone-page")
                .flex_1()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .pl(px(left + Touch::MARGIN / 2.0))
                .pr(px(right + Touch::MARGIN / 2.0))
                .pt(px(Touch::MARGIN))
                .pb(px(bottom + Touch::MARGIN))
                .children(heading)
                .children(groups)
                .children(footer),
        )
}

/// A form's button as a bar's: its title in the accent, the answer bold,
/// dimmed while it cannot be pressed.
fn footer_text(
    view: &SettingsView,
    button: &cordis_ui::Footer,
    bold: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink(cx);
    let id = button.id.clone();
    let enabled = button.enabled;
    div()
        .id(gpui::ElementId::Name(format!("settings-bar-{}", button.id).into()))
        .role(Role::Button)
        .aria_label(button.title.clone())
        .flex()
        .items_center()
        .min_w(px(Touch::TARGET))
        .h(px(Touch::TARGET))
        .px(px(Touch::BAR_INSET))
        .text_size(px(Touch::BODY))
        .font_weight(if bold { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
        .text_color(if enabled {
            paint(ink.chrome.accent, 1.0)
        } else {
            paint(ink.chrome.subtle, ink.chrome.subtle_alpha * Touch::QUIET)
        })
        .on_click(cx.listener(move |_, _, _, cx| {
            if enabled {
                cx.emit(SettingsEvent::Button(id.clone()));
            }
        }))
        .child(button.title.clone())
        .into_any_element()
}

/// A bar under the status bar: what leads, a centred title, what trails.
fn bar(
    top: f32,
    right: f32,
    left: f32,
    leading: Vec<AnyElement>,
    title: Option<String>,
    trailing: Vec<AnyElement>,
) -> gpui::Div {
    let title = title.map(|title| {
        div()
            .absolute()
            .left(px(left + Touch::TARGET * 2.0))
            .right(px(right + Touch::TARGET * 2.0))
            .top(px(top))
            .h(px(Touch::NAV_BAR))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .truncate()
                    .text_size(px(Touch::TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
    });
    div().relative().flex_none().h(px(top + Touch::NAV_BAR)).children(title).child(
        div()
            .absolute()
            .left(px(left + 8.0))
            .right(px(right + 8.0))
            .top(px(top))
            .h(px(Touch::NAV_BAR))
            .flex()
            .flex_row()
            .items_center()
            .children(leading)
            .child(div().flex_1())
            .children(trailing),
    )
}

/// The way back: to the list, or within the section.
fn bar_back(
    view: &SettingsView,
    label: &'static str,
    within: bool,
    cx: &mut Context<SettingsView>,
) -> gpui::Stateful<gpui::Div> {
    back_button("settings-back", label, view, cx, move |view, cx| {
        if within {
            view.backing = true;
            cx.emit(SettingsEvent::Back);
        } else {
            push(view, false);
            cx.notify();
        }
    })
}

/// The same circular button dismisses the root or pops a page.
fn back_button(
    id: &'static str,
    label: &'static str,
    view: &SettingsView,
    cx: &mut Context<SettingsView>,
    press: impl Fn(&mut SettingsView, &mut Context<SettingsView>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let ink = view.ink(cx);
    div()
        .id(id)
        .debug_selector(move || id.into())
        .justify_center()
        .rounded_full()
        .bg(paint(ink.group, 0.9))
        .shadow_sm()
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .flex_row()
        .items_center()
        .min_w(px(Touch::TARGET))
        .h(px(Touch::TARGET))
        .px(px(Touch::BAR_INSET))
        .on_click(cx.listener(move |view, _, _, cx| press(view, cx)))
        .child(symbol_or(
            view.symbols.as_deref(),
            "chevron.left",
            Some(Icon::ChevronLeft),
            Style::Bar,
            ink.chrome.text,
            1.0,
        ))
}
