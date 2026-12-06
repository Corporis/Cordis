use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Modifiers, TestAppContext, px, size};

use super::*;
use crate::paint::UI_ROW;

pub(super) fn sample() -> ChromeView {
    ChromeView {
        status_ribbons: Default::default(),
        workspace: Workspace::mac(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT),
        tabs: vec![Tab::new("localhost").selected(), Tab::new("zsh")],
        tab_scroll: TabScroll::default(),
        host: "localhost".to_owned(),
        hosts: vec![HostRow {
            name: "localhost".to_owned(),
            caption: "Local machine".to_owned(),
            live: true,
            current: true,
            shortcut: Some("⌃⌘1".into()),
            divider_above: false,
        }],
        presence: Presence::Live,
        host_open: false,
        settings_open: false,
        ink: Ink {
            text: 0xFFFFFF,
            subtle: 0xFFFFFF,
            separator: 0xFFFFFF,
            accent: 0x007AFF,
            surface: 0x1E1E1E,
            presence: 0x30D158,
            warning: 0xFF9F0A,
            danger: 0xFF453A,
            text_alpha: 0.85,
            subtle_alpha: 0.55,
            separator_alpha: 0.10,
        },
        glass: false,
        glass_opacity: 1.0,
        symbols: None,
        mark: None,
        route: None,
        renaming: None,
        finding: None,
        accessories: vec![AccessoryButton {
            symbol: "network".into(),
            name: "Ports".into(),
            showing: false,
            segments: Vec::new(),
            status_meter: false,
            ribbon_size: None,
            ribbon_sweep: false,
            ribbon_transition: false,
            ribbon_idle_color: None,
            ribbon_pulses: Vec::new(),
            hidden: false,
            leading: false,
            shell: false,
        }],
        picker: Picker::default(),
        dragging: Dragging::default(),
        notes: Notes::default(),
        phone: Default::default(),
    }
}

fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}

fn scroll(cx: &mut gpui::VisualTestContext, at: gpui::Point<gpui::Pixels>, x: f32, y: f32) {
    cx.simulate_event(gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(x), px(y))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    cx.run_until_parked();
}

#[test]
fn over_glass_the_bars_leave_the_backdrop_showing() {
    let opaque = sample();
    assert_eq!(opaque.bar_fill(), paint(opaque.ink.surface, 1.0));
    let glass = ChromeView { glass: true, glass_opacity: 0.5, ..sample() };
    assert_eq!(glass.bar_fill().a, 0.0);
}

#[test]
fn over_glass_a_popover_is_the_windows_material() {
    let opaque = sample();
    assert_eq!(opaque.popover_fill(), paint(opaque.ink.surface, 1.0));
    let glass = ChromeView { glass: true, glass_opacity: 0.5, ..sample() };
    assert_eq!(glass.popover_fill(), paint(glass.ink.surface, 0.5));
}

/// A terminal that came through a jump host or a tunnel says so after the
/// host's name; one that came by the address shows nothing extra.
#[gpui::test]
fn the_host_bar_marks_a_route_that_was_not_the_address(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| sample());
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("host-route").is_none());

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.route = Some("Through tunnel box.tunnel.example".to_owned());
            cx.notify();
        });
    });
    cx.run_until_parked();
    let mark = cx.debug_bounds("host-route").expect("the route's mark");
    let host = cx.debug_bounds("host").expect("the host button");
    assert!(host.contains(&mark.origin), "inside the host button: {mark:?} in {host:?}");
}

