//! A phone's gestures, sent as GPUI delivers a finger's: a pan as touch
//! scroll events locked to one axis, a press and hold as a long press.

use std::cell::RefCell;
use std::rc::Rc;

use cordis_ui::phone::{Insets, Phone, Screen};
use cordis_ui::{Form, Workspace};
use gpui::{
    LongPressEvent, Modifiers, Point, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext,
    TouchPhase, VisualTestContext, point, px, size,
};

use super::{Menu, MenuItem, Pick};
use crate::view::tests::sample;
use crate::view::{ChromeEvent, ChromeView, HostAction, HostRow};

const WIDTH: f32 = 402.0;
const HEIGHT: f32 = 874.0;

fn host(name: &str) -> HostRow {
    HostRow {
        name: name.to_owned(),
        caption: format!("me@{name}"),
        live: false,
        current: false,
        shortcut: None,
        divider_above: false,
    }
}

/// The host list on an upright phone, and every event it sends.
fn phone(
    cx: &mut TestAppContext,
) -> (gpui::Entity<ChromeView>, &mut VisualTestContext, Rc<RefCell<Vec<ChromeEvent>>>) {
    let insets = Insets { top: 62.0, bottom: 34.0, ..Insets::default() };
    let (view, cx) = cx.add_window_view(|_, _| ChromeView {
        workspace: Workspace {
            form: Form::Phone(Phone { screen: Screen::Hosts, insets, ..Phone::default() }),
            ..Workspace::mac(WIDTH, HEIGHT)
        },
        hosts: vec![host("build"), host("web")],
        ..sample()
    });
    cx.simulate_resize(size(px(WIDTH), px(HEIGHT)));
    cx.run_until_parked();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ChromeEvent, _| sink.borrow_mut().push(event.clone()))
            .detach();
    });
    (view, cx, seen)
}

/// A finger's pan from `at`, `steps` across, as the recognizer reports it.
fn pan(cx: &mut VisualTestContext, at: Point<gpui::Pixels>, steps: &[f32]) {
    for (index, step) in steps.iter().enumerate() {
        let phase = if index == 0 { TouchPhase::Started } else { TouchPhase::Moved };
        touch_scroll(cx, at, *step, phase);
    }
    touch_scroll(cx, at, 0.0, TouchPhase::Ended);
}

fn touch_scroll(cx: &mut VisualTestContext, at: Point<gpui::Pixels>, x: f32, phase: TouchPhase) {
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(x), px(0.0))),
        modifiers: Modifiers::default(),
        touch_phase: phase,
        source: ScrollSource::Touch,
    });
    cx.run_until_parked();
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"))
}

/// A tap at `at`.
fn tap(cx: &mut VisualTestContext, at: Point<gpui::Pixels>) {
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn a_swipe_toward_the_leading_edge_shows_identity_and_a_tap_puts_it_away(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    let row = bounds(cx, "phone-host-0").center();
    assert!(cx.debug_bounds("phone-host-identity-0").is_none());

    // Halfway is not enough: the row springs back.
    pan(cx, row, &[-12.0, -10.0]);
    assert_eq!(cx.read(|cx| view.read(cx).phone.swiped), None);

    // Past half its action, it rests open on the action.
    pan(cx, row, &[-12.0, -20.0, -20.0]);
    assert_eq!(cx.read(|cx| view.read(cx).phone.swiped), Some(0));
    let identity = bounds(cx, "phone-host-identity-0");
    assert!(identity.size.width > px(60.0), "the action is a finger wide: {identity:?}");

    // A tap on the open row shuts it, and opens nothing.
    let at = bounds(cx, "phone-host-0").origin + point(px(20.0), px(20.0));
    tap(cx, at);
    assert_eq!(cx.read(|cx| view.read(cx).phone.swiped), None);
    assert!(seen.borrow().is_empty(), "{:?}", seen.borrow());
}

#[gpui::test]
fn the_swiped_action_is_identity(cx: &mut TestAppContext) {
    let (_, cx, seen) = phone(cx);
    let row = bounds(cx, "phone-host-1").center();
    pan(cx, row, &[-30.0, -30.0]);
    let identity = bounds(cx, "phone-host-identity-1");
    cx.simulate_click(identity.center(), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(seen.borrow().as_slice(), [ChromeEvent::HostAction(1, HostAction::Identity)]);
}

/// A finger that lands on the action while the swipe's momentum still
/// runs arrives as a scroll that never moves, not as a tap: it is still
/// the action, and the row does not shut under it.
#[gpui::test]
fn the_action_answers_a_touch_that_lands_in_the_swipe_s_momentum(cx: &mut TestAppContext) {
    let (_, cx, seen) = phone(cx);
    let row = bounds(cx, "phone-host-1").center();
    pan(cx, row, &[-30.0, -30.0]);
    let identity = bounds(cx, "phone-host-identity-1").center();
    touch_scroll(cx, identity, 0.0, TouchPhase::Started);
    touch_scroll(cx, identity, 0.0, TouchPhase::Ended);
    assert_eq!(seen.borrow().as_slice(), [ChromeEvent::HostAction(1, HostAction::Identity)]);
}

#[gpui::test]
fn the_row_follows_the_finger_while_it_pans(cx: &mut TestAppContext) {
    let (view, cx, _) = phone(cx);
    let row = bounds(cx, "phone-host-0").center();
    touch_scroll(cx, row, -12.0, TouchPhase::Started);
    touch_scroll(cx, row, -18.0, TouchPhase::Moved);
    let shown = bounds(cx, "phone-host-identity-0");
    assert_eq!(shown.size.width, px(30.0), "as far as the finger went");
    assert!(
        cx.read(|cx| view.read(cx).phone.swiped).is_none(),
        "nothing is decided under the finger"
    );
}

#[gpui::test]
fn a_pan_down_scrolls_and_swipes_nothing(cx: &mut TestAppContext) {
    let (view, cx, _) = phone(cx);
    let row = bounds(cx, "phone-host-0").center();
    for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended] {
        cx.simulate_event(ScrollEvent {
            position: row,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-40.0))),
            modifiers: Modifiers::default(),
            touch_phase: phase,
            source: ScrollSource::Touch,
        });
        cx.run_until_parked();
    }
    assert_eq!(cx.read(|cx| view.read(cx).phone.swiped), None);
}

