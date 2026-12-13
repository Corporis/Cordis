use std::cell::RefCell;
use std::rc::Rc;

#[cfg(windows)]
use gpui::Bounds;
use gpui::{Modifiers, Pixels, TestAppContext, px, size};

use super::*;

/// The app's style with `ink` for its chrome and `glass` for its window.
pub(super) fn tokens(ink: Ink, glass: Option<f32>) -> crate::Tokens {
    crate::Tokens { chrome: ink, glass, ..crate::Tokens::plain(true) }
}

/// Sets the app's style, as the host does when the theme changes.
pub(super) fn set_style(ink: Ink, glass: Option<f32>, cx: &mut gpui::App) {
    crate::AppTokens::set(tokens(ink, glass), cx);
}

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
            shortcut: Some("Ctrl+Alt+1".into()),
            divider_above: false,
        }],
        presence: Presence::Live,
        host_open: false,
        settings_open: false,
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
        picker_window: false,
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

/// The open chrome is drawn in the app's style, read as it renders: a
/// theme chosen while it is open repaints its bars.
#[gpui::test]
fn the_open_chrome_repaints_in_the_style_the_app_tokens_carry(cx: &mut TestAppContext) {
    let classic = Ink::for_dark(true).on(0x1E1E1E);
    let (_, cx) = cx.add_window_view(move |_, cx| {
        set_style(classic, None, cx);
        crate::follow_style(cx);
        sample()
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    let filled = |cx: &mut gpui::VisualTestContext, surface: u32| {
        cx.run_until_parked();
        cx.update(|window, _| {
            let bar = gpui::point(px(Chrome::WINDOW_WIDTH / 2.0), px(Chrome::WINDOW_HEIGHT - 2.0))
                .scale(window.scale_factor());
            window.painted_quads().iter().any(|quad| {
                quad.background.as_solid() == Some(paint(surface, 1.0).into())
                    && quad.bounds.contains(&bar)
            })
        })
    };
    assert!(filled(cx, classic.surface));
    let soft = Ink::for_dark(false).on(0xF7F8FA);
    cx.update(|_, cx| set_style(soft, None, cx));
    assert!(filled(cx, soft.surface) && !filled(cx, classic.surface));
}

#[gpui::test]
fn over_glass_the_bars_leave_the_backdrop_showing(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let chrome = sample();
        let ink = Ink::for_dark(true);
        set_style(ink, None, cx);
        assert_eq!(chrome.bar_fill(cx), paint(ink.surface, 1.0));
        let mut apple = tokens(ink, Some(0.5));
        apple.style = apple.style.with_platform(cordis_ui::PlatformStyle::APPLE);
        crate::AppTokens::set(apple, cx);
        assert_eq!(chrome.bar_fill(cx).a, 0.0);
        assert_eq!(chrome.chrome_ink(cx), ink, "Mac-style chrome keeps its usual ink");
    });
}

#[gpui::test]
fn fluent_glass_lifts_text_independently_of_caption_buttons(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let glass = sample();
        let set_fluent = |ink, opacity, cx: &mut App| {
            let mut fluent = tokens(ink, opacity);
            fluent.style = fluent.style.with_platform(cordis_ui::PlatformStyle::FLUENT);
            crate::AppTokens::set(fluent, cx);
        };
        for dark in [true, false] {
            let ink = Ink::for_dark(dark);
            set_fluent(ink, Some(0.5), cx);
            let translucent = glass.chrome_ink(cx);
            assert!((glass.bar_fill(cx).a - 0.54).abs() < 0.001);
            assert!(matches!(glass.selected_tab_fill(cx), SelectedTabFill::Backdrop(_)));
            set_fluent(ink, Some(0.8), cx);
            let tinted = glass.chrome_ink(cx);
            assert!(
                translucent.text_alpha > tinted.text_alpha && tinted.text_alpha > ink.text_alpha
            );
            assert!(
                translucent.subtle_alpha > tinted.subtle_alpha
                    && tinted.subtle_alpha > ink.subtle_alpha
            );
            assert!(translucent.text_alpha > translucent.subtle_alpha);
            assert_eq!(translucent.surface, ink.surface);
            assert_eq!(translucent.separator_alpha, ink.separator_alpha);
            set_fluent(ink, None, cx);
            assert_eq!(glass.chrome_ink(cx), ink);
        }

        let contrast = Ink {
            contrast: Some(Contrast {
                selection: 0x0080ff,
                selected_text: 0xffffff,
                disabled: 0x808080,
            }),
            ..Ink::for_dark(true)
        };
        set_fluent(contrast, Some(0.5), cx);
        assert_eq!(glass.chrome_ink(cx), contrast, "system contrast keeps its own ink");
    });
}

#[gpui::test]
fn over_glass_a_popover_is_a_card_in_the_window(cx: &mut TestAppContext) {
    use crate::menu::{Layer, surface_fill};
    cx.update(|cx| {
        let chrome = sample();
        let ink = Ink::for_dark(true);
        set_style(ink, None, cx);
        assert_eq!(chrome.popover_fill(cx), paint(ink.surface, 1.0));
        set_style(ink, Some(0.5), cx);
        assert_eq!(chrome.popover_fill(cx), surface_fill(&tokens(ink, Some(0.5)), Layer::InWindow));
    });
}