#[gpui::test]
fn chrome_clicks_are_events_for_the_host(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| ChromeView {
        mark: Some(Mark::Disconnected),
        presence: Presence::Down,
        ..sample()
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ChromeEvent, _| sink.borrow_mut().push(event.clone()))
            .detach();
    });

    let tab = cx.debug_bounds("tab-1").expect("tab");
    let drag = cx.debug_bounds("titlebar-drag").expect("drag");
    assert!(drag.origin.x >= tab.origin.x + tab.size.width, "drag {drag:?} covers tab {tab:?}");

    click(cx, "tab-1");
    click(cx, "new-tab");
    click(cx, "reconnect");
    // An unselected tab's close box is hidden until hovered, and still closes.
    click(cx, "close-1");
    click(cx, "close-0");
    // A middle click on a chip closes it too.
    let chip = cx.debug_bounds("tab-1").expect("tab");
    cx.simulate_mouse_down(chip.center(), gpui::MouseButton::Middle, Modifiers::default());
    cx.simulate_mouse_up(chip.center(), gpui::MouseButton::Middle, Modifiers::default());
    cx.run_until_parked();
    click(cx, "host");
    cx.update(|_, cx| assert!(view.read(cx).host_open));
    let painted = cx.debug_bounds("host-picker").expect("host picker");
    let frame = host_picker_frame(Chrome::WINDOW_HEIGHT, &sample().hosts).expect("frame");
    assert_eq!(painted.origin.x, px(frame.x));
    assert_eq!(painted.origin.y, px(frame.y));
    assert_eq!(painted.size.width, px(frame.width));
    assert_eq!(painted.size.height, px(frame.height));
    click(cx, "host-row-0");
    cx.update(|_, cx| assert!(!view.read(cx).host_open));
    click(cx, "host");
    click(cx, "add-host");
    cx.update(|_, cx| assert!(!view.read(cx).host_open));
    click(cx, "host");
    click(cx, "manage-hosts");
    click(cx, "accessory");
    click(cx, "settings");

    assert_eq!(
        *seen.borrow(),
        [
            ChromeEvent::Select(1),
            ChromeEvent::NewTab,
            ChromeEvent::Reconnect,
            ChromeEvent::Close(1),
            ChromeEvent::Close(0),
            ChromeEvent::Close(1),
            ChromeEvent::PickHost(0),
            ChromeEvent::AddHost,
            ChromeEvent::ManageHosts,
            ChromeEvent::Accessory(0),
            ChromeEvent::Settings,
        ]
    );
    // The view changed nothing the host owns.
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.tabs, sample().tabs);
        assert!(!view.settings_open);
    });
}

/// The host says which side a button sits on: a plain toggle moved to the
/// leading group is drawn beside the host, not beside Settings.
#[gpui::test]
fn a_leading_toggle_sits_beside_the_host(cx: &mut TestAppContext) {
    let place = |leading: bool, cx: &mut TestAppContext| {
        let (_, cx) = cx.add_window_view(move |_, _| {
            let mut chrome = sample();
            chrome.accessories[0].leading = leading;
            chrome
        });
        cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
        cx.run_until_parked();
        let host = cx.debug_bounds("host").expect("host");
        let button = cx.debug_bounds("accessory").expect("toggle");
        (host, button)
    };
    let (host, beside) = place(true, cx);
    assert_eq!(beside.origin.x, host.origin.x + host.size.width + px(Chrome::SPACE_GROUP));
    let (_, trailing) = place(false, cx);
    assert!(trailing.origin.x > beside.origin.x + px(Chrome::WINDOW_WIDTH / 2.0));
}

#[gpui::test]
fn status_meter_reports_its_painted_anchor_beside_the_host(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.accessories[0].status_meter = true;
        chrome.accessories[0].leading = true;
        chrome.accessories[0].ribbon_size = Some((31.0, 7.0));
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let event = Rc::new(RefCell::new(None));
    let sink = event.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ChromeEvent, _| {
            *sink.borrow_mut() = Some(event.clone());
        })
        .detach();
    });
    let host = cx.debug_bounds("host").expect("host");
    let lamp = cx.debug_bounds("accessory").expect("status meter");
    assert_eq!(lamp.origin.x, host.origin.x + host.size.width + px(Chrome::SPACE_GROUP));
    assert_eq!(lamp.size.width, px(35.0));
    click(cx, "accessory");
    assert_eq!(
        *event.borrow(),
        Some(ChromeEvent::StatusAccessory(
            0,
            Rect {
                x: f32::from(lamp.origin.x),
                y: f32::from(lamp.origin.y),
                width: 35.0,
                height: f32::from(lamp.size.height),
            }
        ))
    );
}