#[gpui::test]
fn pressing_and_holding_a_host_lifts_it_over_its_menu(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    let row = bounds(cx, "phone-host-1");
    cx.simulate_event(LongPressEvent {
        phase: TouchPhase::Started,
        start_position: row.center(),
        position: row.center(),
    });
    cx.run_until_parked();
    let menu = cx.read(|cx| view.read(cx).phone.menu);
    assert_eq!(menu, Some(Menu::Host(1, f32::from(row.origin.y))));
    let at = bounds(cx, "phone-host-1-Delete").center();
    tap(cx, at);
    assert_eq!(seen.borrow().as_slice(), [ChromeEvent::HostAction(1, HostAction::Delete)]);
    assert_eq!(cx.read(|cx| view.read(cx).phone.menu), None);
}

#[gpui::test]
fn the_terminal_menu_answers_with_its_pick(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    let item = |title: &str, pick: Pick, enabled: bool| MenuItem {
        title: title.into(),
        symbol: None,
        enabled,
        checked: false,
        destructive: false,
        pick,
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.show_terminal_menu(
                300.0,
                vec![
                    vec![item("Copy", Pick::Copy, false), item("Paste", Pick::Paste, true)],
                    vec![item("Rename Terminal", Pick::Entry(4), true)],
                ],
                cx,
            )
        })
    });
    cx.run_until_parked();
    // A disabled item does nothing; an enabled one answers and closes.
    let at = bounds(cx, "phone-terminal-menu-0-0").center();
    tap(cx, at);
    assert!(seen.borrow().is_empty());
    let at = bounds(cx, "phone-terminal-menu-1-0").center();
    tap(cx, at);
    assert_eq!(seen.borrow().as_slice(), [ChromeEvent::TerminalMenu(Pick::Entry(4))]);
    assert_eq!(cx.read(|cx| view.read(cx).phone.menu), None);
}

#[gpui::test]
fn the_edge_swipe_back_leaves_the_terminal(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    cx.update(|_, cx| view.update(cx, |view, cx| view.show_screen(Screen::Terminal, cx)));
    cx.run_until_parked();
    let edge = point(px(2.0), px(HEIGHT / 2.0));
    for phase in [gpui::BackGesturePhase::Started, gpui::BackGesturePhase::Progressed] {
        cx.simulate_event(gpui::BackGestureEvent { phase, start_position: edge, progress: 0.4 });
        cx.run_until_parked();
    }
    assert!(seen.borrow().is_empty(), "nothing before the gesture commits");
    let committed = gpui::BackGesturePhase::Committed;
    cx.simulate_event(gpui::BackGestureEvent {
        phase: committed,
        start_position: edge,
        progress: 1.0,
    });
    cx.run_until_parked();
    assert_eq!(seen.borrow().as_slice(), [ChromeEvent::Back]);
}

