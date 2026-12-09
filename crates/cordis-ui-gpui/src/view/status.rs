//! The status bar: the host cluster, plugins' meters and toggles, Settings.

use gpui::{
    ClickEvent, Context, FocusHandle, IntoElement, KeyDownEvent, Role, Stateful, Window, div,
    linear_color_stop, linear_gradient, prelude::*, px, rgb,
};

use super::{AccessoryButton, ChromeEvent, ChromeView, Mark, Presence, RibbonWidth};
use crate::icons::{Icon, Style, icon, spinner, symbol_or};
use crate::paint::{bar, detail_width, hairline, hit, named, paint, tip};
use cordis_ui::{Chrome, Rect};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Control {
    Host,
    Reconnect,
    Accessory(usize),
    More,
    Settings,
}

#[derive(Default)]
pub(super) struct StatusKeyboard {
    handles: std::collections::BTreeMap<Control, FocusHandle>,
    order: Vec<Control>,
}

impl StatusKeyboard {
    fn focused(&self, window: &Window) -> Option<Control> {
        self.handles.iter().find(|(_, handle)| handle.is_focused(window)).map(|(&key, _)| key)
    }

    fn prepare(&mut self, order: Vec<Control>, window: &mut Window, cx: &mut Context<ChromeView>) {
        if self.order == order {
            return;
        }
        let previous = self.focused(window);
        for key in &order {
            self.handles.entry(*key).or_insert_with(|| cx.focus_handle());
        }
        if let Some(key) = previous.filter(|key| !order.contains(key)) {
            let next = match key {
                Control::Accessory(_) if order.contains(&Control::More) => Control::More,
                Control::More if order.contains(&Control::Settings) => Control::Settings,
                _ => Control::Host,
            };
            if let Some(next) = order.iter().find(|&&control| control == next).or(order.first()) {
                window.focus(&self.handles[next], cx);
            }
        }
        self.handles.retain(|key, _| order.contains(key));
        self.order = order;
    }
}

impl ChromeView {
    /// Give the Windows status bar the keyboard, including when leaving Zen.
    pub fn focus_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.caption_buttons {
            self.workspace.zen = false;
            if let Some(finding) = &self.finding {
                finding.focus(window, cx);
                cx.notify();
                return;
            }
            let handle = self
                .status_ribbons
                .keyboard
                .handles
                .entry(Control::Host)
                .or_insert_with(|| cx.focus_handle());
            window.focus(handle, cx);
            cx.notify();
        }
    }

    pub fn status_has_focus(&self, window: &Window) -> bool {
        self.workspace.caption_buttons && self.status_ribbons.keyboard.focused(window).is_some()
    }

    fn navigate_status(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keyboard = &self.status_ribbons.keyboard;
        let Some(current) = keyboard.focused(window) else { return };
        let Some(index) = keyboard.order.iter().position(|key| *key == current) else { return };
        let mods = event.keystroke.modifiers;
        let count = keyboard.order.len();
        let next = match event.keystroke.key.as_str() {
            "home" if !mods.modified() => 0,
            "end" if !mods.modified() => count - 1,
            "left" if !mods.modified() => (index + count - 1) % count,
            "right" if !mods.modified() => (index + 1) % count,
            "tab" if !mods.control && !mods.platform && !mods.alt && !mods.function => {
                if mods.shift { (index + count - 1) % count } else { (index + 1) % count }
            }
            _ => return,
        };
        window.focus(&keyboard.handles[&keyboard.order[next]], cx);
        cx.stop_propagation();
        cx.notify();
    }
}

fn keyboard_button(
    view: &ChromeView,
    control: Control,
    button: Stateful<gpui::Div>,
    cx: &gpui::App,
) -> Stateful<gpui::Div> {
    let ink = view.ink(cx);
    button.when_some(view.status_ribbons.keyboard.handles.get(&control), |button, handle| {
        button
            .track_focus(handle)
            .border_1()
            .focus(move |style| style.border_color(paint(ink.accent, 1.0)))
    })
}