/// The picker's rows are a menu's: one highlight in the theme's accent, which the pointer
/// moves as the arrows do, and no second one under a pointer the keyboard left.
#[gpui::test]
fn the_host_picker_has_one_highlight_for_the_pointer_and_the_keys(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        let lab =
            HostRow { name: "lab".into(), caption: "me@lab".into(), ..chrome.hosts[0].clone() };
        chrome.hosts.push(lab);
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    click(cx, "host");
    let lit = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
        let row = cx.debug_bounds(selector).expect("row");
        cx.update(|window, _| {
            let fill = paint(Ink::for_dark(true).highlight().0, 1.0);
            let center = row.center().scale(window.scale_factor());
            window.painted_quads().iter().any(|quad| {
                quad.background.as_solid() == Some(fill.into()) && quad.bounds.contains(&center)
            })
        })
    };
    assert!(lit(cx, "host-row-0") && !lit(cx, "host-row-1"));
    let second = cx.debug_bounds("host-row-1").expect("second row");
    cx.simulate_mouse_move(second.center(), None, Modifiers::default());
    cx.run_until_parked();
    assert!(!lit(cx, "host-row-0") && lit(cx, "host-row-1"));
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    assert!(lit(cx, "host-row-0") && !lit(cx, "host-row-1"));
}

#[cfg(windows)]
#[gpui::test]
fn the_glass_host_picker_keeps_the_keyboard_highlight_under_the_pointer(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace = Workspace::windows(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT);
        chrome.hosts.push(HostRow {
            name: "Lab".into(),
            caption: "me@lab".into(),
            live: false,
            current: false,
            shortcut: None,
            divider_above: true,
        });
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    for dark in [true, false] {
        let ink = Ink::for_dark(dark);
        cx.update(|window, cx| {
            set_style(ink, Some(0.5), cx);
            view.update(cx, |chrome, cx| {
                chrome.open_host_picker(window, cx);
            });
        });
        for scale in [1.0, 1.25, 1.5] {
            cx.update(|window, _| window.set_scale_factor(scale));
            cx.simulate_keystrokes("home");
            cx.run_until_parked();
            let first = cx.debug_bounds("host-row-0").unwrap();
            let second = cx.debug_bounds("host-row-1").unwrap();
            cx.simulate_mouse_move(first.center(), None, Modifiers::default());
            cx.run_until_parked();
            let expect_highlight = |cx: &mut gpui::VisualTestContext,
                                    selected: Bounds<Pixels>,
                                    other: Bounds<Pixels>| {
                cx.update(|window, _| {
                    let fill = paint(ink.highlight().0, 1.0);
                    let lit = |row: Bounds<Pixels>| {
                        let point = row.center().scale(scale);
                        window.painted_quads().iter().any(|quad| {
                            quad.background.as_solid() == Some(fill.into())
                                && quad.bounds.contains(&point)
                                && quad.content_mask.bounds.contains(&point)
                        })
                    };
                    assert!(
                        lit(selected) && !lit(other),
                        "one keyboard highlight with dark={dark} and scale={scale}"
                    );
                });
            };
            expect_highlight(cx, first, second);
            cx.simulate_keystrokes("down");
            cx.run_until_parked();
            expect_highlight(cx, second, first);
        }
    }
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
fn windows_caption_buttons_are_beside_tabs_and_outside_the_drag_area(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| ChromeView {
        workspace: Workspace::windows(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT),
        ..sample()
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();

    let tab = cx.debug_bounds("tab-0").unwrap();
    let menu = cx.debug_bounds("app-menu").unwrap();
    let drag = cx.debug_bounds("titlebar-drag").unwrap();
    let minimize = cx.debug_bounds("caption-minimize").unwrap();
    let maximize = cx.debug_bounds("caption-maximize").unwrap();
    let close = cx.debug_bounds("caption-close").unwrap();
    assert!(menu.right() <= tab.left());
    assert!(drag.origin.x >= tab.origin.x + tab.size.width);
    assert_eq!(drag.origin.x + drag.size.width, minimize.origin.x);
    assert_eq!(minimize.origin.x + minimize.size.width, maximize.origin.x);
    assert_eq!(maximize.origin.x + maximize.size.width, close.origin.x);
    assert_eq!(close.origin.x + close.size.width, px(Chrome::WINDOW_WIDTH));
    assert_eq!(close.size.height, px(Chrome::TAB));

    let opened = Rc::new(RefCell::new(Vec::new()));
    let received = Rc::clone(&opened);
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ChromeEvent, _| {
            received.borrow_mut().push(event.clone());
        })
        .detach();
    });
    click(cx, "app-menu");
    assert_eq!(*opened.borrow(), [ChromeEvent::AppMenu]);
}