/// A fling's momentum outlives the finger, and the next touch catches it:
/// GPUI sends that touch as a pan that never moves, and never as a tap. On
/// an open row it is still the tap that shuts it.
#[gpui::test]
fn a_touch_that_catches_the_fling_shuts_the_open_row(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    let row = bounds(cx, "phone-host-0").center();
    // The fling: decided while it moves, with no end before it is caught.
    touch_scroll(cx, row, -12.0, TouchPhase::Started);
    touch_scroll(cx, row, -40.0, TouchPhase::Moved);
    touch_scroll(cx, row, -30.0, TouchPhase::Moved);
    assert_eq!(cx.read(|cx| view.read(cx).phone.swiped), Some(0));
    // Caught: a pan that starts and ends where it is.
    touch_scroll(cx, row, 0.0, TouchPhase::Started);
    touch_scroll(cx, row, 0.0, TouchPhase::Ended);
    assert_eq!(cx.read(|cx| view.read(cx).phone.swiped), None);
    assert!(cx.debug_bounds("phone-host-identity-0").is_none());
    assert!(seen.borrow().is_empty());
}

/// The terminal's surface is drawn over the window: an open menu tells the
/// host where its card is, so the surface leaves a hole there, and nothing
/// once it closes.
#[gpui::test]
fn an_open_menu_names_the_hole_it_needs(cx: &mut TestAppContext) {
    let (view, cx, _) = phone(cx);
    assert_eq!(cx.read(|cx| view.read(cx).phone_menu_frame()), None);
    let item = MenuItem {
        title: "Paste".into(),
        symbol: None,
        enabled: true,
        checked: false,
        destructive: false,
        pick: Pick::Paste,
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| view.show_terminal_menu(300.0, vec![vec![item]], cx))
    });
    cx.run_until_parked();
    let row = bounds(cx, "phone-terminal-menu-0-0");
    let frame = cx.read(|cx| view.read(cx).phone_menu_frame()).expect("a hole for the card");
    assert_eq!(frame.y, f32::from(row.origin.y));
    assert!(frame.height >= f32::from(row.size.height), "{frame:?} holds {row:?}");
    let at = bounds(cx, "phone-terminal-menu-0-0").center();
    tap(cx, at);
    assert_eq!(cx.read(|cx| view.read(cx).phone_menu_frame()), None);
}

/// The search, as a search bar has it: typing filters, the clear button
/// empties it and keeps the keyboard, and Cancel empties it and leaves.
#[gpui::test]
fn the_search_filters_clears_and_cancels(cx: &mut TestAppContext) {
    let (view, cx, _) = phone(cx);
    assert!(cx.debug_bounds("phone-search-cancel").is_none(), "no Cancel until it is used");
    let field = cx.read(|cx| view.read(cx).phone.search.as_ref().map(|(field, _)| field.clone()));
    let field = field.expect("the search field");
    cx.update(|window, cx| window.focus(&field.read(cx).focus_handle().clone(), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("phone-search-cancel").is_some(), "Cancel while it has the keyboard");

    cx.simulate_input("we");
    assert!(cx.debug_bounds("phone-host-1").is_some());
    assert!(cx.debug_bounds("phone-host-0").is_none(), "build does not match");

    let at = bounds(cx, "phone-search-clear").center();
    tap(cx, at);
    assert_eq!(cx.read(|cx| view.read(cx).phone.query.clone()), "");
    assert!(cx.debug_bounds("phone-host-0").is_some());
    assert!(cx.update(|window, cx| field.read(cx).focus_handle().is_focused(window)));

    cx.simulate_input("bu");
    let at = bounds(cx, "phone-search-cancel").center();
    tap(cx, at);
    assert_eq!(cx.read(|cx| view.read(cx).phone.query.clone()), "");
    assert!(!cx.update(|window, cx| field.read(cx).focus_handle().is_focused(window)));
    assert!(cx.debug_bounds("phone-search-cancel").is_none());
}

/// A plugin's status lamp sits on the host list's bar, beside Settings, as
/// on the terminal's; pressed, it opens its plugin.
#[gpui::test]
fn a_status_lamp_is_on_the_host_list_and_opens_its_plugin(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    assert!(cx.debug_bounds("phone-lamp-0").is_none(), "Ports is not a lamp");
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.accessories[0].status_meter = true;
            cx.notify();
        })
    });
    cx.run_until_parked();
    let lamp = bounds(cx, "phone-lamp-0");
    let settings = bounds(cx, "phone-settings");
    assert!(lamp.origin.x > settings.origin.x, "after Settings: {lamp:?} {settings:?}");
    assert!(lamp.origin.y < px(HEIGHT / 4.0), "in the bar: {lamp:?}");
    tap(cx, lamp.center());
    assert_eq!(seen.borrow().as_slice(), [ChromeEvent::Accessory(0)]);
}