#[gpui::test]
fn a_long_host_list_scrolls_without_moving_its_actions(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.hosts.resize(32, chrome.hosts[0].clone());
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_MIN_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let selected = Rc::new(RefCell::new(None));
    let sink = selected.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ChromeEvent, _| {
            if let ChromeEvent::PickHost(index) = event {
                *sink.borrow_mut() = Some(*index);
            }
        })
        .detach();
    });

    click(cx, "host");
    let rows = cx.debug_bounds("host-picker-rows").unwrap();
    let footer = cx.debug_bounds("manage-hosts").unwrap();
    assert_eq!(rows.size.height, px(8.0 * UI_ROW));
    scroll(cx, rows.center(), 0.0, -1000.0);
    assert_eq!(cx.debug_bounds("manage-hosts").unwrap(), footer);
    let last = cx.debug_bounds("host-row-31").unwrap();
    assert!(rows.contains(&last.center()));
    click(cx, "host-row-31");
    assert_eq!(*selected.borrow(), Some(31));
}

#[gpui::test]
fn a_long_tab_strip_keeps_the_add_button_inside_the_window(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace.width = Chrome::WINDOW_MIN_WIDTH;
        chrome.tabs.resize(20, Tab::new("A terminal with a long title"));
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_MIN_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let tabs = cx.debug_bounds("horizontal-tabs").unwrap();
    let add = cx.debug_bounds("new-tab").unwrap();
    assert!(tabs.right() <= add.left());
    assert!(add.right() <= px(Chrome::WINDOW_MIN_WIDTH));
    scroll(cx, tabs.center(), -5000.0, 0.0);
    assert!(tabs.contains(&cx.debug_bounds("tab-19").unwrap().center()));
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.tabs[0].selected = false;
            view.tabs[2].selected = true;
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(tabs.contains(&cx.debug_bounds("tab-2").unwrap().center()));
}

#[gpui::test]
fn a_rename_submits_on_return_and_cancels_on_escape(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| sample());
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ChromeEvent, _| sink.borrow_mut().push(event.clone()))
            .detach();
    });

    cx.update(|window, cx| view.update(cx, |view, cx| view.begin_rename(1, "zsh", window, cx)));
    cx.run_until_parked();
    // The seed is selected, so typing replaces it.
    cx.simulate_input("logs");
    cx.simulate_keystrokes("backspace enter");
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.begin_rename(0, "localhost", window, cx))
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    assert_eq!(
        *seen.borrow(),
        [ChromeEvent::Renamed(1, "log".into()), ChromeEvent::RenameCancelled]
    );
    cx.update(|_, cx| assert!(view.read(cx).renaming.is_none()));
}

/// A chip closed to the left moves the one being renamed; its name must
/// not land on the neighbour that took its place.
#[gpui::test]
fn a_rename_follows_its_chip_or_ends_with_it(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| sample());
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ChromeEvent, _| sink.borrow_mut().push(event.clone()))
            .detach();
    });

    cx.update(|window, cx| view.update(cx, |view, cx| view.begin_rename(1, "zsh", window, cx)));
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.tabs.remove(0);
            view.move_rename(Some(0), cx);
        })
    });
    cx.simulate_input("logs");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(*seen.borrow(), [ChromeEvent::Renamed(0, "logs".into())]);

    cx.update(|window, cx| view.update(cx, |view, cx| view.begin_rename(0, "zsh", window, cx)));
    cx.run_until_parked();
    cx.update(|_, cx| view.update(cx, |view, cx| view.move_rename(None, cx)));
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).renaming.is_none()));
    assert_eq!(seen.borrow().len(), 1);
}

