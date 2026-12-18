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

#[gpui::test]
fn the_dock_stays_above_the_keyboard_and_add_works_without_hosts(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.hosts.clear();
            let Form::Phone(ref mut phone) = view.workspace.form else { panic!() };
            phone.insets.bottom = 336.;
            phone.keyboard = true;
            cx.notify();
        })
    });
    cx.run_until_parked();
    let search = bounds(cx, "phone-search");
    let add = bounds(cx, "phone-add-host");
    assert!(search.right() < add.left());
    assert!(add.bottom() <= px(HEIGHT - 336.));
    assert_eq!(search.center().y, add.center().y);
    tap(cx, add.center());
    assert_eq!(&*seen.borrow(), &[ChromeEvent::AddHost]);
}

#[gpui::test]
fn home_and_switcher_use_pane_keys_even_for_identical_titles(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.phone.groups = vec![super::TerminalGroup {
                host: "web".into(),
                terminals: vec![
                    super::TerminalChoice {
                        key: 7,
                        title: "zsh".into(),
                        current: true,
                        offline: false,
                    },
                    super::TerminalChoice {
                        key: 9,
                        title: "zsh".into(),
                        current: false,
                        offline: true,
                    },
                ],
            }];
            cx.notify();
        })
    });
    cx.run_until_parked();
    let offline = bounds(cx, "phone-open-9");
    assert!(offline.bottom() < bounds(cx, "phone-host-0").top());
    tap(cx, offline.center());
    assert_eq!(seen.borrow().last(), Some(&ChromeEvent::ShowTerminal(9)));
    cx.update(|_, cx| view.update(cx, |view, cx| view.show_screen(Screen::Terminal, cx)));
    cx.run_until_parked();
    let title = bounds(cx, "phone-title");
    tap(cx, title.center());
    let sheet = cx.read(|cx| view.read(cx).phone_menu_frame()).unwrap();
    assert!(sheet.y > HEIGHT / 2.);
    assert!(sheet.y + sheet.height <= HEIGHT - 34.);
    let target = bounds(cx, "phone-terminal-9");
    tap(cx, target.center());
    assert_eq!(seen.borrow().iter().filter(|e| **e == ChromeEvent::ShowTerminal(9)).count(), 2);
    assert!(cx.debug_bounds("phone-dismiss").is_none());
}

#[gpui::test]
fn tools_can_close_without_action_or_open_the_shell_plugin(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.accessories[0].shell = true;
            view.show_screen(Screen::Terminal, cx);
        })
    });
    cx.run_until_parked();
    let tools = bounds(cx, "phone-commands");
    tap(cx, tools.center());
    let first = bounds(cx, "phone-plugin-0");
    assert_eq!(first.center().x, tools.center().x);
    assert!(first.top() >= tools.bottom());
    assert_eq!(first.size.width, px(44.0));
    assert!(cx.debug_bounds("phone-dismiss").is_none());
    tap(cx, tools.center());
    assert!(seen.borrow().is_empty());
    assert!(cx.debug_bounds("phone-plugin-0").is_none());
    tap(cx, tools.center());
    let plugin = bounds(cx, "phone-plugin-0");
    tap(cx, plugin.center());
    assert_eq!(&*seen.borrow(), &[ChromeEvent::Accessory(0)]);
}

#[gpui::test]
fn disconnected_terminal_offers_recovery_above_the_home_indicator(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.mark = Some(super::Mark::Disconnected);
            view.show_screen(Screen::Terminal, cx);
        })
    });
    cx.run_until_parked();
    let button = bounds(cx, "phone-reconnect");
    assert!(button.top() > px(HEIGHT - 100.) && button.bottom() <= px(HEIGHT - 34.));
    assert!(cx.debug_bounds("phone-key-escape").is_none());
    tap(cx, button.center());
    assert_eq!(&*seen.borrow(), &[ChromeEvent::Reconnect]);
}

