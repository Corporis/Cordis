//! The host list: the phone's first screen (`Sidebar` on a phone). A large
//! title, a search field that stays, then every host as an inset grouped
//! list under its header — a globe, the name over the address. A
//! press opens the host as the window's picker does; a swipe shows
//! Identity…, and pressing and holding shows what can be done with it.

use std::time::Instant;

use cordis_ui::phone::{Phone, Touch};
use cordis_ui::{Chrome, Icon, Rect};
use gpui::{
    Bounds, ClickEvent, Context, FontWeight, IntoElement, LongPressEvent, Pixels, ScrollEvent,
    ScrollSource, TouchPhase, Window, canvas, div, prelude::*, px,
};

use super::super::host_picker::matching;
use super::{ChromeEvent, ChromeView, Menu, bar_button, glyph, glyph_in, nav_bar, row};
use crate::editing::{Op, Toward};
use crate::field::{FieldEvent, FormStyle, Prompt, TextField};
use crate::icons::{Style, spinner};
use crate::paint::{at, paint};
use crate::view::HostAction;

/// The list's title, as the phone app named the screen.
const TITLE: &str = "Hosts";
/// What the search field asks for while empty.
const PROMPT: &str = "Search hosts";
/// How far a swipe slides the row to show its action: one button.
const SWIPE: f32 = 74.0;
/// A pan is the row's, not the list's, once it has gone this far across
/// and further across than down.
const SWIPE_FROM: f32 = 8.0;

/// Keep Settings, plugin lamps and manual Sync available above the list.
pub(super) fn bar(
    view: &ChromeView,
    rect: Rect,
    phone: Phone,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.ink(cx);
    let settings = bar_button(view, "phone-settings", "Settings", cx, |this, cx| {
        this.choose(ChromeEvent::Settings, cx);
    })
    .child(glyph(view, "gearshape", Some(Icon::Settings), "⚙", ink.text, 1.0));
    let sync = if view.phone.syncing {
        bar_button(view, "phone-sync", "Syncing", cx, |_, _| {}).child(spinner(ink.accent, 1.0))
    } else {
        bar_button(view, "phone-sync", "Sync", cx, |this, cx| this.choose(ChromeEvent::Sync, cx))
            .child(glyph(
                view,
                "arrow.triangle.2.circlepath",
                Some(Icon::Reconnect),
                "⟳",
                ink.accent,
                1.0,
            ))
    };
    nav_bar(view, rect, phone, ink.surface, false, cx).child(
        row(phone)
            .child(settings)
            .children(super::lamps(view, cx))
            .child(div().flex_1())
            .child(sync),
    )
}

