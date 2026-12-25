//! GPUI draws the Windows IME composition through a hole in the child surface.

use gpui::{
    Bounds, ContentMask, Context, IntoElement, Pixels, Point, Rgba, ShapedLine, SharedString,
    TextAlign, TextRun, UnderlineStyle, Window, canvas, fill, point, prelude::*, px, rgb, size,
};

use super::{TerminalView, input::byte_offset, link_tip::hex};

const CARET_WIDTH: f32 = 1.0;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Painted {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) caret: Bounds<Pixels>,
    // The IME consumes physical coordinates, even if the pane's bounds stay the same.
    scale: f32,
}

struct Preedit {
    line: ShapedLine,
    position: Painted,
    text_origin: Point<Pixels>,
    background: Option<Rgba>,
    caret_color: Rgba,
    selection: Option<(Bounds<Pixels>, Rgba)>,
}

impl TerminalView {
    pub(super) fn preedit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if self.marked.is_empty() || !self.focus.is_focused(window) {
            self.painted_preedit = None;
            return None;
        }
        let entity = cx.entity().downgrade();
        Some(
            canvas(
                move |_, window, cx| {
                    // The surface slot has placed the grid at its current scale.
                    entity
                        .update(cx, |view, _| {
                            let preedit = view.layout_preedit(window);
                            let position = preedit.as_ref().map(|preedit| preedit.position);
                            if view.painted_preedit != position {
                                view.painted_preedit = position;
                                view.reveal();
                                window.invalidate_character_coordinates();
                            }
                            preedit
                        })
                        .ok()
                        .flatten()
                },
                |_, preedit: Option<Preedit>, window, cx| {
                    let Some(preedit) = preedit else { return };
                    let Painted { bounds, caret, .. } = preedit.position;
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        if let Some(background) = preedit.background {
                            window.paint_quad(fill(bounds, background));
                        }
                        if let Some((selection, color)) = preedit.selection {
                            window.paint_quad(fill(selection, color));
                        }
                        let _ = preedit.line.paint(
                            preedit.text_origin,
                            bounds.size.height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                        window.paint_quad(fill(caret, preedit.caret_color));
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }

    fn layout_preedit(&self, window: &mut Window) -> Option<Preedit> {
        let terminal_caret = self.caret()?;
        let height = px(self.grid.line_points()?);
        let pane_width = self.bounds.size.width;
        if pane_width <= px(0.0) {
            return None;
        }
        let text: SharedString = self.marked.clone().into();
        let foreground = rgb(hex(self.style.colors.foreground));
        let mut font = window.text_style().font();
        if !self.style.fonts.primary.is_empty() {
            font.family = self.style.fonts.primary.clone().into();
        }
        let run = TextRun {
            len: text.len(),
            font,
            color: foreground.into(),
            background_color: None,
            underline: Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(foreground.into()),
                wavy: false,
            }),
            strikethrough: None,
        };
        let line = window.text_system().shape_line(text, px(self.style.font_points), &[run], None);
        let x_at = |offset| line.x_for_index(byte_offset(&self.marked, offset));
        let (start, end) = (x_at(self.marked_selection.start), x_at(self.marked_selection.end));
        let (left, width, scroll) =
            viewport(pane_width, px(terminal_caret.x), px(terminal_caret.width), line.width(), end);
        let origin = self.bounds.origin + point(left, px(terminal_caret.y));
        let text_origin = origin - point(scroll, px(0.0));
        let bounds = Bounds::new(origin, size(width, height));
        let scale = window.scale_factor();
        let caret = align_ime_caret(
            Bounds::new(
                text_origin + point(end, px(0.0)),
                size(px(CARET_WIDTH).min(width), height),
            ),
            scale,
        );
        let selection = (start != end).then(|| {
            let origin = text_origin + point(start.min(end), px(0.0));
            let frame = Bounds::new(origin, size((end - start).abs(), height));
            (frame, rgb(hex(self.style.accent)).opacity(0.28))
        });
        Some(Preedit {
            line,
            position: Painted { bounds, caret, scale },
            text_origin,
            background: self.style.glass.is_none().then(|| rgb(hex(self.style.colors.background))),
            caret_color: rgb(hex(self.style.colors.cursor)),
            selection,
        })
    }
}

/// Match the painted pixels when GPUI truncates the caret back to device coordinates.
pub(super) fn align_ime_caret(bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    crate::snap_device_bounds(bounds, scale).map(|device| {
        let pixel = device.0 as f32;
        let points = pixel / scale;
        // Division and multiplication can put the result just inside the next pixel.
        if (points * scale).abs() >= pixel.abs() {
            px(points)
        } else if device.0 < 0 {
            px(points.next_down())
        } else {
            px(points.next_up())
        }
    })
}

fn viewport(
    pane_width: Pixels,
    terminal_x: Pixels,
    cell_width: Pixels,
    line_width: Pixels,
    composing_x: Pixels,
) -> (Pixels, Pixels, Pixels) {
    let width = (line_width + px(CARET_WIDTH)).ceil().max(cell_width).min(pane_width);
    let left = terminal_x.clamp(px(0.0), pane_width - width);
    let scroll = (composing_x + px(CARET_WIDTH).min(width) - width).max(px(0.0));
    (left, width, scroll)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preedit_stays_in_its_pane_and_keeps_a_long_composition_caret_visible() {
        assert_eq!(
            viewport(px(120.0), px(110.0), px(8.0), px(45.0), px(19.0)),
            (px(74.0), px(46.0), px(0.0))
        );
        assert_eq!(
            viewport(px(120.0), px(110.0), px(8.0), px(250.0), px(200.0)),
            (px(0.0), px(120.0), px(81.0))
        );
        assert_eq!(
            viewport(px(120.0), px(110.0), px(8.0), px(250.0), px(10.0)),
            (px(0.0), px(120.0), px(0.0))
        );
    }

    #[test]
    fn the_native_ime_and_the_painted_caret_share_the_same_pixels() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for position in -300..300 {
                let caret = Bounds::new(
                    point(px((position as f32 + 0.1) / scale), px(22.5)),
                    size(px(1.0), px(17.25)),
                );
                let painted = crate::snap_device_bounds(caret, scale);
                let aligned = align_ime_caret(caret, scale);
                assert_eq!(
                    aligned.map(|points| gpui::DevicePixels((f32::from(points) * scale) as i32)),
                    painted,
                    "the native candidate position at {position}px and {scale} scale",
                );
                assert_eq!(crate::snap_device_bounds(aligned, scale), painted);
            }
        }
    }

    #[test]
    #[ignore = "requires a Windows desktop session and a DX12 adapter"]
    fn the_native_view_moves_the_composition_caret_and_routes_only_committed_text() {
        use std::{
            cell::{Cell, RefCell},
            rc::Rc,
            sync::Arc,
            time::Duration,
        };

        use cordis_core::local_shell::Command;
        use cordis_core::terminal::{Input, Modifiers};
        use gpui::{
            AppContext, Entity, EntityInputHandler, Focusable, MouseButton, MouseDownEvent,
            MouseMoveEvent, MouseUpEvent, Render, WindowBounds, WindowOptions, div,
        };
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Foundation::{HWND, RECT};
        use windows_sys::Win32::UI::Input::Ime::{
            CANDIDATEFORM, ImmGetCandidateWindow, ImmGetContext, ImmReleaseContext,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowRect, SendMessageW, WM_DPICHANGED,
        };

        use crate::selection::{Point as CellPosition, Selection};
        use crate::{ChildSurface, TerminalStyle};

        fn candidate(hwnd: HWND) -> Option<(i32, i32)> {
            let mut candidate = CANDIDATEFORM::default();
            // SAFETY: the fixture owns the window on the current thread.
            unsafe {
                let context = ImmGetContext(hwnd);
                if context.is_null() {
                    return None;
                }
                let found = ImmGetCandidateWindow(context, 0, &mut candidate) != 0;
                ImmReleaseContext(hwnd, context);
                found.then_some((candidate.ptCurrentPos.x, candidate.ptCurrentPos.y))
            }
        }

        fn painted_candidate(view: &TerminalView) -> (i32, i32) {
            let painted = view.painted_preedit.expect("visible composition");
            let caret = crate::snap_device_bounds(painted.caret, painted.scale);
            (caret.origin.x.0, caret.origin.y.0 + caret.size.height.0 / 2)
        }

        async fn wait_for_candidate(
            hwnd: HWND,
            expected: (i32, i32),
            cx: &gpui::AsyncApp,
        ) -> Option<(i32, i32)> {
            for _ in 0..100 {
                if candidate(hwnd) == Some(expected) {
                    return Some(expected);
                }
                cx.background_executor().timer(Duration::from_millis(20)).await;
            }
            candidate(hwnd)
        }

        struct TestPane {
            terminal: Entity<TerminalView>,
            left: Pixels,
        }

        impl Render for TestPane {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().relative().size_full().child(
                    div()
                        .absolute()
                        .left(self.left)
                        .w(px(300.0))
                        .top_0()
                        .bottom_0()
                        .child(self.terminal.clone()),
                )
            }
        }

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let local = cordis_core::Local::running(Command::new("cmd.exe").arg("/D").arg("/Q"));
        let session = Arc::new(runtime.block_on(local.open()).unwrap());
        let test_session = session.clone();
        let tips = Rc::new(RefCell::new(None));
        let observed_tips = tips.clone();
        let drag = Rc::new(Cell::new(None));
        let observed_drag = drag.clone();
        let wheel = Rc::new(Cell::new(None));
        let observed_wheel = wheel.clone();
        gpui_platform::application().run(move |cx| {
            let sent = Rc::new(RefCell::new(Vec::new()));
            let routed = sent.clone();
            let frame = Bounds::new(point(px(120.0), px(120.0)), size(px(420.0), px(240.0)));
            let opening = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(frame)),
                        focus: false,
                        ..Default::default()
                    },
                    move |window, cx| {
                        let surface = ChildSurface::attach(window).unwrap();
                        let terminal = cx.new(|cx| {
                            let mut view = TerminalView::new(
                                test_session,
                                surface,
                                TerminalStyle::default(),
                                cx,
                            );
                            window.focus(&view.focus_handle(cx), cx);
                            view.route_input(move |input, _| routed.borrow_mut().push(input));
                            view
                        });
                        cx.new(|_| TestPane { terminal, left: px(0.0) })
                    },
                );
            cx.spawn(async move |cx| {
let window = opening.await.unwrap();
                let terminal = window.update(cx, |pane, _, _| pane.terminal.clone()).unwrap();
                let mut ready = false;
                for _ in 0..250 {
                    if terminal.update(cx, |view, _| view.caret().is_some()) {
                        ready = true;
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                assert!(ready, "terminal grid did not initialize");
                let mut positions = Vec::new();
                for at in [1, 3] {
                    cx.update_window(window.into(), |_, window, cx| {
                        terminal.update(cx, |view, cx| {
                            view.replace_and_mark_text_in_range(
                                None,
                                "你😀好",
                                Some(at..at),
                                window,
                                cx,
                            );
                            assert_eq!(
                                view.selected_text_range(false, window, cx).unwrap().range,
                                at..at
                            );
                        })
                    })
                    .unwrap();
                    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
                        .unwrap();
                    cx.update_window(window.into(), |_, window, cx| {
                        terminal.update(cx, |view, cx| {
                            let preedit = view.painted_preedit.expect("visible composition");
                            let anchor = view
                                .bounds_for_range(at..at, Bounds::default(), window, cx)
                                .unwrap();
                            assert_eq!(anchor, preedit.caret);
                            assert!(preedit.bounds.contains(&anchor.center()));
                            positions.push(anchor.left());
                        })
                    })
                    .unwrap();
                }
                assert!(positions[1] > positions[0]);
                assert!(sent.borrow().is_empty());
                let (handle, original_dpi) = cx
                    .update_window(window.into(), |_, window, cx| {
                        terminal.update(cx, |view, cx| {
                            let opaque = view.layout_preedit(window).unwrap();
                            assert_eq!(opaque.background, Some(rgb(hex(view.style.colors.background))));
                            assert_eq!(opaque.caret_color, rgb(hex(view.style.colors.cursor)));
                            view.replace_and_mark_text_in_range(None, "你😀好", None, window, cx);
                            assert_eq!(
                                view.selected_text_range(false, window, cx).unwrap().range,
                                4..4,
                            );
                            view.replace_and_mark_text_in_range(None, "你😀好", Some(3..3), window, cx);
                            view.set_style(TerminalStyle { glass: Some(0.6), ..view.style.clone() }, cx);
                            assert!(view.layout_preedit(window).unwrap().background.is_none());
                        });
                        let RawWindowHandle::Win32(handle) = window.window_handle().unwrap().as_raw()
                        else {
                            unreachable!("Windows test window")
                        };
                        (handle.hwnd.get(), (window.scale_factor() * 96.0).round() as usize)
                    })
                    .unwrap();
                let hwnd = handle as HWND;
                let mut frame = RECT::default();
                // SAFETY: the fixture's window is live and the rectangle is writable.
                assert_ne!(unsafe { GetWindowRect(hwnd, &mut frame) }, 0);
                for (index, dpi) in [120, 144, 168, original_dpi].into_iter().enumerate() {
                    let mut suggested = RECT { right: frame.right + (index as i32 + 1) * 4, ..frame };
                    // SAFETY: send a DPI transition only to the fixture window.
                    unsafe {
                        SendMessageW(hwnd, WM_DPICHANGED, (dpi << 16) | dpi, (&raw mut suggested) as isize);
                    }
                    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
                        .unwrap();
                    let expected = terminal.update(cx, |view, _| {
                        let painted = view.painted_preedit.expect("visible composition");
                        assert_eq!(painted.scale, dpi as f32 / 96.0);
                        assert!(view.bounds.contains(&painted.caret.center()));
                        painted_candidate(view)
                    });
                    assert_eq!(
                        wait_for_candidate(hwnd, expected, cx).await,
                        Some(expected),
                        "native candidate position at {dpi} DPI",
                    );
                }
                #[derive(Clone, Copy, Debug)]
                enum SurfaceFailure {
                    Lost,
                    RepeatedLoss,
                    StaleInitialization,
                }
                for failure in [
                    SurfaceFailure::Lost,
                    SurfaceFailure::RepeatedLoss,
                    SurfaceFailure::StaleInitialization,
                ] {
                    let old_surface = terminal.update(cx, |view, cx| {
                        let surface = view.surface.clone().expect("native terminal surface");
                        match failure {
                            SurfaceFailure::Lost | SurfaceFailure::RepeatedLoss => {
                                if matches!(failure, SurfaceFailure::RepeatedLoss) {
                                    assert!(view.retry.may_recover(view.grid.pixels, view.grid.scale));
                                }
                                view.surface_lost(cordis_render::RenderError::SurfaceLost(
                                    "test loss".into(),
                                ));
                                view.retry_skipped(cx);
                            }
                            SurfaceFailure::StaleInitialization => {
                                view.surface.take().unwrap().close();
                                let failed = view.layer.render_surface().unwrap();
                                let (width, height) = view.grid.pixels;
                                view.starting = true;
                                view.started(
                                    failed,
                                    Err(cordis_render::RenderError::Surface("test initialization".into())),
                                    ((width.saturating_sub(1), height), view.grid.scale),
                                    cx,
                                );
                                assert!(!view.starting);
                                assert!(view.retry.may_try(view.grid.pixels, view.grid.scale));
                            }
                        }
                        assert!(view.surface.is_none());
                        surface
                    });
                    assert!(old_surface.measure(14.0).is_err());
                    if matches!(failure, SurfaceFailure::RepeatedLoss) {
                        let draw = |_: gpui::AnyView, window: &mut Window, cx: &mut gpui::App| {
                            window.draw(cx).clear(cx);
                        };
                        cx.update_window(window.into(), draw).unwrap();
                        terminal.update(cx, |view, cx| {
                            assert!(!view.starting, "a repeated loss stays idle while visible");
                            view.layer.hide();
                            cx.notify();
                        });
                        cx.update_window(window.into(), draw).unwrap();
                    }
                    let mut recovered = false;
                    for _ in 0..250 {
                        recovered = terminal.update(cx, |view, _| {
                            view.surface.as_ref().is_some_and(|surface| {
                                !Arc::ptr_eq(surface, &old_surface) && !view.full_redraw
                            })
                        });
                        if recovered {
                            break;
                        }
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                    }
                    assert!(
                        recovered,
                        "the native terminal did not present on its replacement surface after {failure:?}"
                    );
                }
                assert!(sent.borrow().is_empty());
                window
                    .update(cx, |pane, _, cx| {
                        pane.left = px(96.0);
                        cx.notify();
                    })
                    .unwrap();
                cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
                let expected = terminal.update(cx, |view, _| painted_candidate(view));
                assert_eq!(
                    wait_for_candidate(hwnd, expected, cx).await,
                    Some(expected),
                    "native candidate position after moving the pane",
                );
                cx.update_window(window.into(), |_, window, cx| {
                    terminal.update(cx, |view, cx| {
                        let anchor =
                            view.bounds_for_range(3..3, Bounds::default(), window, cx).unwrap();
                        assert!((anchor.left() - positions[1] - px(96.0)).abs() <= px(2.0));
                        view.replace_text_in_range(None, "你😀好", window, cx);
                        assert!(view.marked_text_range(window, cx).is_none());
                        let cell = view.grid.cell_area(0, 0).unwrap();
                        let position = view.bounds.origin
                            + point(px(cell.x + cell.width / 2.0), px(cell.y + cell.height / 2.0));
                        let outside =
                            point(view.bounds.right() + px(8.0), view.bounds.bottom() + px(8.0));
                        let press = MouseDownEvent {
                            button: MouseButton::Left,
                            position,
                            modifiers: Default::default(),
                            click_count: 1,
                            first_mouse: false,
                        };
                        let release = |button| MouseUpEvent {
                            button,
                            position: outside,
                            modifiers: Default::default(),
                            click_count: 1,
                        };
                        view.mouse_down(press.button, &press, window, cx);
                        let unrelated =
                            view.finish_mouse_press(&release(MouseButton::Right)).is_none();
                        let copied = view.finish_mouse_press(&release(MouseButton::Left)).is_some();
                        let (columns, rows) = view.grid.size;
                        let clamped = view.selection
                            == Some(Selection {
                                anchor: CellPosition::new(0, 0),
                                head: CellPosition::new(
                                    usize::from(rows - 1),
                                    usize::from(columns - 1),
                                ),
                            });
                        view.mouse_down(press.button, &press, window, cx);
                        view.mouse_moved(
                            &MouseMoveEvent {
                                position,
                                pressed_button: None,
                                modifiers: Default::default(),
                            },
                            false,
                            cx,
                        );
                        let cancelled =
                            view.finish_mouse_press(&release(MouseButton::Left)).is_none();
                        observed_drag.set(Some((unrelated, copied, clamped, cancelled)));
                    });
                    assert_eq!(*sent.borrow(), [Input::typed("你😀好", Modifiers::NONE)]);
                })
                .unwrap();
                terminal.update(cx, |view, cx| {
                    view.set_rounded_link_tip(px(8.0), |message, _, _| {
                        div()
                            .w(px(130.0))
                            .h(px(36.0))
                            .rounded(px(8.0))
                            .bg(rgb(0x282828))
                            .child(message.to_owned())
                            .into_any_element()
                    });
                    view.pressed_at(point(
                        view.bounds.right() - px(1.0),
                        view.bounds.bottom() - px(1.0),
                    ));
                    view.show_note("Link opened", cx);
                });
                cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
                let (pane, visible) = terminal.update(cx, |view, cx| {
                    let holes = view.holes();
                    view.set_overlays(holes.first().map(|tip| tip.bounds));
                    cx.notify();
                    (view.bounds, holes)
                });
                cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
                let covered = terminal.update(cx, |view, _| {
                    let covered = view.holes();
                    let tooltip = crate::SurfaceOverlay {
                        bounds: Bounds::new(view.bounds.origin, size(px(80.0), px(24.0))),
                        radius: px(8.0),
                    };
                    view.set_tooltip_overlay(Some(tooltip));
                    assert_eq!(view.holes().last(), Some(&tooltip));
                    view.set_tooltip_overlay(None);
                    assert_eq!(view.holes(), covered);
                    covered
                });
                observed_tips.borrow_mut().replace((pane, visible, covered));
                observed_wheel.set(check_native_wheel(&terminal, window.into(), cx).await);
                cx.update_window(window.into(), |_, window, cx| {
                    window.remove_window();
                    cx.quit();
                })
                .unwrap();
            })
            .detach();
        });
        session.close_in_place();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                while session.changed().await {}
            })
            .await
            .unwrap();
        });
        assert_eq!(drag.get(), Some((true, true, true, true)), "native drag completion");
        let [horizontal, up, down, claimed, page_step] =
            wheel.get().expect("ready to scroll a live terminal");
        assert_eq!((horizontal, up, down, claimed), (0, page_step, 0, 0));
        let observed = tips.borrow();
        let (pane, visible, covered) = observed.as_ref().expect("observed the link hint layout");
        let [tip] = visible.as_slice() else { panic!("expected one hint opening") };
        assert_eq!(tip.radius, px(8.0));
        assert_eq!(tip.bounds.size, size(px(130.0), px(36.0)));
        assert!((tip.bounds.right() - (pane.right() - px(4.0))).abs() <= px(0.5));
        assert!((tip.bounds.bottom() - (pane.bottom() - px(5.0))).abs() <= px(0.5));
        let [overlay] = covered.as_slice() else {
            panic!("a covered hint should leave no opening")
        };
        assert_eq!(overlay.radius, px(0.0));
    }

    async fn check_native_wheel(
        terminal: &gpui::Entity<TerminalView>,
        window: gpui::AnyWindowHandle,
        cx: &mut gpui::AsyncApp,
    ) -> Option<[usize; 5]> {
        use std::{cell::Cell, rc::Rc, time::Duration};

        use gpui::AppContext;
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Foundation::{HWND, POINT};
        use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
        use windows_sys::Win32::System::SystemServices::MK_SHIFT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SendMessageW, WHEEL_DELTA, WM_MOUSEHWHEEL, WM_MOUSEWHEEL,
        };

        let claims = Rc::new(Cell::new(0));
        let recorded = claims.clone();
        let session = terminal.update(cx, |view, _| {
            view.claim_wheel(move |_, _| {
                recorded.set(recorded.get() + 1);
                super::super::WheelRoute::Taken
            });
            view.session.clone()
        });
        session.write(b"for /L %N in (1,1,100) do @echo cordis-scroll-%N\r".to_vec()).ok()?;
        for _ in 0..250 {
            if session.viewport().history >= 50 {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(20)).await;
        }
        let (hwnd, mut position, rows) = cx
            .update_window(window, |_, window, cx| {
                let handle = HasWindowHandle::window_handle(window).ok()?;
                let RawWindowHandle::Win32(handle) = handle.as_raw() else { return None };
                let scale = window.scale_factor();
                let view = terminal.read(cx);
                let center = view.bounds.center();
                Some((
                    handle.hwnd.get() as HWND,
                    POINT {
                        x: (f32::from(center.x) * scale) as i32,
                        y: (f32::from(center.y) * scale) as i32,
                    },
                    view.grid.size.1,
                ))
            })
            .ok()??;
        let step = crate::platform::windows_wheel::system_lines()?.min(u32::from(rows)) as usize;
        if session.viewport().history < 50 || session.viewport().history < step {
            return None;
        }
        // SAFETY: this test is running on the owner thread, outside an app update.
        // The live parent receives wheel messages without changing system preferences.
        unsafe {
            if ClientToScreen(hwnd, &raw mut position) == 0 {
                return None;
            }
            let at = (u32::from(position.y as u16) << 16 | u32::from(position.x as u16)) as isize;
            let up = ((WHEEL_DELTA << 16) | MK_SHIFT) as usize;
            let down = ((u32::from((-(WHEEL_DELTA as i16)) as u16) << 16) | MK_SHIFT) as usize;
            SendMessageW(hwnd, WM_MOUSEHWHEEL, up, at);
            let horizontal = session.viewport().offset;
            SendMessageW(hwnd, WM_MOUSEWHEEL, up, at);
            let past = session.viewport().offset;
            SendMessageW(hwnd, WM_MOUSEWHEEL, down, at);
            Some([horizontal, past, session.viewport().offset, claims.get(), step])
        }
    }
}