pub(super) fn status(
    view: &mut ChromeView,
    rect: Rect,
    window: &mut Window,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.ink(cx);
    let windows = view.workspace.caption_buttons;
    let buttons: Vec<_> = view
        .accessories
        .iter()
        .enumerate()
        .filter(|(_, accessory)| shown(accessory))
        .map(|(index, accessory)| StatusButton::new(view, index, accessory, rect.height))
        .collect();
    let budget = windows.then(|| {
        let fixed_buttons = usize::from(view.mark.is_some()) + usize::from(view.workspace.settings);
        rect.width
            - 2.0 * Chrome::SPACE_INSET
            - fixed_buttons as f32 * rect.height
            - (fixed_buttons + 1) as f32 * Chrome::SPACE_GROUP
    });
    let primary_budget = budget.map(|budget| {
        let more = if buttons.is_empty() { 0.0 } else { rect.height + Chrome::SPACE_GROUP };
        budget - more
    });
    let find_layout = primary_budget
        .zip(view.finding.as_ref())
        .map(|(budget, finding)| finding.windows_layout(budget, rect.height, window));
    let name_width = primary_budget.map(|budget| {
        host_name_width(view, window).min((budget - host_button_width(view, 0.0)).max(0.0))
    });
    let (visible, overflow) = if let Some(budget) = budget {
        let primary = find_layout
            .map_or_else(|| host_button_width(view, name_width.unwrap_or(0.0)), |f| f.width);
        fit_buttons(buttons, budget - primary, rect.height)
    } else {
        (buttons, Vec::new())
    };
    if windows {
        let group = |leading| {
            visible
                .iter()
                .filter(move |button| button.accessory.leading == leading)
                .map(|button| Control::Accessory(button.index))
        };
        let order = view
            .finding
            .is_none()
            .then_some(Control::Host)
            .into_iter()
            .chain(group(true))
            .chain(
                matches!(view.mark, Some(Mark::Reconnect | Mark::Disconnected))
                    .then_some(Control::Reconnect),
            )
            .chain(group(false))
            .chain((!overflow.is_empty()).then_some(Control::More))
            .chain(view.workspace.settings.then_some(Control::Settings))
            .collect();
        view.status_ribbons.keyboard.prepare(order, window, cx);
    }
    let (leading, trailing): (Vec<_>, Vec<_>) = visible
        .into_iter()
        .map(|button| {
            if button.animate {
                window.request_animation_frame();
            }
            (button.accessory.leading, button.render(view, rect.height, cx))
        })
        .partition(|(leading, _)| *leading);
    let mut row = div()
        .id("workspace-status")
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
            Some(finding) => {
                row.child(super::find::find_bar(view, finding, rect.height, find_layout, cx))
            }
            None => row.child(host_button(view, rect.height, name_width, cx)),
        })
        .when(!leading.is_empty(), |row| row.child(accessory_group(leading, Chrome::SPACE_GROUP)))
        .when_some(view.mark, |row, mark| {
            let mark = status_mark(view, mark, rect.height, cx);
            row.child(if windows {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(rect.height))
                    .child(mark)
                    .into_any_element()
            } else {
                mark
            })
        })
        .child(div().h(px(rect.height)).flex_1())
        .gap(px(Chrome::SPACE_GROUP))
        .when(windows, |row| {
            row.role(Role::Toolbar)
                .aria_label("Status bar")
                .on_key_down(cx.listener(ChromeView::navigate_status))
        });
    if !trailing.is_empty() {
        row = row.child(accessory_group(trailing, Chrome::SPACE_TIGHT));
    }
    if !overflow.is_empty() {
        let selected = overflow.iter().any(|&index| view.accessories[index].showing);
        let indices: std::rc::Rc<[usize]> = overflow.into();
        let anchor = std::rc::Rc::new(std::cell::Cell::new(None));
        let probe = anchor_probe(view, indices.clone(), anchor.clone(), None);
        let more = action(
            view,
            ("status-more", "More status actions"),
            Icon::ChevronUp,
            selected,
            move || {
                anchor
                    .get()
                    .map(|anchor| ChromeEvent::StatusOverflow { indices: indices.to_vec(), anchor })
            },
            rect.height,
            cx,
        );
        row = row.child(
            div()
                .relative()
                .flex_none()
                .child(keyboard_button(view, Control::More, more, cx))
                .child(probe),
        );
    }
    if view.workspace.settings {
        let settings = action(
            view,
            ("settings", "Settings"),
            Icon::Settings,
            view.settings_open,
            || Some(ChromeEvent::Settings),
            rect.height,
            cx,
        );
        row = row.child(keyboard_button(view, Control::Settings, settings, cx));
    }
    bar(rect.y, rect.width, rect.height)
        .bg(view.bar_fill(cx))
        .child(hairline(rect.width, true, paint(ink.separator, ink.separator_alpha)))
        .child(row)
        .when(windows, |bar| bar.child(follow_open_anchor(view, cx)))
}