#[gpui::test]
fn fullscreen_windows_use_the_caption_space_for_overflowing_tabs(cx: &mut TestAppContext) {
    let width = Chrome::WINDOWS_MIN_WIDTH;
    let height = Chrome::WINDOWS_MIN_HEIGHT;
    let (view, cx) = cx.add_window_view(move |_, _| {
        let mut chrome = sample();
        chrome.workspace = Workspace::windows(width, height);
        chrome.tabs.resize(20, Tab::new("A terminal with a long title"));
        chrome
    });
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();

    let windowed = cx.debug_bounds("horizontal-tabs").unwrap();
    assert!(cx.debug_bounds("tabs-menu").is_some());
    for fullscreen in [true, false] {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.workspace.fullscreen = fullscreen;
                cx.notify();
            });
        });
        cx.run_until_parked();

        assert!(cx.debug_bounds("app-menu").is_some());
        assert!(cx.debug_bounds("new-tab").is_some());
        let overflow = cx.debug_bounds("tabs-menu").unwrap();
        let tabs = cx.debug_bounds("horizontal-tabs").unwrap();
        if fullscreen {
            assert!(cx.debug_bounds("caption-close").is_none());
            assert!(cx.debug_bounds("titlebar-drag").is_none());
            assert_eq!(overflow.right(), px(width));
            let gained = 3.0 * Chrome::CAPTION_BUTTON_WIDTH + Chrome::WINDOWS_DRAG_WIDTH;
            assert!((tabs.size.width - windowed.size.width - px(gained)).abs() < px(0.1));
        } else {
            assert_eq!(cx.debug_bounds("caption-close").unwrap().right(), px(width));
            assert!(cx.debug_bounds("titlebar-drag").is_some());
            assert_eq!(tabs, windowed);
        }
    }
}

#[gpui::test]
fn contrast_themes_mark_the_active_tab_and_status_button(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| ChromeView {
        workspace: Workspace::windows(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT),
        settings_open: true,
        ..sample()
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("contrast-tab-rule").is_none());
    assert!(cx.debug_bounds("contrast-selection-outline").is_none());

    cx.update(|_, cx| {
        let contrast =
            Some(Contrast { selection: 0xD6F550, selected_text: 0x201000, disabled: 0xBBBBBB });
        set_style(Ink { contrast, ..Ink::for_dark(true) }, None, cx);
        view.update(cx, |_, cx| cx.notify());
    });
    cx.run_until_parked();
    let tab = cx.debug_bounds("tab-0").unwrap();
    let marker = cx.debug_bounds("contrast-tab-rule").unwrap();
    assert_eq!(marker.bottom(), tab.bottom());
    assert_eq!(marker.size.height, px(Chrome::RULE));
    let settings = cx.debug_bounds("settings").unwrap();
    let outline = cx.debug_bounds("contrast-selection-outline").unwrap();
    assert_eq!(settings.center(), outline.center());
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
    assert_eq!(rows.size.height, px(8.0 * crate::menu::MENU_ROW));
    scroll(cx, rows.center(), 0.0, -1000.0);
    assert_eq!(cx.debug_bounds("manage-hosts").unwrap(), footer);
    let last = cx.debug_bounds("host-row-31").unwrap();
    assert!(rows.contains(&last.center()));
    click(cx, "host-row-31");
    assert_eq!(*selected.borrow(), Some(31));
}