/// Scroll both groups above the fixed search and add controls.
pub(super) fn list(
    view: &mut ChromeView,
    rect: Rect,
    window: &Window,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.ink(cx);
    let insets = view.phone().map(|phone| phone.insets).unwrap_or_default();
    let title = div()
        .flex_none()
        .h(px(Touch::LARGE_TITLE))
        .flex()
        .items_end()
        .pb(px(Chrome::SPACE_TIGHT))
        .text_size(px(Touch::LARGE))
        .font_weight(FontWeight::BOLD)
        .child(TITLE);
    let mut dock = cordis_ui::phone::host_dock(rect, insets);
    dock.y -= rect.y;
    let add = bar_button(view, "phone-add-host", "Add Host", cx, |this, cx| {
        this.choose(ChromeEvent::AddHost, cx);
    })
    .size(px(dock.height))
    .bg(paint(ink.accent, 1.0))
    .child(glyph(view, "plus", Some(Icon::Plus), "+", 0xFFFFFF, 1.0));
    let controls = at(dock)
        .flex()
        .items_center()
        .gap(px(Touch::SEARCH_GAP))
        .child(search(view, window, cx).flex_1().min_w_0())
        .child(add);
    let query = view.phone.query.trim().to_lowercase();
    let mut terminals = Vec::new();
    for group in &view.phone.groups {
        for choice in &group.terminals {
            if !query.is_empty()
                && !group.host.to_lowercase().contains(&query)
                && !choice.title.to_lowercase().contains(&query)
            {
                continue;
            }
            if !terminals.is_empty() {
                terminals.push(
                    div()
                        .flex_none()
                        .ml(px(Touch::MARGIN + Touch::HOST_TILE + Touch::ROW_GAP))
                        .mr(px(Touch::MARGIN))
                        .h(px(Touch::SEPARATOR))
                        .bg(paint(ink.separator, ink.separator_alpha))
                        .into_any_element(),
                );
            }
            terminals.push(super::terminal_row(view, choice, Some(&group.host), cx));
        }
    }
    let shown = matching(&view.hosts, &view.phone.query);
    let rows: Vec<gpui::AnyElement> = shown
        .iter()
        .enumerate()
        .map(|(at, index)| host_row(view, *index, at, at + 1 == shown.len(), cx).into_any_element())
        .collect();
    let section = |name: &'static str, rows: Vec<gpui::AnyElement>| {
        (!rows.is_empty()).then(|| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .mt(px(18.0))
                .child(
                    div()
                        .mb(px(10.0))
                        .px(px(Touch::MARGIN))
                        .text_size(px(15.0))
                        .text_color(paint(ink.subtle, ink.subtle_alpha))
                        .child(name),
                )
                .child(
                    div()
                        .rounded(px(Touch::CARD_RADIUS))
                        .overflow_hidden()
                        .bg(paint(view.phone.colors.cell, 1.0))
                        .flex()
                        .flex_col()
                        .children(rows),
                )
        })
    };
    let open = section("Open Terminals", terminals);
    let saved = section("Saved Hosts", rows);
    // Nothing to list — no hosts, or none that match: the rack alone, a
    // quiet mark with no words.
    let empty = (shown.is_empty() && open.is_none()).then(|| {
        div().flex_1().flex().items_center().justify_center().child(glyph_in(
            view,
            "server.rack",
            Some(Icon::Network),
            "",
            Style::Tile,
            ink.subtle,
            ink.subtle_alpha,
        ))
    });
    at(rect)
        .bg(paint(ink.surface, 1.0))
        .child(
            div()
                .id("phone-hosts")
                .w_full()
                .h(px((dock.y - 10.0).max(0.0)))
                .overflow_y_scroll()
                // A drag through the list puts the keyboard away, as a
                // search bar's list does.
                .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                    if event.source == ScrollSource::Touch
                        && event.touch_phase == TouchPhase::Started
                    {
                        stop_searching(this, false, window, cx);
                    }
                }))
                .flex()
                .flex_col()
                .pl(px(insets.left + Touch::MARGIN))
                .pr(px(insets.right + Touch::MARGIN))
                .pb(px(Touch::MARGIN))
                .child(title)
                .children(open)
                .children(saved)
                .children(empty),
        )
        .child(controls)
}

/// Leaves the search field: the keyboard goes down, and with `clear` the
/// query goes too, as a search bar's Cancel does.
fn stop_searching(
    view: &mut ChromeView,
    clear: bool,
    window: &mut Window,
    cx: &mut Context<ChromeView>,
) {
    let Some((field, _)) = &view.phone.search else { return };
    let field = field.clone();
    if clear {
        field.update(cx, |field, cx| {
            field.apply(Op::SelectAll, cx);
            field.apply(Op::Delete(Toward::Left), cx);
        });
    }
    if field.read(cx).focus_handle().is_focused(window) {
        window.blur(cx);
        window.dismiss_virtual_keyboard();
    }
    cx.notify();
}

