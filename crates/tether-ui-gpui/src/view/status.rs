//! The status bar: the host cluster, plugins' meters and toggles, Settings.

use gpui::{
    ClickEvent, Context, IntoElement, Stateful, Window, div, linear_color_stop, linear_gradient,
    prelude::*, px, rgb,
};

use super::{AccessoryButton, ChromeEvent, ChromeView, Mark, Presence, RibbonWidth};
use crate::icons::{Icon, Style, icon, named_symbol, spinner};
use crate::paint::{bar, control, hairline, hit, named, paint, tip};
use tether_ui::{Chrome, Rect};

pub(super) fn status(
    view: &ChromeView,
    rect: Rect,
    window: &mut Window,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.ink;
    let mut row = div()
        .absolute()
        .left(px(0.0))
        .top(px(0.0))
        .w(px(rect.width))
        .h(px(rect.height))
        .flex()
        .flex_row()
        .items_center()
        .px(px(Chrome::SPACE_INSET))
        .map(|row| match &view.finding {
            Some(finding) => row.child(super::find::find_bar(view, finding, rect.height, cx)),
            None => row.child(host_button(view, rect.height, cx)),
        })
        .children(
            view.accessories
                .iter()
                .enumerate()
                .filter(|(_, accessory)| accessory.leading && shown(accessory))
                .map(|(index, accessory)| {
                    accessory_button(view, index, accessory, rect.height, window, cx)
                }),
        )
        .children(view.mark.map(|mark| status_mark(view, mark, rect.height, cx)))
        .child(div().h(px(rect.height)).flex_1())
        .gap(px(Chrome::SPACE_GROUP));
    // Trailing: the other plugins' buttons, then Settings (`HostStatusBar`).
    let toggles: Vec<Stateful<gpui::Div>> = view
        .accessories
        .iter()
        .enumerate()
        .filter(|(_, accessory)| !accessory.leading && shown(accessory))
        .map(|(index, accessory)| accessory_button(view, index, accessory, rect.height, window, cx))
        .collect();
    row = row.child(div().flex().flex_row().gap(px(Chrome::SPACE_TIGHT)).children(toggles));
    if view.workspace.settings {
        let open = view.settings_open;
        row = row.child(control(
            view,
            "settings",
            Icon::Settings,
            open,
            ChromeEvent::Settings,
            rect.height,
            cx,
        ));
    }
    bar(rect.y, rect.width, rect.height)
        .bg(view.bar_fill())
        .child(hairline(rect.width, true, paint(ink.separator, ink.separator_alpha)))
        .child(row)
}

/// A state the terminal in front is in, lit in the accent, named on hover.
fn lit_mark(
    id: &'static str,
    name: &'static str,
    mark: Icon,
    view: &ChromeView,
    height: f32,
) -> gpui::AnyElement {
    let ink = view.ink;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(Chrome::ICON))
        .h(px(height))
        .tooltip(tip(name, ink))
        .child(icon(view.symbols.as_deref(), mark, Style::Symbol, ink.accent, 1.0))
        .into_any_element()
}

/// A meter its plugin hid is not drawn; a plain toggle always is.
fn shown(accessory: &AccessoryButton) -> bool {
    !(accessory.status_meter && accessory.hidden)
}

fn status_mark(
    view: &ChromeView,
    mark: Mark,
    height: f32,
    cx: &mut Context<ChromeView>,
) -> gpui::AnyElement {
    let ink = view.ink;
    let symbols = view.symbols.as_deref();
    match mark {
        Mark::Connecting => spinner(ink.subtle, ink.subtle_alpha),
        Mark::Asking => icon(symbols, Icon::Key, Style::Symbol, ink.subtle, ink.subtle_alpha),
        Mark::Ended => icon(symbols, Icon::Ended, Style::Symbol, ink.subtle, ink.subtle_alpha),
        Mark::Guarded => lit_mark("guarded", "Secure Keyboard Entry", Icon::Lock, view, height),
        Mark::Broadcasting => {
            lit_mark("broadcasting", "Broadcasting Input", Icon::Broadcast, view, height)
        }
        Mark::Reconnect | Mark::Disconnected => hit(
            "reconnect",
            "reconnect",
            false,
            ink,
            cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.send(ChromeEvent::Reconnect, cx);
            }),
        )
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(Chrome::ICON))
        .h(px(height))
        .aria_label("Reconnect")
        .tooltip(tip("Reconnect", ink))
        .child(if mark == Mark::Disconnected {
            icon(symbols, Icon::Disconnected, Style::Symbol, ink.danger, 1.0)
        } else {
            icon(symbols, Icon::Reconnect, Style::Symbol, ink.warning, 1.0)
        })
        .into_any_element(),
    }
}