#[gpui::test]
fn horizontal_tabs_fit_their_titles_and_shrink_to_share_the_strip(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.tabs = vec![
            Tab::new("sh").selected(),
            Tab::new("integration tests"),
            Tab { waiting: true, ..Tab::new("production logs ".repeat(10)) },
        ];
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let short = cx.debug_bounds("tab-chip-0").unwrap().size.width;
    let medium = cx.debug_bounds("tab-chip-1").unwrap().size.width;
    let long = cx.debug_bounds("tab-chip-2").unwrap().size.width;
    assert!(short < medium && medium < long, "{short:?}, {medium:?}, {long:?}");
    assert_eq!(long, px(Chrome::TAB_MAX_WIDTH));

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.width = Chrome::WINDOW_MIN_WIDTH;
            let unread = view.tabs[2].clone();
            view.tabs.resize(6, unread);
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_MIN_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let chip = cx.debug_bounds("tab-chip-2").unwrap();
    assert!(chip.size.width >= px(Chrome::TAB_MIN_WIDTH) && chip.size.width < long);
    let close = cx.debug_bounds("close-2").unwrap();
    assert_eq!(close.size.width, px(Chrome::ICON));
    assert!(close.right() <= chip.right());
    let strip = cx.debug_bounds("horizontal-tabs").unwrap();
    assert!(cx.debug_bounds("tab-chip-5").unwrap().right() <= strip.right());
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
    assert!(cx.debug_bounds("tabs-menu").is_none());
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
fn narrow_windows_keep_the_window_buttons_and_status_controls_on_screen(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace =
            Workspace::windows(Chrome::WINDOWS_MIN_WIDTH, Chrome::WINDOWS_MIN_HEIGHT);
        chrome.workspace.placement = Placement::Vertical;
        chrome.workspace.inspector = true;
        chrome.tabs.resize(20, Tab::new("A terminal with a long title"));
        chrome.tabs[0].selected = false;
        chrome.tabs[19].selected = true;
        chrome.host = "a-lab-host-with-a-long-name.dev.example".repeat(4);
        chrome.accessories.resize(18, chrome.accessories[0].clone());
        for accessory in chrome.accessories.iter_mut().take(4) {
            accessory.leading = true;
        }
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOWS_MIN_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();

    let strip = cx.debug_bounds("horizontal-tabs").unwrap();
    assert!(cx.debug_bounds("vertical-tabs").is_none());
    assert!(strip.contains(&cx.debug_bounds("tab-19").unwrap().center()));
    let add_tab = cx.debug_bounds("new-tab").unwrap();
    let drag = cx.debug_bounds("titlebar-drag").unwrap();
    assert!(add_tab.right() <= drag.left());
    assert!(drag.size.width >= px(Chrome::WINDOWS_DRAG_WIDTH));
    let close = cx.debug_bounds("caption-close").unwrap();
    assert_eq!(close.right(), px(Chrome::WINDOWS_MIN_WIDTH));

    let host = cx.debug_bounds("host").unwrap();
    let settings = cx.debug_bounds("settings").unwrap();
    assert!(host.right() < settings.left());
    assert_eq!(settings.right(), px(Chrome::WINDOWS_MIN_WIDTH - Chrome::SPACE_INSET));

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.width = Chrome::WINDOW_WIDTH;
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();
    let column = cx.debug_bounds("vertical-tabs").unwrap();
    assert!(cx.debug_bounds("horizontal-tabs").is_none());
    assert!(column.contains(&cx.debug_bounds("tab-19").unwrap().center()));
}

#[gpui::test]
fn narrow_windows_keep_search_and_status_actions_on_screen(cx: &mut TestAppContext) {
    let width = Chrome::WINDOWS_MIN_WIDTH;
    let height = Chrome::WINDOWS_MIN_HEIGHT;
    let (view, cx) = cx.add_window_view(move |_, _| {
        let mut chrome = sample();
        chrome.workspace = Workspace::windows(width, height);
        chrome.mark = Some(Mark::Disconnected);
        chrome.accessories.resize(18, chrome.accessories[0].clone());
        chrome
    });
    cx.simulate_resize(size(px(width), px(height)));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.begin_find("notes", window, cx);
            view.set_find_count(Some((usize::MAX - 1, usize::MAX)), cx);
        });
    });
    cx.run_until_parked();

    let full = cx.debug_bounds("find-field").unwrap().size.width;
    let events = record(&view, cx);
    for (narrow, scale) in [(360.5, 1.25), (320.0, 1.5), (280.0, 2.0)] {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.workspace.width = narrow;
                cx.notify();
            });
        });
        cx.simulate_resize(size(px(narrow), px(height)));
        cx.simulate_scale_factor_change(scale);
        cx.run_until_parked();
        assert_eq!(cx.update(|window, _| window.scale_factor()), scale);

        assert!(cx.debug_bounds("host").is_none());
        let field = cx.debug_bounds("find-field").unwrap();
        let older = cx.debug_bounds("find-older").unwrap();
        let end = cx.debug_bounds("find-end").unwrap();
        let reconnect = cx.debug_bounds("reconnect").unwrap();
        let more = cx.debug_bounds("status-more").unwrap();
        let settings = cx.debug_bounds("settings").unwrap();
        assert!(field.size.width < full && field.size.width >= px(48.0), "{field:?}");
        assert!(field.right() <= older.left() && older.right() <= end.left());
        assert!(end.right() <= reconnect.left() && reconnect.right() <= more.left());
        assert!(more.right() <= settings.left());
        let right = cx.update(|window, _| window.pixel_snap(px(narrow - Chrome::SPACE_INSET)));
        assert_eq!(settings.right(), right);
        let tabs = cx.debug_bounds("horizontal-tabs").unwrap();
        let minimize = cx.debug_bounds("caption-minimize").unwrap();
        let close = cx.debug_bounds("caption-close").unwrap();
        let edge = cx.update(|window, _| window.pixel_snap(px(narrow)));
        assert!(
            tabs.right() <= minimize.left() && close.right() <= edge + px(scale.recip()),
            "width {narrow} at {scale}x: tabs={tabs:?}, minimize={minimize:?}, close={close:?}, edge={edge:?}",
        );
        click(cx, "status-more");
        assert!(matches!(
            events.borrow_mut().pop(),
            Some(ChromeEvent::StatusOverflow { anchor, .. })
                if px(anchor.x) == more.left() && px(anchor.y) == more.top()
        ));
    }

    click(cx, "find-older");
    click(cx, "reconnect");
    click(cx, "status-more");
    click(cx, "settings");
    let more = cx.debug_bounds("status-more").unwrap();
    assert!(matches!(
        events.borrow().as_slice(),
        [
            ChromeEvent::FindStep { older: true },
            ChromeEvent::Reconnect,
            ChromeEvent::StatusOverflow { anchor, .. },
            ChromeEvent::Settings
        ] if px(anchor.x) == more.left() && px(anchor.y) == more.top()
    ));
}

#[gpui::test]
fn narrow_windows_align_settings_and_overflow_beside_a_routed_host(cx: &mut TestAppContext) {
    let narrow = Chrome::WINDOWS_MIN_WIDTH;
    let height = Chrome::WINDOWS_MIN_HEIGHT;
    let (view, cx) = cx.add_window_view(move |_, _| {
        let mut chrome = sample();
        chrome.workspace = Workspace::windows(narrow, height);
        chrome.host = "a-lab-host-with-a-long-name.dev.example".repeat(4);
        chrome.route = Some("Through a jump host".into());
        chrome.mark = Some(Mark::Disconnected);
        let mut meter = chrome.accessories[0].clone();
        meter.name = "Activity".into();
        meter.status_meter = true;
        meter.ribbon_size = Some((108.0, 7.0));
        chrome.accessories.insert(0, meter);
        chrome
    });
    cx.simulate_resize(size(px(narrow), px(height)));
    cx.run_until_parked();

    let settings = cx.debug_bounds("settings").unwrap();
    assert_eq!(settings.right(), px(narrow - Chrome::SPACE_INSET));
    let more = cx.debug_bounds("status-more").expect("the meter moves into More");
    assert!(more.right() <= settings.left());
    let reconnect = cx.debug_bounds("reconnect").unwrap();
    assert_eq!(reconnect.size, settings.size);

    let events = record(&view, cx);
    cx.simulate_click(
        gpui::point(reconnect.right() - px(1.0), reconnect.center().y),
        Modifiers::default(),
    );
    click(cx, "status-more");
    assert!(
        matches!(
            events.borrow().as_slice(),
            [ChromeEvent::Reconnect, ChromeEvent::StatusOverflow { indices, anchor }]
                if indices == &[0] && px(anchor.x) == more.left()
        ),
        "{:?} vs {more:?}",
        events.borrow()
    );

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.width = narrow + 10.0;
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(narrow + 10.0), px(height)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("status-more").is_none());
    assert_eq!(
        cx.debug_bounds("settings").unwrap().right(),
        px(narrow + 10.0 - Chrome::SPACE_INSET)
    );
}