/// The search field under the title, as a navigation bar's drawer keeps it:
/// a clear button while it has text, and Cancel beside it while it is in use.
fn search(view: &mut ChromeView, window: &Window, cx: &mut Context<ChromeView>) -> gpui::Div {
    let ink = view.ink(cx);
    let colors = view.phone.colors;
    let field = match &view.phone.search {
        Some((field, _)) => field.clone(),
        None => {
            let style = FormStyle {
                placeholder: PROMPT.to_owned(),
                secure: false,
                prompt: Prompt::Subtle,
                leading: true,
            };
            let field = cx.new(|cx| TextField::form("", style, cx));
            let events = cx.subscribe(&field, |this, _, event: &FieldEvent, cx| {
                if let FieldEvent::Changed(text) | FieldEvent::Submit(text) = event {
                    this.phone.query = text.clone();
                    this.phone.swiped = None;
                    cx.notify();
                }
            });
            view.phone.search = Some((field.clone(), events));
            field
        }
    };
    let typed = !view.phone.query.is_empty();
    let searching = typed || field.read(cx).focus_handle().is_focused(window);
    let clear = typed.then(|| {
        div()
            .id("phone-search-clear")
            .debug_selector(|| "phone-search-clear".into())
            .flex_none()
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some((field, _)) = &this.phone.search {
                    field.clone().update(cx, |field, cx| {
                        field.apply(Op::SelectAll, cx);
                        field.apply(Op::Delete(Toward::Left), cx);
                    });
                }
            }))
            .child(glyph_in(
                view,
                "xmark.circle.fill",
                Some(Icon::Close),
                "×",
                Style::Key,
                colors.tertiary.0,
                colors.tertiary.1 * 2.0,
            ))
    });
    let pill = div()
        .debug_selector(|| "phone-search".into())
        .h(px(Touch::SEARCH))
        .px(px(Touch::SEARCH_INSET))
        .rounded(px(Touch::SEARCH_RADIUS))
        .bg(paint(colors.cell, 0.83))
        .shadow_md()
        .border_1()
        .border_color(gpui::white().opacity(if ink.is_dark() { 0.2 } else { 0.85 }))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
        .text_size(px(Touch::BODY))
        .child(glyph_in(
            view,
            "magnifyingglass",
            None,
            "⌕",
            Style::Key,
            colors.tertiary.0,
            colors.tertiary.1 * 2.0,
        ))
        .child(div().flex_1().min_w(px(0.0)).child(field.clone()))
        .children(clear);
    let now = Instant::now();
    let first = view.phone.cancel.is_none();
    let reveal = Reveal::toward(view.phone.cancel, searching, view.phone.motion && !first, now);
    view.phone.cancel = Some(reveal);
    let shown = reveal.at(now);
    if (shown - if searching { 1.0 } else { 0.0 }).abs() > f32::EPSILON {
        window.request_animation_frame();
    }
    // Its own width, so the field gives way by exactly as much.
    let label = "Cancel";
    let run = gpui::TextRun {
        len: label.len(),
        font: gpui::font(crate::paint::SYSTEM_FONT),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let width = f32::from(
        window.text_system().shape_line(label.into(), px(Touch::BODY), &[run], None).width,
    );
    let cancel = (shown > 0.0).then(|| {
        div()
            .id("phone-search-cancel")
            .debug_selector(|| "phone-search-cancel".into())
            .flex_none()
            .h(px(Touch::SEARCH))
            .flex()
            .items_center()
            .text_size(px(Touch::BODY))
            .text_color(paint(ink.accent, 1.0))
            .active(|style| style.opacity(Touch::DIMMED))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                stop_searching(this, true, window, cx);
            }))
            .child(label)
    });
    // Slid in from the trailing edge, riding the space the field gives up;
    // what has not arrived yet is cut off at the margin.
    let cancel = cancel.map(|cancel| {
        div()
            .flex_none()
            .w(px(shown * (width + CANCEL_GAP)))
            .overflow_hidden()
            .flex()
            .flex_row()
            .child(cancel.flex_none().ml(px(CANCEL_GAP)).whitespace_nowrap())
    });
    div().flex_none().flex().flex_row().items_center().child(pill.flex_1()).children(cancel)
}