#[gpui::test]
fn accessory_keys_route_taps_and_leave_the_keyboard_toggle_fixed(cx: &mut TestAppContext) {
    use cordis_ui::phone::BarKey;
    let (view, cx, seen) = phone(cx);
    cx.update(|_, cx| view.update(cx, |view, cx| view.show_screen(Screen::Terminal, cx)));
    cx.run_until_parked();
    let control = bounds(cx, "phone-key-control");
    let right = bounds(cx, "phone-key-right");
    let keyboard = bounds(cx, "phone-key-keyboard");
    assert!(right.right() <= keyboard.left());
    tap(cx, control.center());
    tap(cx, right.center());
    pan(cx, control.center(), &[-48.0, -48.0]);
    assert_eq!(bounds(cx, "phone-key-keyboard"), keyboard);
    tap(cx, keyboard.center());
    assert_eq!(
        &*seen.borrow(),
        &[
            ChromeEvent::Key(BarKey::Control),
            ChromeEvent::Key(BarKey::Right),
            ChromeEvent::Key(BarKey::Keyboard)
        ]
    );
}

#[gpui::test]
fn search_matches_open_terminal_titles_and_saved_addresses_independently(cx: &mut TestAppContext) {
    let (view, cx, _) = phone(cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.phone.groups = vec![super::TerminalGroup {
                host: "build".into(),
                terminals: vec![super::TerminalChoice {
                    key: 43,
                    title: "Training logs".into(),
                    current: false,
                    offline: false,
                }],
            }];
            let field = &view.phone.search.as_ref().unwrap().0;
            window.focus(&field.read(cx).focus_handle().clone(), cx);
            cx.notify();
        })
    });
    cx.run_until_parked();
    cx.simulate_input("LOGS");
    assert!(cx.debug_bounds("phone-open-43").is_some());
    assert!(cx.debug_bounds("phone-host-0").is_none());
    let clear = bounds(cx, "phone-search-clear");
    tap(cx, clear.center());
    cx.simulate_input("me@web");
    assert!(cx.debug_bounds("phone-open-43").is_none());
    assert!(cx.debug_bounds("phone-host-1").is_some());
}

#[gpui::test]
fn tools_scroll_without_moving_the_terminal_underneath(cx: &mut TestAppContext) {
    use gpui::prelude::*;
    use std::cell::Cell;
    struct Stack {
        chrome: gpui::Entity<ChromeView>,
        scrolls: Rc<Cell<usize>>,
    }
    impl gpui::Render for Stack {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let seen = self.scrolls.clone();
            gpui::div()
                .relative()
                .size_full()
                .child(
                    gpui::div()
                        .absolute()
                        .size_full()
                        .on_scroll(move |_, _, _| seen.set(seen.get() + 1)),
                )
                .child(self.chrome.clone())
        }
    }
    let scrolls = Rc::new(Cell::new(0));
    let (_, cx) = cx.add_window_view(|_, cx| {
        let chrome = cx.new(|_| {
            let mut view = sample();
            view.workspace = Workspace {
                form: Form::Phone(Phone { screen: Screen::Terminal, ..Phone::default() }),
                ..Workspace::mac(WIDTH, HEIGHT)
            };
            view.accessories.resize(30, view.accessories[0].clone());
            view
        });
        Stack { chrome, scrolls: scrolls.clone() }
    });
    cx.simulate_resize(size(px(WIDTH), px(HEIGHT)));
    cx.run_until_parked();
    let swipe = |cx: &mut VisualTestContext, position| {
        for (touch_phase, y) in
            [(TouchPhase::Started, -60.), (TouchPhase::Moved, -60.), (TouchPhase::Ended, 0.)]
        {
            cx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(y))),
                modifiers: Modifiers::default(),
                touch_phase,
                source: ScrollSource::Touch,
            });
            cx.run_until_parked();
        }
    };
    let center = point(px(200.), px(400.));
    swipe(cx, center);
    assert!(scrolls.replace(0) > 0);
    let button = bounds(cx, "phone-commands").center();
    tap(cx, button);
    let before = bounds(cx, "phone-plugin-5").center();
    swipe(cx, before);
    assert!(bounds(cx, "phone-plugin-5").center().y < before.y);
    swipe(cx, center);
    assert_eq!(scrolls.get(), 0);
}