#[gpui::test]
fn a_partly_scrolled_out_windows_tab_close_button_cannot_be_clicked(cx: &mut TestAppContext) {
    let width = Chrome::WINDOWS_MIN_WIDTH;
    let height = Chrome::WINDOWS_MIN_HEIGHT;
    let (view, cx) = cx.add_window_view(move |_, _| {
        let mut chrome = sample();
        chrome.workspace = Workspace::windows(width, height);
        chrome.tabs.resize(12, Tab::new("A terminal with a long title"));
        chrome
    });
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();

    let strip = cx.debug_bounds("horizontal-tabs").unwrap();
    let close = cx.debug_bounds("close-0").expect("the selected tab starts in view");
    let shift = strip.left() + px(4.0) - close.right();
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let handle = &view.tab_scroll.handle;
            handle.set_offset(handle.offset() + gpui::point(shift, px(0.0)));
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("close-0").is_none());
    let events = record(&view, cx);
    cx.simulate_click(gpui::point(strip.left() + px(2.0), close.center().y), Modifiers::default());
    cx.run_until_parked();
    assert!(events.borrow().is_empty());

    cx.update(|window, cx| view.update(cx, |view, cx| view.focus_tabs(window, cx)));
    cx.run_until_parked();
    click(cx, "close-0");
    assert_eq!(*events.borrow(), [ChromeEvent::Close(0)]);
}

#[gpui::test]
fn windows_tab_overflow_has_a_menu_beside_new_tab_in_either_layout(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace =
            Workspace::windows(Chrome::WINDOWS_MIN_WIDTH, Chrome::WINDOWS_MIN_HEIGHT);
        chrome.tabs.resize(4, Tab::new("A terminal with a long title"));
        chrome
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let captured = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &ChromeEvent, _| {
            if let ChromeEvent::TabsMenu { anchor, placement } = event {
                captured.borrow_mut().push((*anchor, *placement));
            }
        })
        .detach();
    });
    cx.simulate_resize(size(px(Chrome::WINDOWS_MIN_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();

    let horizontal = cx.debug_bounds("tabs-menu").unwrap();
    let add = cx.debug_bounds("new-tab").unwrap();
    let drag = cx.debug_bounds("titlebar-drag").unwrap();
    assert!(add.right() <= horizontal.left() && horizontal.right() <= drag.left());
    click(cx, "tabs-menu");
    let (anchor, placement) = events.borrow()[0];
    assert_eq!(placement, Placement::Horizontal);
    assert_eq!(px(anchor.y + anchor.height), horizontal.bottom());

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.width = Chrome::WINDOW_WIDTH;
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("tabs-menu").is_none());

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.placement = Placement::Vertical;
            view.tabs.resize(20, Tab::new("Shell"));
            cx.notify();
        });
    });
    cx.run_until_parked();
    let vertical = cx.debug_bounds("tabs-menu").unwrap();
    let list = cx.debug_bounds("vertical-tabs").unwrap();
    let status = cx.debug_bounds("host").unwrap();
    assert!(list.bottom() <= vertical.top() && vertical.bottom() <= status.top());
    click(cx, "tabs-menu");
    let (anchor, placement) = events.borrow()[1];
    assert_eq!(placement, Placement::Vertical);
    assert_eq!(px(anchor.y), vertical.top());
}

#[gpui::test]
fn windows_an_open_status_plugin_has_an_anchor_after_overflow(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace = Workspace::windows(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT);
        chrome.accessories.resize(18, chrome.accessories[0].clone());
        for accessory in &mut chrome.accessories {
            accessory.status_meter = true;
        }
        chrome.accessories[17].showing = true;
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let anchor = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| view.read(cx).status_anchor(17).expect("open plugin has an anchor"))
    };
    let wide = anchor(cx);
    assert!(cx.debug_bounds("status-more").is_none());
    let events = record(&view, cx);

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.width = Chrome::WINDOWS_MIN_WIDTH;
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(Chrome::WINDOWS_MIN_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let more = cx.debug_bounds("status-more").unwrap();
    let narrowed = anchor(cx);
    assert_eq!(px(narrowed.x), more.left());
    assert_eq!(px(narrowed.x + narrowed.width), more.right());
    assert_ne!(wide, narrowed);
    assert_eq!(*events.borrow(), [ChromeEvent::StatusAnchorMoved { index: 17, anchor: narrowed }]);

    cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    assert_eq!(events.borrow().len(), 1);

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.width = Chrome::WINDOW_WIDTH;
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    assert_eq!(anchor(cx), wide);
    assert_eq!(
        *events.borrow(),
        [
            ChromeEvent::StatusAnchorMoved { index: 17, anchor: narrowed },
            ChromeEvent::StatusAnchorMoved { index: 17, anchor: wide },
        ]
    );
}