fn record(
    view: &Entity<ChromeView>,
    cx: &mut gpui::VisualTestContext,
) -> Rc<RefCell<Vec<ChromeEvent>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(view, move |_, event: &ChromeEvent, _| sink.borrow_mut().push(event.clone()))
            .detach();
    });
    seen
}

fn drag(
    cx: &mut gpui::VisualTestContext,
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
) {
    let none = Modifiers::default();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, none);
    let middle = gpui::point((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
    for point in [middle, to] {
        cx.simulate_mouse_move(point, Some(gpui::MouseButton::Left), none);
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, none);
    cx.run_until_parked();
}

fn opened(cx: &mut TestAppContext) -> (Entity<ChromeView>, &mut gpui::VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, _| sample());
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    (view, cx)
}

/// `TabDrag`: a chip onto another chip's near half reorders; onto the
/// terminal, the host is asked to split where it landed.
#[gpui::test]
fn a_dragged_chip_reorders_or_lands_on_the_terminal(cx: &mut TestAppContext) {
    let (view, cx) = opened(cx);
    let seen = record(&view, cx);
    let first = cx.debug_bounds("tab-0").expect("tab 0");
    let second = cx.debug_bounds("tab-1").expect("tab 1");
    let near = gpui::point(first.origin.x + px(2.0), first.center().y);
    drag(cx, second.center(), near);
    let canvas = gpui::point(px(400.0), px(300.0));
    drag(cx, second.center(), canvas);
    assert_eq!(
        *seen.borrow(),
        [
            ChromeEvent::Reorder { from: 1, to: 0, before: true },
            ChromeEvent::DropOnCanvas { from: 1, x: 400.0, y: 300.0 },
        ]
    );
    cx.update(|_, cx| assert_eq!(view.read(cx).tabs, sample().tabs));
}

/// `SideColumn`: the inspector's edge sets its width, inside its range.
#[gpui::test]
fn the_inspector_edge_drags_its_width(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace.inspector = true;
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let seen = record(&view, cx);
    let edge = cx.debug_bounds("column-trailing").expect("edge");
    drag(cx, edge.center(), gpui::point(px(700.5), edge.center().y));
    let last = seen.borrow().last().cloned();
    assert_eq!(last, Some(ChromeEvent::ColumnWidth { side: Side::Trailing, width: 399.0 }));
}

/// `TitlebarPress`: a second press is the system's double click. (The
/// first moves the window, which the test platform cannot do.)
#[gpui::test]
fn a_double_click_on_the_titlebar_is_the_hosts(cx: &mut TestAppContext) {
    let (view, cx) = opened(cx);
    let seen = record(&view, cx);
    let strip = cx.debug_bounds("titlebar-drag").expect("strip").center();
    let press = |click_count| gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position: strip,
        modifiers: Modifiers::default(),
        click_count,
        first_mouse: false,
    };
    cx.simulate_event(press(2));
    cx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position: strip,
        modifiers: Modifiers::default(),
        click_count: 2,
    });
    cx.run_until_parked();
    assert_eq!(*seen.borrow(), [ChromeEvent::TitlebarDoubleClick]);
}

/// A press outside the open picker closes it, as a popover does; the
/// cluster's own press still toggles it, and is not a close then a reopen.
#[gpui::test]
fn a_press_outside_the_host_picker_closes_it(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.hosts.push(HostRow {
            name: "lab".into(),
            caption: "me@lab".into(),
            live: false,
            current: false,
            shortcut: None,
            divider_above: false,
        });
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let seen = record(&view, cx);
    click(cx, "host");
    cx.update(|_, cx| assert!(view.read(cx).host_open));
    // The middle of the window: the terminal, nowhere near the picker.
    let middle = gpui::point(px(Chrome::WINDOW_WIDTH * 0.75), px(Chrome::WINDOW_HEIGHT / 2.0));
    cx.simulate_click(middle, Modifiers::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert!(!view.read(cx).host_open, "closed by the press outside"));
    assert_eq!(*seen.borrow(), [ChromeEvent::HostPickerClosed]);
    click(cx, "host");
    click(cx, "host");
    cx.update(|_, cx| assert!(!view.read(cx).host_open, "the cluster closes what it opened"));
    assert_eq!(*seen.borrow(), [ChromeEvent::HostPickerClosed, ChromeEvent::HostPickerClosed]);
}