fn host_button(
    view: &ChromeView,
    height: f32,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    let cluster = hit(
        "host",
        "host",
        view.host_open,
        ink,
        cx.listener(|this, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            if this.host_open {
                this.close_host_picker(cx);
            } else {
                this.open_host_picker(window, cx);
            }
        }),
    )
    .aria_label(match &view.route {
        Some(route) => format!("Host, {}, {}", view.host, route.to_lowercase()),
        None => format!("Host, {}", view.host),
    })
    .aria_expanded(view.host_open)
    .flex()
    .flex_none()
    .flex_row()
    .items_center()
    .gap(px(Chrome::SPACE_INLINE))
    .h(px(height))
    .px(px(Chrome::SPACE_SMALL));
    let cluster = if view.host.is_empty() {
        cluster
    } else {
        cluster
            .child(
                div()
                    .flex_none()
                    .w(px(Chrome::PRESENCE))
                    .h(px(Chrome::PRESENCE))
                    .rounded(px(Chrome::PRESENCE / 2.0))
                    .bg(match view.presence {
                        Presence::Live => paint(ink.presence, 1.0),
                        Presence::Down => paint(ink.danger, 1.0),
                        Presence::Idle => paint(ink.subtle, ink.subtle_alpha),
                    }),
            )
            .child(host_label(view))
            .children(view.route.as_ref().map(|route| route_mark(view, route)))
    };
    let painted = view.picker.cluster.clone();
    cluster
        .child(icon(
            view.symbols.as_deref(),
            Icon::ChevronDown,
            Style::Accessory,
            ink.subtle,
            ink.subtle_alpha,
        ))
        .child(
            gpui::canvas(
                move |bounds, _, _| {
                    painted.set(Some(Rect {
                        x: f32::from(bounds.origin.x),
                        y: f32::from(bounds.origin.y),
                        width: f32::from(bounds.size.width),
                        height: f32::from(bounds.size.height),
                    }));
                },
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
}

fn host_label(view: &ChromeView) -> gpui::Div {
    named(&view.ink, &view.host, Chrome::DETAIL, false, true)
}

/// The way there, when it was not the address: a mark, and the route in
/// its tooltip. Quiet, like the chevron beside it — information, not a
/// warning; the connection is up.
fn route_mark(view: &ChromeView, route: &str) -> Stateful<gpui::Div> {
    let ink = view.ink;
    div()
        .id("host-route")
        .debug_selector(|| "host-route".to_owned())
        .flex_none()
        .child(icon(
            view.symbols.as_deref(),
            Icon::Network,
            Style::Accessory,
            ink.subtle,
            ink.subtle_alpha,
        ))
        .tooltip(tip(route.to_owned(), ink))
}

/// A plugin's inspector toggle: its symbol, in the accent while showing.
fn accessory_button(
    view: &ChromeView,
    index: usize,
    accessory: &AccessoryButton,
    height: f32,
    window: &mut Window,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    let weight: f32 = accessory.segments.iter().map(|(_, weight)| *weight).sum();
    let (ribbon_width, thickness) =
        accessory.ribbon_size.unwrap_or((Chrome::STATUS_LAMP_WIDTH, Chrome::STATUS_LAMP_HEIGHT));
    let time = view.status_ribbons.clock.elapsed().as_secs_f32();
    let ribbon_width = if accessory.status_meter {
        ribbon_position(view, index, accessory, ribbon_width, time, window)
    } else {
        ribbon_width
    };
    let width = if accessory.status_meter {
        ribbon_width + 4.0
    } else if weight > 0.0 {
        Chrome::STATUS_LAMP_WIDTH
    } else {
        Chrome::ICON
    };
    let anchor = std::rc::Rc::new(std::cell::Cell::new(None));
    let button = accessory_hit(view, index, accessory, anchor.clone(), width, height, cx);
    if accessory.status_meter {
        button
            .child(status_meter(accessory, weight, ribbon_width, thickness, time))
            .child(anchor_probe(view, index, anchor, width, height))
    } else if weight > 0.0 {
        button.child(lamp(accessory, weight))
    } else {
        let (rgb, alpha) =
            if accessory.showing { (ink.accent, 1.0) } else { (ink.subtle, ink.subtle_alpha) };
        button.child(named_symbol(
            view.symbols.as_deref(),
            &accessory.symbol,
            Style::Symbol,
            rgb,
            alpha,
        ))
    }
}

/// A status meter's width this frame, easing toward the width it was given.
fn ribbon_position(
    view: &ChromeView,
    index: usize,
    accessory: &AccessoryButton,
    target: f32,
    time: f32,
    window: &mut Window,
) -> f32 {
    let mut widths = view.status_ribbons.widths.borrow_mut();
    let state =
        widths.entry(index).or_insert(RibbonWidth { from: target, to: target, changed_at: time });
    if state.to != target || !accessory.ribbon_transition {
        *state = RibbonWidth {
            from: if accessory.ribbon_transition { state.position(time) } else { target },
            to: target,
            changed_at: time,
        };
    }
    let width = state.position(time);
    if (width - state.to).abs() > 0.01
        || accessory.ribbon_pulses.iter().any(|(_, amplitude)| *amplitude > 0.0)
    {
        window.request_animation_frame();
    }
    width
}

/// The toggle's button. A status meter's click names where it was painted.
fn accessory_hit(
    view: &ChromeView,
    index: usize,
    accessory: &AccessoryButton,
    anchor: std::rc::Rc<std::cell::Cell<Option<Rect>>>,
    width: f32,
    height: f32,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    let status_meter_button = accessory.status_meter;
    hit(
        ("accessory", index),
        "accessory",
        accessory.showing,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            let event = match anchor.get() {
                Some(anchor) if status_meter_button => ChromeEvent::StatusAccessory(index, anchor),
                _ => ChromeEvent::Accessory(index),
            };
            this.send(event, cx);
        }),
    )
    .aria_label(accessory.name.clone())
    .aria_expanded(accessory.showing)
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .w(px(width))
    .h(px(height))
    .tooltip(tip(accessory.name.clone(), ink))
}