#[gpui::test]
fn keyboard_focus_follows_status_actions_into_the_overflow_menu(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace = Workspace::windows(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT);
        chrome.host = "a-lab-host-with-a-long-name.dev.example".repeat(4);
        chrome.accessories.resize(18, chrome.accessories[0].clone());
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("status-more").is_none());
    let seen = record(&view, cx);
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus_status(window, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("end left");
    cx.run_until_parked();

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.width = Chrome::WINDOWS_MIN_WIDTH;
            cx.notify();
        })
    });
    cx.simulate_resize(size(px(Chrome::WINDOWS_MIN_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let more = cx.debug_bounds("status-more").expect("overflow button");
    let settings = cx.debug_bounds("settings").expect("settings button");
    assert!(more.right() <= settings.left());
    let press_enter = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
        cx.run_until_parked();
    };
    press_enter(cx);
    assert!(matches!(
        seen.borrow().as_slice(),
        [ChromeEvent::StatusOverflow { indices, anchor }]
            if indices.contains(&17)
                && px(anchor.x) == more.left()
                && px(anchor.y) == more.top()
    ));
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    press_enter(cx);
    assert_eq!(seen.borrow().last(), Some(&ChromeEvent::Settings));
}

#[gpui::test]
fn windows_keyboard_reaches_overflowing_tabs_in_both_layouts(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace =
            Workspace::windows(Chrome::WINDOWS_MIN_WIDTH, Chrome::WINDOWS_MIN_HEIGHT);
        chrome.workspace.zen = true;
        chrome.workspace.tab_bar = false;
        chrome.tabs.resize(20, Tab::new("A terminal with a long title"));
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOWS_MIN_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();
    let events = record(&view, cx);
    let focus_tabs = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |view, cx| view.focus_tabs(window, cx)));
        cx.run_until_parked();
        assert_eq!(cx.update(|window, cx| view.read(cx).tab_keyboard_index(window)), Some(0));
    };
    let press = |cx: &mut gpui::VisualTestContext, key| {
        cx.simulate_keystrokes(key);
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse(key).unwrap() });
        cx.run_until_parked();
    };

    focus_tabs(cx);
    cx.simulate_keystrokes("right home left");
    cx.run_until_parked();
    let strip = cx.debug_bounds("horizontal-tabs").unwrap();
    let tab = cx.debug_bounds("tab-19").unwrap();
    assert!(strip.contains(&tab.center()));
    assert!(events.borrow().is_empty());
    assert!(cx.update(|_, cx| view.read(cx).tabs[0].selected));
    press(cx, "shift-f10");
    assert!(matches!(
        events.borrow().last(),
        Some(ChromeEvent::TabMenuAt { index: 19, x, y })
            if px(*x) >= strip.left() && px(*x) <= tab.left() && px(*y) == tab.bottom()
    ));
    press(cx, "space");
    assert_eq!(events.borrow().last(), Some(&ChromeEvent::ActivateTab(19)));

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.width = Chrome::WINDOW_WIDTH;
            view.workspace.placement = Placement::Vertical;
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();
    focus_tabs(cx);
    cx.simulate_keystrokes("down end");
    cx.run_until_parked();
    let list = cx.debug_bounds("vertical-tabs").unwrap();
    assert!(list.contains(&cx.debug_bounds("tab-19").unwrap().center()));
    press(cx, "enter");
    assert_eq!(events.borrow().last(), Some(&ChromeEvent::ActivateTab(19)));
    assert_eq!(events.borrow().len(), 3);
}

#[gpui::test]
fn windows_tab_rename_reveals_the_editor_and_keeps_its_close_button_visible(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace =
            Workspace::windows(Chrome::WINDOWS_MIN_WIDTH, Chrome::WINDOWS_MIN_HEIGHT);
        chrome.tabs.resize(20, Tab::new("A terminal with a long title"));
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOWS_MIN_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();
    let events = record(&view, cx);
    let assert_editor_fits = |cx: &mut gpui::VisualTestContext, close: &'static str| {
        let strip = cx.debug_bounds("horizontal-tabs").unwrap();
        let editor = cx.debug_bounds("text-field").unwrap();
        let close = cx.debug_bounds(close).unwrap();
        assert!(strip.left() <= editor.left());
        assert!(editor.right() <= close.left());
        assert!(close.right() <= strip.right());
    };

    let strip = cx.debug_bounds("horizontal-tabs").unwrap();
    scroll(cx, strip.center(), -5000.0, 0.0);
    assert!(cx.debug_bounds("tab-0").unwrap().right() <= strip.left());
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.begin_rename(0, "localhost", window, cx))
    });
    cx.run_until_parked();
    assert_editor_fits(cx, "close-0");
    cx.simulate_input("work");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    cx.update(|window, cx| view.update(cx, |view, cx| view.begin_rename(19, "logs", window, cx)));
    cx.run_until_parked();
    assert_editor_fits(cx, "close-19");
    cx.simulate_input("日志和项目详情 with a much longer terminal name");
    cx.run_until_parked();
    assert_editor_fits(cx, "close-19");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(
        *events.borrow(),
        [ChromeEvent::Renamed(0, "work".into()), ChromeEvent::RenameCancelled]
    );
}