/// `HostPicker`: a query narrows the list, the arrows move the highlight,
/// Return chooses it and Escape closes.
#[gpui::test]
fn the_host_picker_finds_and_chooses_from_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        for name in ["lab", "gpu", "lab-2"] {
            chrome.hosts.push(HostRow {
                name: name.into(),
                caption: format!("me@{name}"),
                live: false,
                current: false,
                shortcut: None,
                divider_above: name == "lab",
            });
        }
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let seen = record(&view, cx);
    click(cx, "host");
    cx.simulate_input("lab");
    cx.run_until_parked();
    assert!(cx.debug_bounds("host-row-2").is_none(), "gpu is filtered out");
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    click(cx, "host");
    cx.simulate_keystrokes("ctrl-n escape");
    cx.run_until_parked();
    assert_eq!(*seen.borrow(), [ChromeEvent::PickHost(3), ChromeEvent::HostPickerClosed]);
    cx.update(|_, cx| assert!(!view.read(cx).host_open));
}

/// `PluginNoteStack`: newest on top at the top right, dismissed by its ✕,
/// and a click opens the plugin.
#[gpui::test]
fn notes_stack_at_the_top_right_and_open_their_plugin(cx: &mut TestAppContext) {
    let (view, cx) = opened(cx);
    let seen = record(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            for title in ["Forwarded 8080", "Session ended"] {
                let note = Note {
                    source: "Ports".into(),
                    title: title.into(),
                    body: String::new(),
                    plugin: "ports".into(),
                    activation: Some(format!("port-{title}")),
                };
                view.post_note(note, cx);
            }
        })
    });
    cx.run_until_parked();
    let painted = cx.debug_bounds("notes").expect("notes");
    let frame = cx.update(|_, cx| notes_frame(Chrome::WINDOW_WIDTH, &view.read(cx).notes)).unwrap();
    assert_eq!(painted.origin.x, px(frame.x));
    assert_eq!(painted.origin.y, px(frame.y));
    assert_eq!(painted.size.height, px(frame.height));
    click(cx, "dismiss-note-0");
    click(cx, "note-0");
    assert_eq!(
        *seen.borrow(),
        [ChromeEvent::OpenNote("ports".into(), Some("port-Forwarded 8080".into()))]
    );
    cx.update(|_, cx| assert!(view.read(cx).notes.is_empty()));
}

/// The find field reports as it is typed; Return goes on to the next match,
/// older, and Escape puts the bar back.
#[gpui::test]
fn find_reports_as_typed_and_ends_on_escape(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| sample());
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ChromeEvent, _| sink.borrow_mut().push(event.clone()))
            .detach();
    });

    cx.update(|window, cx| view.update(cx, |view, cx| view.begin_find("", window, cx)));
    cx.run_until_parked();
    cx.simulate_input("ab");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|_, cx| view.update(cx, |view, cx| view.set_find_count(Some((2, 5)), cx)));
    cx.update(|_, cx| {
        assert_eq!(view.read(cx).finding.as_ref().and_then(|finding| finding.count), Some((2, 5)))
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    assert_eq!(
        *seen.borrow(),
        [
            ChromeEvent::Find("a".into()),
            ChromeEvent::Find("ab".into()),
            ChromeEvent::FindStep { older: true },
            ChromeEvent::FindEnded,
        ]
    );
    cx.update(|_, cx| assert!(view.read(cx).finding.is_none()));
}