/// One host: its globe, its name over its address. `at` is its
/// place among the rows shown.
fn host_row(
    view: &ChromeView,
    index: usize,
    at: usize,
    last: bool,
    cx: &mut Context<ChromeView>,
) -> gpui::Stateful<gpui::Div> {
    let ink = view.ink(cx);
    let colors = view.phone.colors;
    let host = &view.hosts[index];
    let (rack, words) = face(view, index, cx);
    // The separator starts where the text does, as UIKit insets it.
    let separator = (at > 0).then(|| {
        div()
            .absolute()
            .top(px(0.0))
            .left(px(Touch::MARGIN + Touch::HOST_TILE + Touch::ROW_GAP))
            .right(px(0.0))
            .h(px(Touch::SEPARATOR))
            .bg(paint(ink.separator, ink.separator_alpha))
    });
    // Under the finger the row follows it; let go, it settles open or shut.
    let rest = if view.phone.swiped == Some(index) { -SWIPE } else { 0.0 };
    let shift = match (view.phone.swiping, view.phone.settle) {
        (Some((at, x, _)), _) if at == index => finger(rest, x),
        (_, Some(settle)) if settle.index == index => settle.at(rest, Instant::now()),
        _ => rest,
    };
    let content = div()
        .absolute()
        .top(px(0.0))
        .bottom(px(0.0))
        .left(px(shift))
        .right(px(-shift))
        .px(px(Touch::MARGIN))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Touch::ROW_GAP))
        .child(rack)
        .child(words)
        .child(glyph_in(
            view,
            "chevron.right",
            Some(Icon::ChevronRight),
            "›",
            Style::Caption,
            colors.tertiary.0,
            colors.tertiary.1,
        ));
    let identity = (shift < 0.0).then(|| {
        div()
            .id(("phone-host-identity", index))
            .debug_selector(move || format!("phone-host-identity-{index}"))
            .role(gpui::Role::Button)
            .aria_label("Identity…")
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .right(px(0.0))
            .w(px(-shift))
            // The card's corners are its first and last rows' own.
            .when(at == 0, |button| button.rounded_tr(px(Touch::CARD_RADIUS)))
            .when(last, |button| button.rounded_br(px(Touch::CARD_RADIUS)))
            .bg(paint(ink.accent, 1.0))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.choose(ChromeEvent::HostAction(index, HostAction::Identity), cx);
            }))
            // The swipe that opened the row leaves momentum behind it, and a
            // touch that lands in it is never a tap: GPUI makes it the
            // fling's stop. Lifted without moving, it is still this press.
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                if pressed(this, index, event) {
                    cx.stop_propagation();
                    this.phone.swiping = None;
                    this.choose(ChromeEvent::HostAction(index, HostAction::Identity), cx);
                }
            }))
            // A swipe action with a symbol shows the symbol alone.
            .child(glyph_in(
                view,
                "person.badge.key",
                Some(Icon::Key),
                "",
                Style::Bar,
                0xFFFFFF,
                1.0,
            ))
    });
    let entity = cx.entity().downgrade();
    let held = canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            let entity = entity.clone();
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if !phase.bubble()
                    || event.phase != TouchPhase::Started
                    || !bounds.contains(&event.start_position)
                {
                    return;
                }
                window.prevent_default();
                let top = f32::from(bounds.origin.y);
                let _ = entity.update(cx, |this, cx| {
                    this.phone.swiped = None;
                    this.phone.swiping = None;
                    this.phone.menu = Some(Menu::Host(index, top));
                    cx.notify();
                });
            });
        },
    )
    .absolute()
    .size_full();
    div()
        .id(("phone-host", index))
        .debug_selector(move || format!("phone-host-{index}"))
        .role(gpui::Role::Button)
        .aria_label(host.name.clone())
        .relative()
        .flex_none()
        .h(px(Touch::HOST_ROW))
        .overflow_hidden()
        .active(move |style| style.bg(paint(colors.pressed, 1.0)))
        .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
            if swipe(this, index, event) {
                cx.stop_propagation();
            }
            cx.notify();
        }))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            if this.phone.shut_row() {
                cx.notify();
                return;
            }
            this.choose(ChromeEvent::PickHost(index), cx);
        }))
        .child(content)
        .children(identity)
        .children(separator)
        .child(held)
}

/// A host's rack in its tint, and its name over its address.
fn face(view: &ChromeView, index: usize, cx: &gpui::App) -> (gpui::Div, gpui::Div) {
    let ink = view.ink(cx);
    let host = &view.hosts[index];

    let rack = div()
        .flex_none()
        .w(px(Touch::HOST_TILE))
        .flex()
        .items_center()
        .justify_center()
        .child(glyph_in(view, "globe", Some(Icon::Network), "", Style::Row, ink.accent, 1.0));
    let words = div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(Chrome::HAIRLINE))
        .child(
            div()
                .truncate()
                .text_size(px(Touch::BODY))
                .font_weight(FontWeight::MEDIUM)
                .child(host.name.clone()),
        )
        .child(
            div()
                .truncate()
                .text_size(px(Touch::CAPTION + 1.0))
                .text_color(paint(ink.subtle, ink.subtle_alpha))
                .child(host.caption.clone()),
        );
    (rack, words)
}

/// The row pressed and held, lifted over the list while its menu is open.
pub(super) fn lifted(view: &ChromeView, index: usize, cx: &gpui::App) -> gpui::Div {
    let (rack, words) = face(view, index, cx);
    div()
        .h(px(Touch::HOST_ROW))
        .px(px(Touch::MARGIN))
        .rounded(px(Touch::CARD_RADIUS))
        .bg(paint(view.phone.colors.cell, 1.0))
        .shadow_lg()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Touch::ROW_GAP))
        .child(rack)
        .child(words)
}

/// A pan over host row `index`: the row follows it while it is across
/// rather than down, and opens once past half its action — a fling's
/// momentum only carries it further. A touch that catches the momentum and
/// lifts without moving is a tap: on an open row, it shuts it. `true`
/// while the pan is the row's, so the list does not scroll.
/// Where a row under the finger is drawn: `x` past where it rests, no
/// further open than half again its action, never the other way.
fn finger(rest: f32, x: f32) -> f32 {
    (rest + x).clamp(-SWIPE * 1.5, 0.0)
}