#[gpui::test]
fn a_narrow_windows_tab_sidebar_keeps_the_rename_field_beside_close(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace = Workspace::windows(Chrome::WINDOW_WIDTH, Chrome::WINDOWS_MIN_HEIGHT);
        chrome.workspace.placement = Placement::Vertical;
        chrome.workspace.tab_sidebar_width = Chrome::TAB_SIDEBAR_MIN;
        chrome.tabs.resize(20, Tab::new("A terminal with a long title"));
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();

    let sidebar = cx.debug_bounds("vertical-tabs").unwrap();
    scroll(cx, sidebar.center(), 0.0, -5000.0);
    assert!(cx.debug_bounds("tab-0").unwrap().bottom() <= sidebar.top());
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.begin_rename(0, "日志和项目详情 with a much longer terminal name", window, cx);
        })
    });
    cx.run_until_parked();
    let field = cx.debug_bounds("text-field").unwrap();
    let close = cx.debug_bounds("close-0").unwrap();
    assert!(sidebar.contains(&field.center()));
    assert!(field.size.width >= px(100.0));
    assert!(field.right() <= close.left());
    assert!(close.right() <= sidebar.right());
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

#[gpui::test]
fn a_snapped_inspector_keeps_its_saved_width_until_its_edge_moves(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace =
            Workspace::windows(Chrome::WINDOWS_MIN_WIDTH, Chrome::WINDOWS_MIN_HEIGHT);
        chrome.workspace.inspector = true;
        chrome.workspace.inspector_width = 440.0;
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOWS_MIN_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();
    let seen = record(&view, cx);
    let edge = cx.debug_bounds("column-trailing").unwrap().center();
    let grip = gpui::point(edge.x + px(2.0), edge.y);
    drag(cx, grip, gpui::point(grip.x - px(50.0), grip.y));
    assert!(seen.borrow().is_empty());

    drag(cx, grip, gpui::point(grip.x + px(12.0), grip.y));
    let last = seen.borrow().last().cloned();
    assert_eq!(last, Some(ChromeEvent::ColumnWidth { side: Side::Trailing, width: 247.0 }));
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

#[gpui::test]
fn the_windows_host_picker_reaches_footer_actions_and_restores_status_focus(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.workspace =
            Workspace::windows(Chrome::WINDOWS_MIN_WIDTH, Chrome::WINDOWS_MIN_HEIGHT);
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOWS_MIN_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT)));
    cx.run_until_parked();
    let seen = record(&view, cx);
    let enter = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
        cx.run_until_parked();
    };
    let open = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |view, cx| view.focus_status(window, cx)));
        cx.run_until_parked();
        enter(cx);
        cx.update(|window, cx| assert!(view.read(cx).host_picker_has_focus(window, cx)));
    };

    open(cx);
    assert!(cx.debug_bounds("host-picker-no-results").is_none());
    cx.simulate_input("no matching host");
    cx.run_until_parked();
    assert!(cx.debug_bounds("host-picker-no-results").is_some());
    enter(cx);
    assert!(seen.borrow().is_empty());
    cx.simulate_keystrokes("tab tab tab");
    cx.update(|window, cx| assert!(view.read(cx).host_picker_has_focus(window, cx)));
    cx.simulate_keystrokes("tab");
    enter(cx);
    assert_eq!(*seen.borrow(), [ChromeEvent::AddHost]);

    open(cx);
    cx.simulate_keystrokes("shift-tab");
    enter(cx);
    assert_eq!(*seen.borrow(), [ChromeEvent::AddHost, ChromeEvent::ManageHosts]);

    open(cx);
    cx.simulate_keystrokes("tab escape");
    cx.run_until_parked();
    assert_eq!(seen.borrow().last(), Some(&ChromeEvent::HostPickerClosed));
    cx.update(|window, cx| {
        let chrome = view.read(cx);
        assert!(!chrome.host_open);
        assert!(chrome.status_has_focus(window));
    });
    enter(cx);
    cx.update(|window, cx| assert!(view.read(cx).host_picker_has_focus(window, cx)));
}