/// Records where the meter painted, for its click and for the host.
fn anchor_probe(
    view: &ChromeView,
    index: usize,
    anchor: std::rc::Rc<std::cell::Cell<Option<Rect>>>,
    width: f32,
    height: f32,
) -> impl IntoElement {
    let status_anchors = view.status_ribbons.anchors.clone();
    gpui::canvas(
        move |bounds, _, _| {
            let rect = Rect {
                x: f32::from(bounds.origin.x),
                y: f32::from(bounds.origin.y),
                width,
                height,
            };
            anchor.set(Some(rect));
            status_anchors.borrow_mut().insert(index, rect);
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A lamp: the segments side by side, each as wide as its share.
fn lamp(accessory: &AccessoryButton, weight: f32) -> gpui::Div {
    div()
        .flex()
        .w(px(Chrome::STATUS_LAMP_WIDTH))
        .h(px(Chrome::STATUS_LAMP_HEIGHT))
        .rounded(px(Chrome::STATUS_LAMP_HEIGHT / 2.0))
        .overflow_hidden()
        .children(accessory.segments.iter().map(|&(color, part)| {
            div()
                .flex_none()
                .h_full()
                .w(px(Chrome::STATUS_LAMP_WIDTH * part / weight))
                .bg(gpui::rgb(color))
        }))
}

/// Keep solid color in the middle of each segment and blend only its edges.
fn status_meter(
    accessory: &AccessoryButton,
    total: f32,
    width: f32,
    thickness: f32,
    time: f32,
) -> gpui::Div {
    let bar =
        div().relative().flex().w(px(width)).h(px(thickness)).rounded_full().overflow_hidden();
    if total <= 0.0 {
        let color = rgb(accessory.ribbon_idle_color.unwrap_or(0x8e8e93));
        return bar.child(div().size_full().rounded_full().bg(color.opacity(0.55)));
    }

    let segments = pulsed_segments(accessory, time);
    blend_segments(bar, &segments, total, width)
        .when(accessory.ribbon_sweep, |bar| bar.child(sweep(width)))
}

/// The weighted segments' colours, each lifted toward white by its pulse.
fn pulsed_segments(accessory: &AccessoryButton, time: f32) -> Vec<(gpui::Rgba, f32)> {
    accessory
        .segments
        .iter()
        .enumerate()
        .filter(|(_, (_, weight))| *weight > 0.0)
        .map(|(index, &(color, weight))| {
            let mut color = rgb(color);
            if let Some(&(period, amplitude)) = accessory.ribbon_pulses.get(index)
                && period > 0.0
            {
                let phase = time % period / period * std::f32::consts::TAU;
                let lift = amplitude * (1.0 - phase.cos()) * 0.5;
                color.r += (1.0 - color.r) * lift;
                color.g += (1.0 - color.g) * lift;
                color.b += (1.0 - color.b) * lift;
            }
            (color, weight)
        })
        .collect()
}

/// Each segment's solid middle, then a gradient into the next one.
fn blend_segments(
    mut bar: gpui::Div,
    segments: &[(gpui::Rgba, f32)],
    total: f32,
    width: f32,
) -> gpui::Div {
    let mut previous_blend = 0.0;
    for (index, &(color, weight)) in segments.iter().enumerate() {
        let share = weight / total;
        let next = segments.get(index + 1);
        let blend =
            next.map_or(0.0, |&(_, weight)| 0.045_f32.min(0.28 * share.min(weight / total)));
        bar = bar.child(
            div()
                .h_full()
                .flex_none()
                .w(px(width * (share - previous_blend - blend)))
                .bg(color)
                .when(index == 0, |part| part.rounded_l_full())
                .when(next.is_none(), |part| part.rounded_r_full()),
        );
        if let Some(&(next_color, _)) = next {
            bar = bar.child(div().h_full().flex_none().w(px(2.0 * width * blend)).bg(
                linear_gradient(
                    90.0,
                    linear_color_stop(color, 0.0),
                    linear_color_stop(next_color, 1.0),
                ),
            ));
        }
        previous_blend = blend;
    }
    bar
}

/// A light that sweeps across the meter while it works.
fn sweep(width: f32) -> impl IntoElement {
    use gpui::{Animation, AnimationExt};
    use std::time::Duration;

    let half = width * 0.18;
    let glow = rgb(0xffffff).opacity(0.13);
    let clear = rgb(0xffffff).opacity(0.0);
    div()
        .id("ribbon-sweep")
        .absolute()
        .top_0()
        .h_full()
        .flex()
        .child(div().w(px(half)).h_full().bg(linear_gradient(
            90.0,
            linear_color_stop(clear, 0.0),
            linear_color_stop(glow, 1.0),
        )))
        .child(div().w(px(half)).h_full().bg(linear_gradient(
            90.0,
            linear_color_stop(glow, 0.0),
            linear_color_stop(clear, 1.0),
        )))
        .with_animation(
            "sweep",
            Animation::new(Duration::from_millis(1800)).repeat(),
            move |light, phase| light.left(px(phase * (width + 2.0 * half) - 2.0 * half)),
        )
}