#[gpui::test]
fn shell_sheet_keeps_grid_and_disclosure_separate(cx: &mut TestAppContext) {
    use cordis_ui::panel::{Item, PanelEvent, TextStyle};
    use gpui::AppContext;
    let (view, cx, events) = phone(cx);
    let presses = Rc::new(RefCell::new(Vec::new()));
    let sink = presses.clone();
    cx.update(|_, cx| {
        let panel = cx.new(|cx| {
            let mut p = crate::PanelView::new(None, cx);
            p.phone = true;
            p.shell_sheet = true;
            p.panel.rows = vec![
                vec![
                    Item::Header("Sessions".into()),
                    Item::Spacer,
                    Item::button("refresh", "arrow.clockwise", "Refresh"),
                ],
                vec![
                    Item::Text {
                        press: Some("work".into()),
                        text: "work".into(),
                        style: TextStyle::Body,
                        help: None,
                    },
                    Item::text("2 windows", TextStyle::Subtle),
                    Item::Spacer,
                    Item::button("expand", "chevron.right", "Windows"),
                    Item::button("end", "xmark", "End"),
                ],
                vec![Item::button("new", "plus", "New Session")],
            ];
            p
        });
        cx.subscribe(&panel, move |_, event: &PanelEvent, _| sink.borrow_mut().push(event.clone()))
            .detach();
        view.update(cx, |v, cx| {
            v.show_screen(Screen::Terminal, cx);
            v.phone.shell_panel = Some(panel);
            cx.notify();
        });
    });
    cx.run_until_parked();
    let card = bounds(cx, "phone-menu");
    let row = bounds(cx, "panel-row-1");
    assert!(row.size.height >= px(68.) && card.contains(&row.center()));
    assert!(card.top() > px(300.));
    assert!(cx.debug_bounds("panel-end").is_none());
    let expand = bounds(cx, "panel-expand");
    assert_eq!(expand.size.width, px(44.));
    tap(cx, expand.center());
    assert_eq!(&*presses.borrow(), &[PanelEvent::Press("expand".into())]);
    assert!(events.borrow().is_empty());
    cx.simulate_event(LongPressEvent {
        phase: TouchPhase::Started,
        position: row.center(),
        start_position: row.center(),
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("panel-end").is_some());
    let dismiss = bounds(cx, "phone-dismiss").center();
    tap(cx, dismiss);
    assert_eq!(&*events.borrow(), &[ChromeEvent::ClosePlugin]);
}

#[gpui::test]
fn tools_order_preserves_host_indices_and_moves_management_to_title(cx: &mut TestAppContext) {
    let (view, cx, seen) = phone(cx);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.accessories.resize(3, v.accessories[0].clone());
            for (i, (name, symbol)) in
                [("Ports", "network"), ("tmux", "rectangle.3.offgrid"), ("Files", "folder")]
                    .into_iter()
                    .enumerate()
            {
                let button = &mut v.accessories[i];
                button.name = name.into();
                button.symbol = symbol.into();
                button.shell = i == 1;
                button.status_meter = false;
            }
            let cmd = |id: &'static str| super::PhoneCommand {
                id,
                title: id.to_owned(),
                enabled: true,
                destructive: false,
            };
            v.phone.groups = vec![super::TerminalGroup {
                host: "atlas".into(),
                terminals: vec![super::TerminalChoice {
                    key: 1,
                    title: "shell".into(),
                    current: true,
                    offline: false,
                }],
            }];
            v.phone.commands = vec![vec![cmd("find"), cmd("renameTerminal")]];
            v.phone.new_terminal = Some(cmd("newTab"));
            v.show_screen(Screen::Terminal, cx);
        })
    });
    cx.run_until_parked();
    let trigger = bounds(cx, "phone-commands").center();
    tap(cx, trigger);
    let mut previous = trigger.y;
    for id in [
        "phone-plugin-1",
        "phone-plugin-2",
        "phone-plugin-0",
        "phone-command-find",
        "phone-command-newTab",
        "phone-tools-settings",
    ] {
        let button = bounds(cx, id);
        assert!(button.top() >= previous);
        assert_eq!(button.center().x, trigger.x);
        previous = button.bottom();
    }
    assert!(cx.debug_bounds("phone-command-renameTerminal").is_none());
    let files = bounds(cx, "phone-plugin-2").center();
    tap(cx, files);
    assert_eq!(&*seen.borrow(), &[ChromeEvent::Accessory(2)]);
    let title = bounds(cx, "phone-title").center();
    tap(cx, title);
    let rename = bounds(cx, "phone-command-renameTerminal").center();
    tap(cx, rename);
    assert_eq!(seen.borrow().last(), Some(&ChromeEvent::Command("renameTerminal")));
}