#[gpui::test]
fn keyboard_highlight_scrolls_into_view_through_host_groups(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        chrome.hosts.extend((1..25).map(|index| HostRow {
            name: format!("Host {index:02}"),
            caption: format!("me@host-{index:02}"),
            live: index < 3,
            current: false,
            shortcut: None,
            divider_above: index == 3,
        }));
        chrome
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let seen = record(&view, cx);
    click(cx, "host");
    let list = cx.debug_bounds("host-picker-rows").expect("host list");
    let assert_visible = |cx: &mut gpui::VisualTestContext, selector| {
        let row = cx.debug_bounds(selector).expect("highlighted host");
        assert!(row.top() >= list.top() && row.bottom() <= list.bottom(), "{row:?} in {list:?}");
    };

    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    assert_visible(cx, "host-row-24");
    cx.simulate_keystrokes("pageup");
    cx.run_until_parked();
    assert_visible(cx, "host-row-16");
    cx.simulate_keystrokes("home");
    cx.run_until_parked();
    assert_visible(cx, "host-row-0");

    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    cx.simulate_input("host-02");
    cx.run_until_parked();
    assert_visible(cx, "host-row-2");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(*seen.borrow(), [ChromeEvent::PickHost(2)]);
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

#[cfg(windows)]
#[gpui::test]
fn narrow_windows_keep_long_notices_and_the_status_bar_reachable(cx: &mut TestAppContext) {
    let width = Chrome::WINDOWS_MIN_WIDTH;
    let height = Chrome::WINDOWS_MIN_HEIGHT;
    let (view, cx) = cx.add_window_view(|_, cx| {
        set_style(Ink::for_dark(true), Some(0.5), cx);
        ChromeView { workspace: Workspace::windows(width, height), ..sample() }
    });
    cx.simulate_resize(size(px(width), px(height)));
    let seen = record(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            for index in 0..4 {
                view.post_note(
                    Note {
                        source: "Long plugin name ".repeat(20),
                        title: format!("Notice {index} {}", "Extra-long title ".repeat(20)),
                        body: "A detailed message that wraps across multiple lines. ".repeat(20),
                        plugin: "plugin".into(),
                        activation: Some(index.to_string()),
                    },
                    cx,
                );
            }
        });
    });
    cx.run_until_parked();

    let frames = cx
        .update(|_, cx| note_card_frames(width, height, &view.read(cx).notes).collect::<Vec<_>>());
    assert_eq!(frames.len(), 2);
    assert!(cx.debug_bounds("dismiss-note-2").is_none());
    let status = cx.debug_bounds("host").unwrap();
    for (name, frame) in ["dismiss-note-0", "dismiss-note-1"].into_iter().zip(&frames) {
        let close = cx.debug_bounds(name).unwrap();
        assert!(close.left() >= px(frame.x));
        assert!(close.right() <= px(frame.x + frame.width));
        assert!(close.bottom() <= px(frame.y + frame.height));
        assert!(px(frame.y + frame.height) <= status.top());
    }

    // Dismiss one without activating its plugin. More room brings back the older notices.
    click(cx, "dismiss-note-0");
    assert!(seen.borrow().is_empty());
    assert!(cx.debug_bounds("dismiss-note-1").is_some());
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.workspace.height = Chrome::WINDOW_HEIGHT;
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(width), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    click(cx, "note-2");
    assert_eq!(*seen.borrow(), [ChromeEvent::OpenNote("plugin".into(), Some("0".into()))]);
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

/// The picker is drawn where [`host_picker_frame`] says: the host opens the
/// picker's own window there, and a phone leaves its terminal open there.
#[gpui::test]
fn the_host_picker_is_drawn_inside_the_frame_left_clear_for_it(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut chrome = sample();
        let host = chrome.hosts[0].clone();
        chrome.hosts = ["Arrhenius", "localhost", "dardel", "lumi", "Snowly-dev", "teoroo2"]
            .iter()
            .enumerate()
            .map(|(index, name)| HostRow {
                name: (*name).to_owned(),
                live: index < 2,
                current: index == 0,
                divider_above: index == 2,
                ..host.clone()
            })
            .collect();
        chrome
    });
    // A tall window, and one too short for every row, as a summoned one is.
    for height in [Chrome::WINDOW_HEIGHT, 260.0] {
        cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(height)));
        // As the app does each frame: the chrome is told the window's size.
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.workspace.height = height;
                cx.notify();
            })
        });
        cx.run_until_parked();
        if !cx.update(|_, cx| view.read(cx).host_open) {
            click(cx, "host");
        }
        let drawn = cx.debug_bounds("host-picker").expect("picker");
        let frame =
            cx.update(|_, cx| host_picker_frame(height, &view.read(cx).hosts)).expect("frame");
        let edges = |top: Pixels, bottom: Pixels| (f32::from(top), f32::from(bottom));
        assert_eq!(
            edges(drawn.top(), drawn.bottom()),
            (frame.y, frame.y + frame.height),
            "{height}: drawn {drawn:?}, left clear {frame:?}"
        );
        assert_eq!(f32::from(drawn.left()), frame.x);
        assert_eq!(f32::from(drawn.size.width), frame.width);
    }
}

#[gpui::test]
fn horizontal_hover_washes_the_chip_without_moving_close(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        cx.set_reduce_motion(true);
        sample()
    });
    cx.simulate_resize(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)));
    cx.run_until_parked();
    let chip = cx.debug_bounds("tab-chip-1").unwrap();
    let close = cx.debug_bounds("close-1").unwrap();
    let hovered = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            let ink = view.read(cx).ink(cx);
            let fill = paint(ink.text, crate::tokens(cx).style.platform.tab_hover);
            let center = chip.center().scale(window.scale_factor());
            window.painted_quads().iter().any(|quad| {
                quad.background.as_solid() == Some(fill.into()) && quad.bounds.contains(&center)
            })
        })
    };
    assert!(!hovered(cx));
    cx.simulate_mouse_move(chip.center(), None, Modifiers::default());
    cx.run_until_parked();
    assert!(hovered(cx));
    assert_eq!(cx.debug_bounds("close-1"), Some(close));
    cx.simulate_mouse_move(close.center(), None, Modifiers::default());
    cx.run_until_parked();
    assert!(hovered(cx));
    let first = cx.debug_bounds("tab-chip-0").unwrap();
    cx.simulate_mouse_move(first.center(), None, Modifiers::default());
    cx.run_until_parked();
    assert!(!hovered(cx));
    assert_eq!(cx.debug_bounds("close-1"), Some(close));
}