/// Report a move after the button probes have measured this frame's layout.
fn follow_open_anchor(view: &ChromeView, cx: &Context<ChromeView>) -> impl IntoElement {
    let active = view.accessories.iter().position(|button| button.showing);
    let anchors = view.status_ribbons.anchors.clone();
    let last = view.status_ribbons.open_anchor.clone();
    let view = cx.entity().downgrade();
    gpui::canvas(
        move |_, _, cx| {
            let current =
                active.and_then(|index| anchors.borrow().get(&index).map(|&rect| (index, rect)));
            let changed = last.replace(current) != current;
            if let Some((index, anchor)) = current.filter(|_| changed) {
                cx.defer(move |cx| {
                    if last.get() == current {
                        let _ = view.update(cx, |_, cx| {
                            cx.emit(ChromeEvent::StatusAnchorMoved { index, anchor })
                        });
                    }
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size(px(0.0))
}

fn accessory_group(buttons: Vec<(bool, Stateful<gpui::Div>)>, gap: f32) -> gpui::Div {
    div().flex().flex_none().gap(px(gap)).children(buttons.into_iter().map(|(_, button)| button))
}

fn action(
    view: &ChromeView,
    (id, label): (&'static str, &'static str),
    symbol: Icon,
    selected: bool,
    event: impl Fn() -> Option<ChromeEvent> + 'static,
    height: f32,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.chrome_ink(cx);
    let width = if view.workspace.caption_buttons { height } else { Chrome::ICON };
    hit(
        id,
        id,
        selected,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            if let Some(event) = event() {
                this.send(event, cx);
            }
        }),
    )
    .aria_label(label)
    .tooltip(tip(label, ink))
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .w(px(width))
    .h(px(height))
    .child(icon(view.symbols.as_deref(), symbol, Style::Symbol, ink.subtle, ink.subtle_alpha))
}

/// A state the terminal in front is in, lit in the accent, named on hover.
fn lit_mark(
    id: &'static str,
    name: &'static str,
    mark: Icon,
    view: &ChromeView,
    height: f32,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let ink = view.ink(cx);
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
    let ink = view.chrome_ink(cx);
    let symbols = view.symbols.as_deref();
    match mark {
        Mark::Connecting => spinner(ink.subtle, ink.subtle_alpha),
        Mark::Asking => icon(symbols, Icon::Key, Style::Symbol, ink.subtle, ink.subtle_alpha),
        Mark::Ended => icon(symbols, Icon::Ended, Style::Symbol, ink.subtle, ink.subtle_alpha),
        Mark::Guarded => lit_mark("guarded", "Secure Keyboard Entry", Icon::Lock, view, height, cx),
        Mark::Broadcasting => {
            lit_mark("broadcasting", "Broadcasting Input", Icon::Broadcast, view, height, cx)
        }
        Mark::Reconnect | Mark::Disconnected => keyboard_button(
            view,
            Control::Reconnect,
            hit(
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
            .w(px(if view.workspace.caption_buttons { height } else { Chrome::ICON }))
            .h(px(height))
            .aria_label("Reconnect")
            .tooltip(tip("Reconnect", ink))
            .child(if mark == Mark::Disconnected {
                icon(symbols, Icon::Disconnected, Style::Symbol, ink.danger, 1.0)
            } else {
                icon(symbols, Icon::Reconnect, Style::Symbol, ink.warning, 1.0)
            }),
            cx,
        )
        .into_any_element(),
    }
}

fn host_button(
    view: &ChromeView,
    height: f32,
    name_width: Option<f32>,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.chrome_ink(cx);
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
            .when(view.workspace.caption_buttons, |cluster| {
                cluster.tooltip(tip(view.host.clone(), ink))
            })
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
            .child(
                named(
                    &ink,
                    if name_width.is_some() { host_name(view) } else { &view.host },
                    Chrome::DETAIL,
                    false,
                    true,
                )
                .when_some(name_width, |label, width| label.w(px(width)).truncate()),
            )
            .children(view.route.as_ref().map(|route| route_mark(view, route, cx)))
    };
    let painted = view.picker.cluster.clone();
    keyboard_button(
        view,
        Control::Host,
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
            ),
        cx,
    )
}

fn host_name(view: &ChromeView) -> &str {
    view.host.lines().next().unwrap_or_default()
}

fn host_name_width(view: &ChromeView, window: &Window) -> f32 {
    detail_width(host_name(view), window).min((view.workspace.width * 0.4).min(220.0))
}

fn host_button_width(view: &ChromeView, name_width: f32) -> f32 {
    let symbol = Style::Accessory.svg_points();
    // The Windows toolbar reserves a one-pixel focus border on each side.
    let mut width = 2.0 * Chrome::SPACE_SMALL + symbol + 2.0;
    if !view.host.is_empty() {
        width += Chrome::PRESENCE + name_width + 2.0 * Chrome::SPACE_INLINE;
        if view.route.is_some() {
            width += symbol + Chrome::SPACE_INLINE;
        }
    }
    width
}

/// The way there, when it was not the address: a mark, and the route in
/// its tooltip. Quiet, like the chevron beside it — information, not a
/// warning; the connection is up.
fn route_mark(view: &ChromeView, route: &str, cx: &gpui::App) -> Stateful<gpui::Div> {
    let ink = view.chrome_ink(cx);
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

struct StatusButton<'a> {
    index: usize,
    accessory: &'a AccessoryButton,
    width: f32,
    ribbon_width: f32,
    thickness: f32,
    weight: f32,
    time: f32,
    animate: bool,
}

impl<'a> StatusButton<'a> {
    fn new(view: &ChromeView, index: usize, accessory: &'a AccessoryButton, height: f32) -> Self {
        let weight = accessory.segments.iter().map(|(_, weight)| *weight).sum();
        let (ribbon_width, thickness) = accessory
            .ribbon_size
            .unwrap_or((Chrome::STATUS_LAMP_WIDTH, Chrome::STATUS_LAMP_HEIGHT));
        let time = view.status_ribbons.clock.elapsed().as_secs_f32();
        let (ribbon_width, animate) = if accessory.status_meter {
            ribbon_position(view, index, accessory, ribbon_width, time)
        } else {
            (ribbon_width, false)
        };
        let width = if accessory.status_meter {
            ribbon_width + 4.0
        } else if weight > 0.0 {
            Chrome::STATUS_LAMP_WIDTH
        } else {
            Chrome::ICON
        };
        let width = if view.workspace.caption_buttons { width.max(height) } else { width };
        Self { index, accessory, width, weight, ribbon_width, thickness, time, animate }
    }

    fn render(
        self,
        view: &ChromeView,
        height: f32,
        cx: &mut Context<ChromeView>,
    ) -> Stateful<gpui::Div> {
        let ink = view.chrome_ink(cx);
        let Self { index, accessory, width, ribbon_width, thickness, weight, time, .. } = self;
        let anchor = std::rc::Rc::new(std::cell::Cell::new(None));
        let button = accessory_hit(view, index, accessory, anchor.clone(), width, height, cx)
            .when(accessory.status_meter || view.workspace.caption_buttons, |button| {
                button.child(anchor_probe(view, [index], anchor, Some((width, height))))
            });
        if accessory.status_meter {
            button.child(status_meter(accessory, weight, ribbon_width, thickness, time))
        } else if weight > 0.0 {
            button.child(lamp(accessory, weight))
        } else {
            let (rgb, alpha) =
                if accessory.showing { (ink.accent, 1.0) } else { (ink.subtle, ink.subtle_alpha) };
            let fallback = Icon::named(&accessory.symbol)
                .or(view.workspace.caption_buttons.then_some(Icon::Extensions));
            button.child(symbol_or(
                view.symbols.as_deref(),
                &accessory.symbol,
                fallback,
                Style::Symbol,
                rgb,
                alpha,
            ))
        }
    }
}

/// Measure the two groups with their own gaps. If a button needs the menu,
/// budget for its launcher as well. Wide meters can yield to smaller buttons.
fn fit_buttons(
    buttons: Vec<StatusButton<'_>>,
    budget: f32,
    height: f32,
) -> (Vec<StatusButton<'_>>, Vec<usize>) {
    let cost = |button: &StatusButton<'_>, preceding: &[bool; 2]| {
        let lead = button.accessory.leading;
        let gap = if lead || !preceding[usize::from(lead)] {
            Chrome::SPACE_GROUP
        } else {
            Chrome::SPACE_TIGHT
        };
        button.width + gap
    };
    let mut preceding = [false; 2];
    let mut total = 0.0;
    for button in &buttons {
        total += cost(button, &preceding);
        preceding[usize::from(button.accessory.leading)] = true;
    }
    if total <= budget {
        return (buttons, Vec::new());
    }
    preceding = [false; 2];
    let mut remaining = budget - height - Chrome::SPACE_GROUP;
    let mut visible = Vec::new();
    let mut overflow = Vec::new();
    for button in buttons {
        let needed = cost(&button, &preceding);
        if needed <= remaining {
            preceding[usize::from(button.accessory.leading)] = true;
            remaining -= needed;
            visible.push(button);
        } else {
            overflow.push(button.index);
        }
    }
    (visible, overflow)
}

/// A status meter's width this frame, easing toward the width it was given.
fn ribbon_position(
    view: &ChromeView,
    index: usize,
    accessory: &AccessoryButton,
    target: f32,
    time: f32,
) -> (f32, bool) {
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
    let animate = (width - state.to).abs() > 0.01
        || accessory.ribbon_pulses.iter().any(|(_, amplitude)| *amplitude > 0.0);
    (width, animate)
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
    let ink = view.ink(cx);
    let status_meter_button = accessory.status_meter;
    keyboard_button(
        view,
        Control::Accessory(index),
        hit(
            ("accessory", index),
            "accessory",
            accessory.showing,
            ink,
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let event = match anchor.get() {
                    Some(anchor) if status_meter_button => {
                        ChromeEvent::StatusAccessory(index, anchor)
                    }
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
        .tooltip(tip(accessory.name.clone(), ink)),
        cx,
    )
}

/// Record the button's laid-out position for clicks and for any open popup.
fn anchor_probe(
    view: &ChromeView,
    indices: impl AsRef<[usize]> + 'static,
    anchor: std::rc::Rc<std::cell::Cell<Option<Rect>>>,
    size: Option<(f32, f32)>,
) -> impl IntoElement {
    let status_anchors = view.status_ribbons.anchors.clone();
    gpui::canvas(
        move |bounds, _, _| {
            let (width, height) = size
                .unwrap_or_else(|| (f32::from(bounds.size.width), f32::from(bounds.size.height)));
            let rect = Rect {
                x: f32::from(bounds.origin.x),
                y: f32::from(bounds.origin.y),
                width,
                height,
            };
            anchor.set(Some(rect));
            status_anchors.borrow_mut().extend(indices.as_ref().iter().map(|&index| (index, rect)));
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
        let color = rgb(accessory.ribbon_idle_color.unwrap_or(cordis_ui::ink::system::GRAY));
        return bar.child(
            div().size_full().rounded_full().bg(color.opacity(Chrome::RIBBON_IDLE_OPACITY)),
        );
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
    let glow = rgb(cordis_ui::ink::system::WHITE).opacity(Chrome::RIBBON_SWEEP_OPACITY);
    let clear = rgb(cordis_ui::ink::system::WHITE).opacity(0.0);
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