/// How long a row let go of takes to settle.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(300);

/// How long Cancel takes to slide in beside the search field, or out.
const REVEAL: std::time::Duration = std::time::Duration::from_millis(250);

/// Between the field and Cancel.
const CANCEL_GAP: f32 = 12.0;

/// How much of Cancel shows, heading in or out.
#[derive(Clone, Copy, Debug)]
pub(super) struct Reveal {
    shown: bool,
    from: f32,
    since: Instant,
}

impl Reveal {
    /// Heading for `shown` from wherever the last one was at `now`; with no
    /// `motion`, already there.
    fn toward(last: Option<Reveal>, shown: bool, motion: bool, now: Instant) -> Reveal {
        match last {
            Some(last) if last.shown == shown => last,
            _ => {
                let rest = if shown { 1.0 } else { 0.0 };
                let from = match last {
                    Some(last) if motion => last.at(now),
                    None if motion => 1.0 - rest,
                    _ => rest,
                };
                Reveal { shown, from, since: now }
            }
        }
    }

    fn at(self, now: Instant) -> f32 {
        let rest = if self.shown { 1.0 } else { 0.0 };
        let t = now.saturating_duration_since(self.since).as_secs_f32() / REVEAL.as_secs_f32();
        let eased = 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
        self.from + (rest - self.from) * eased
    }
}

/// A row let go of, or shut, on its way to rest from where it was drawn.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settle {
    index: usize,
    from: f32,
    since: Instant,
}

impl Settle {
    /// Where the row is at `now`, on its way to `rest`.
    fn at(self, rest: f32, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.since).as_secs_f32() / SETTLE.as_secs_f32();
        let eased = 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
        self.from + (rest - self.from) * eased
    }

    /// Whether frames are still wanted.
    pub(super) fn moving(self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) < SETTLE
    }
}

impl super::PhoneChrome {
    /// Shuts the row swiped open, sliding it back. `true` when one was.
    pub(super) fn shut_row(&mut self) -> bool {
        let Some(index) = self.swiped.take() else { return false };
        self.settle = self.motion.then(|| Settle { index, from: -SWIPE, since: Instant::now() });
        true
    }
}

/// A touch on row `index` that lifted where it landed: what a tap is when
/// it lands in a fling's momentum and so arrives as a scroll.
fn pressed(view: &ChromeView, index: usize, event: &ScrollEvent) -> bool {
    event.source == ScrollSource::Touch
        && event.touch_phase == TouchPhase::Ended
        && view
            .phone
            .swiping
            .is_some_and(|(at, x, y)| at == index && x.abs() < SWIPE_FROM && y.abs() < SWIPE_FROM)
}

fn swipe(view: &mut ChromeView, index: usize, event: &ScrollEvent) -> bool {
    if event.source != ScrollSource::Touch {
        return false;
    }
    let delta = event.delta.pixel_delta(px(Touch::BODY));
    let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
    let phone = &mut view.phone;
    match event.touch_phase {
        TouchPhase::Started => {
            phone.swiping = Some((index, dx, dy));
            false
        }
        TouchPhase::Moved => {
            let Some((at, x, y)) = phone.swiping.filter(|(at, ..)| *at == index) else {
                return false;
            };
            let (x, y) = (x + dx, y + dy);
            if x.abs() < SWIPE_FROM || x.abs() <= y.abs() {
                phone.swiping = Some((at, x, y));
                return false;
            }
            let rest = if phone.swiped == Some(index) { -SWIPE } else { 0.0 };
            phone.swiped = (rest + x < -SWIPE / 2.0).then_some(index);
            // From here the row rests where it was decided; what is left is
            // the finger's way past it.
            let rest_now = if phone.swiped == Some(index) { -SWIPE } else { 0.0 };
            phone.swiping = Some((at, rest + x - rest_now, y));
            true
        }
        TouchPhase::Ended | TouchPhase::Cancelled => {
            let Some((_, x, y)) = phone.swiping.take().filter(|(at, ..)| *at == index) else {
                return false;
            };
            let rest = if phone.swiped == Some(index) { -SWIPE } else { 0.0 };
            phone.settle = phone.motion.then(|| Settle {
                index,
                from: finger(rest, x),
                since: Instant::now(),
            });
            let still = x.abs() < SWIPE_FROM && y.abs() < SWIPE_FROM;
            if still && phone.swiped == Some(index) {
                phone.shut_row();
            }
            !still && x.abs() > y.abs()
        }
    }
}