/// With motion on, nothing jumps: a row shut is still on its way back
/// just after, and a push draws the list and the terminal's bar together,
/// the bar coming in from the trailing edge.
#[gpui::test]
fn with_motion_a_row_settles_and_a_push_slides(cx: &mut TestAppContext) {
    let (view, cx, _) = phone(cx);
    cx.update(|_, cx| view.update(cx, |view, _| view.phone.motion = true));
    let row = bounds(cx, "phone-host-0").center();
    pan(cx, row, &[-12.0, -20.0, -20.0]);
    assert_eq!(cx.read(|cx| view.read(cx).phone.swiped), Some(0));
    let at = bounds(cx, "phone-host-0").origin + point(px(20.0), px(20.0));
    tap(cx, at);
    assert_eq!(cx.read(|cx| view.read(cx).phone.swiped), None);
    assert!(cx.debug_bounds("phone-host-identity-0").is_some(), "shut, but still sliding back");

    cx.update(|_, cx| view.update(cx, |view, cx| view.show_screen(Screen::Terminal, cx)));
    cx.run_until_parked();
    // The first frame starts the clock where the stack set off; the next is under way.
    std::thread::sleep(std::time::Duration::from_millis(40));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("phone-host-0").is_some(), "the list is under the push");
    let back = bounds(cx, "phone-back");
    assert!(back.origin.x > px(WIDTH / 2.0), "the bar starts at the trailing edge: {back:?}");
    let depth = cx.read(|cx| view.read(cx).stack_depth()).expect("a phone");
    assert!(depth.moving(), "{depth:?}");
}

/// With motion, Cancel slides in from the trailing edge as the field gives
/// way, then rests beside it; Cancel slides it out again.
#[gpui::test]
fn with_motion_cancel_slides_in_beside_the_search(cx: &mut TestAppContext) {
    let (view, cx, _) = phone(cx);
    cx.update(|_, cx| view.update(cx, |view, _| view.phone.motion = true));
    cx.run_until_parked();
    let field = cx.read(|cx| view.read(cx).phone.search.as_ref().map(|(field, _)| field.clone()));
    let field = field.expect("the search field");
    cx.update(|window, cx| window.focus(&field.read(cx).focus_handle().clone(), cx));
    cx.run_until_parked();
    // It sets off from nothing; a frame later it is under way.
    std::thread::sleep(std::time::Duration::from_millis(40));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let sliding = bounds(cx, "phone-search-cancel");
    std::thread::sleep(std::time::Duration::from_millis(300));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let rested = bounds(cx, "phone-search-cancel");
    assert!(sliding.origin.x > rested.origin.x, "it came in from the trailing edge");
    assert!(rested.right() <= px(WIDTH), "{rested:?}");

    tap(cx, rested.center());
    assert!(cx.debug_bounds("phone-search-cancel").is_some(), "still sliding out");
    std::thread::sleep(std::time::Duration::from_millis(300));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("phone-search-cancel").is_none(), "gone once it has slid");
}

/// Find, from the ⋯ menu, takes the terminal's bar: the field, the steps
/// and Close, which gives the bar back.
#[gpui::test]
fn a_search_takes_the_terminal_s_bar_and_close_gives_it_back(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    cx.update(|_, cx| view.update(cx, |view, cx| view.show_screen(Screen::Terminal, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("phone-back").is_some());
    cx.update(|window, cx| view.update(cx, |view, cx| view.begin_find("", window, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("phone-back").is_none(), "the search has the bar");
    let older = bounds(cx, "find-older");
    assert!(older.right() <= px(WIDTH), "the steps fit on the bar");
    tap(cx, older.center());
    assert!(seen.borrow().contains(&ChromeEvent::FindStep { older: true }));
    let end = bounds(cx, "find-end").center();
    tap(cx, end);
    assert!(seen.borrow().contains(&ChromeEvent::FindEnded));
    assert!(cx.debug_bounds("phone-back").is_some(), "the bar is back");
}
