//! Searchable workspace commands and terminals, presented above the canvas.

use cordis_desktop_core::split::PaneId;
use cordis_ui::{Chrome, Rect};
use cordis_ui_gpui::menu::{Layer, glass_menu_indicator, surface_fill};
use cordis_ui_gpui::picking::{Movement, navigate_with_page_size};
use cordis_ui_gpui::{FieldEvent, FormStyle, Prompt, TextField};
use gpui::{
    Context, Entity, EventEmitter, IntoElement, KeyDownEvent, Render, Role, ScrollHandle, Window,
    div, prelude::*, px, rgb,
};

use crate::commands::Command;

#[derive(Clone)]
pub(crate) enum Pick {
    Command(Command),
    Terminal(PaneId),
    Host(String),
    AddTunnel,
    Connect(String, cordis_desktop_core::hosts::ConnectionMethod),
    Plugin { pane: PaneId, plugin: String, command: String },
}

pub(crate) struct Entry {
    pub title: String,
    pub detail: String,
    pub pick: Pick,
}

pub(crate) enum Event {
    Choose(Pick),
    Close,
}

pub(crate) struct Palette {
    field: Entity<TextField>,
    entries: Vec<Entry>,
    matching: Vec<usize>,
    selected: Option<usize>,
    scroll: ScrollHandle,
}

impl EventEmitter<Event> for Palette {}

const RESULT_HEIGHT: f32 = 30.0;

pub(crate) fn bounds(width: f32, height: f32) -> Rect {
    let width_of_panel = Chrome::PALETTE_WIDTH.min((width - 2.0 * Chrome::MARGIN).max(0.0));
    let top = Chrome::TITLEBAR + Chrome::MARGIN;
    Rect {
        x: (width - width_of_panel) / 2.0,
        y: top,
        width: width_of_panel,
        height: Chrome::PALETTE_HEIGHT
            .min((height - top - Chrome::STATUS - Chrome::MARGIN).max(0.0)),
    }
}

impl Palette {
    pub(crate) fn new(
        entries: Vec<Entry>,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The workspace's style, so the palette is the theme's colours as
        // its menus are.
        cordis_ui_gpui::follow_style(cx);
        let style = FormStyle {
            placeholder: placeholder.into(),
            secure: false,
            prompt: Prompt::Subtle,
            leading: true,
        };
        let field =
            cx.new(|cx| TextField::form("", style, cx).with_focused_placeholder(cfg!(windows)));
        let focus = field.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        cx.subscribe(&field, |this, _, event: &FieldEvent, cx| match event {
            FieldEvent::Changed(text) => {
                this.matching = matching(&this.entries, text);
                this.selected = this.matching.first().copied();
                this.scroll.scroll_to_item(0);
                cx.notify();
            }
            FieldEvent::Submit(_) => {
                if let Some(index) = this.selected {
                    this.choose(index, cx);
                }
            }
            FieldEvent::Cancel => cx.emit(Event::Close),
        })
        .detach();
        let selected = (!entries.is_empty()).then_some(0);
        Self {
            field,
            matching: (0..entries.len()).collect(),
            entries,
            selected,
            scroll: ScrollHandle::new(),
        }
    }

    fn choose(&self, index: usize, cx: &mut Context<Self>) {
        cx.emit(Event::Choose(self.entries[index].pick.clone()));
    }
}

fn matching(entries: &[Entry], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            let label = format!("{} {}", entry.title, entry.detail).to_lowercase();
            query.split_whitespace().all(|word| label.contains(word))
        })
        .map(|(index, _)| index)
        .collect()
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::current(cx);
        let ink = tokens.panel();
        let rows = self.matching.iter().map(|&index| {
            let entry = &self.entries[index];
            let selected = Some(index) == self.selected;
            let marked = selected && tokens.style.platform.selection_marker;
            let highlight = ink.contrast.filter(|_| selected);
            let detail = highlight.map_or(rgb(ink.subtle).opacity(ink.subtle_alpha), |colors| {
                rgb(colors.selected_text)
            });
            div()
                .id(("result", index))
                .debug_selector(move || format!("palette-result-{index}"))
                .role(Role::Button)
                .aria_label(entry.title.clone())
                .aria_description(entry.detail.clone())
                .aria_selected(selected)
                .when(selected, |row| row.aria_active_descendant())
                .flex()
                .flex_none()
                .items_center()
                .gap(px(Chrome::SPACE_GROUP))
                .h(px(RESULT_HEIGHT))
                .px(px(Chrome::SPACE_GROUP))
                .rounded(px(ink.radius.row))
                .when(ink.contrast.is_some(), |row| {
                    row.border_1().border_color(gpui::transparent_black()).when(!selected, |row| {
                        row.hover(move |row| row.border_color(rgb(ink.text)))
                    })
                })
                .when_some(highlight, |row, colors| {
                    row.bg(rgb(colors.selection)).text_color(rgb(colors.selected_text))
                })
                .when(ink.contrast.is_none(), |row| {
                    row.when(selected, |row| {
                        row.bg(rgb(ink.accent).opacity(Chrome::SELECTION_OPACITY))
                    })
                    .when(!marked, |row| {
                        row.hover(move |row| row.bg(rgb(ink.text).opacity(Chrome::HOVER_OPACITY)))
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| this.choose(index, cx)))
                .when_some(
                    glass_menu_indicator(ink, marked && tokens.glass.is_some()),
                    |row, marker| row.relative().child(marker),
                )
                .child(div().flex_1().min_w(px(0.0)).truncate().child(entry.title.clone()))
                .when(!entry.detail.is_empty(), |row| {
                    row.child(
                        div()
                            .max_w(px(Chrome::PALETTE_DETAIL_WIDTH))
                            .truncate()
                            .text_color(detail)
                            .child(entry.detail.clone()),
                    )
                })
        });
        div()
            .id("workspace-search")
            .role(Role::Dialog)
            .aria_label("Workspace search")
            .size_full()
            .occlude()
            .overflow_hidden()
            .flex()
            .flex_col()
            .p(px(Chrome::SPACE_SMALL))
            .rounded(px(Chrome::SPACE_GROUP))
            .border_1()
            .border_color(rgb(ink.separator).opacity(ink.separator_alpha))
            .bg(surface_fill(&tokens, Layer::InWindow))
            .text_color(rgb(ink.text).opacity(ink.text_alpha))
            .text_size(px(Chrome::TITLE))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let key = &event.keystroke;
                let windows_page_key = cfg!(windows) && !key.modifiers.modified();
                let movement = match key.key.as_str() {
                    "up" => Movement::Previous,
                    "down" => Movement::Next,
                    "pageup" if windows_page_key => Movement::PageUp,
                    "pagedown" if windows_page_key => Movement::PageDown,
                    _ => return,
                };
                let viewport = f32::from(this.scroll.bounds().size.height);
                let page = (viewport / RESULT_HEIGHT).floor() as usize;
                this.selected =
                    navigate_with_page_size(this.selected, movement, &this.matching, page);
                if let Some(row) = this.matching.iter().position(|&id| Some(id) == this.selected) {
                    this.scroll.scroll_to_item(row);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .px(px(Chrome::SPACE_GROUP))
                    .h(px(Chrome::PALETTE_SEARCH))
                    .when(ink.contrast.is_some(), |search| {
                        search.border_b_1().border_color(rgb(ink.separator))
                    })
                    .flex()
                    .items_center()
                    .child(div().w_full().child(self.field.clone())),
            )
            .child(
                div()
                    .id("workspace-search-results")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .children(rows)
                    .when(self.matching.is_empty(), |list| {
                        list.child(
                            div()
                                .id("workspace-search-no-results")
                                .p(px(Chrome::SPACE_GROUP))
                                .when(cfg!(windows), |status| status.role(Role::Status))
                                .text_color(rgb(ink.subtle).opacity(ink.subtle_alpha))
                                .child("No matches"),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "snapshot")]
    use crate::theme::set_style;
    #[cfg(feature = "snapshot")]
    use cordis_ui_gpui::Ink;

    #[test]
    fn matching_searches_labels_and_details_without_reordering() {
        let entry = |title: &str, detail: &str| Entry {
            title: title.into(),
            detail: detail.into(),
            pick: Pick::Command(Command::NewTab),
        };
        let entries =
            [entry("Terminal", "Dardel"), entry("Editor", "Local"), entry("Login", "Dardel")];
        assert_eq!(matching(&entries, "DAR"), vec![0, 2]);
        assert_eq!(matching(&entries, "dar term"), vec![0]);
        assert!(matching(&entries, "missing").is_empty());
    }

    /// The open palette is drawn in the app's style: a theme chosen while
    /// it is open repaints it, and what was typed stays.
    #[cfg(feature = "snapshot")]
    #[gpui::test]
    fn the_open_palette_repaints_in_the_style_the_app_tokens_carry(cx: &mut gpui::TestAppContext) {
        let classic = Ink::for_dark(true).on(0x1E1E1E);
        let (palette, cx) = cx.add_window_view(move |window, cx| {
            set_style(classic, None, cx);
            Palette::new(Vec::new(), "Find a command…", window, cx)
        });
        cx.simulate_resize(gpui::size(px(480.0), px(340.0)));
        cx.simulate_input("tab");
        let filled = |cx: &mut gpui::VisualTestContext, surface: u32| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                assert_eq!(palette.read(cx).field.read(cx).text(), "tab");
                let viewport = window.viewport_size();
                let at = gpui::point(viewport.width / 2.0, viewport.height / 2.0)
                    .scale(window.scale_factor());
                window.painted_quads().iter().any(|quad| {
                    quad.background.as_solid() == Some(rgb(surface).into())
                        && quad.bounds.contains(&at)
                })
            })
        };
        assert!(filled(cx, classic.surface));
        let soft = Ink::for_dark(false).on(0xF7F8FA);
        cx.update(|_, cx| set_style(soft, None, cx));
        assert!(filled(cx, soft.surface) && !filled(cx, classic.surface));
    }

    #[cfg(all(windows, feature = "snapshot"))]
    #[gpui::test]
    fn the_open_palette_repaints_its_glass_without_losing_the_query(cx: &mut gpui::TestAppContext) {
        let ink = Ink::for_dark(true);
        let (palette, cx) = cx.add_window_view(move |window, cx| {
            set_style(ink, Some(0.65), cx);
            Palette::new(Vec::new(), "Find a command…", window, cx)
        });
        cx.simulate_resize(gpui::size(px(480.0), px(340.0)));
        cx.simulate_input("settings");
        let assert_fill = |cx: &mut gpui::VisualTestContext, alpha| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let field = palette.read(cx).field.read(cx);
                assert_eq!(field.text(), "settings");
                assert!(field.focus_handle().is_focused(window));
                let viewport = window.viewport_size();
                let sample = gpui::point(viewport.width / 2.0, viewport.height / 2.0)
                    .scale(window.scale_factor());
                assert!(window.painted_quads().iter().any(|quad| {
                    quad.background.as_solid() == Some(rgb(ink.surface).opacity(alpha).into())
                        && quad.bounds.contains(&sample)
                        && quad.content_mask.bounds.contains(&sample)
                }));
            });
        };
        assert_fill(cx, 0.65);
        cx.update(|_, cx| set_style(ink, Some(0.8), cx));
        assert_fill(cx, 0.8);
        let contrast = cordis_ui_gpui::Contrast {
            selection: 0xD6F550,
            selected_text: 0x201000,
            disabled: 0xBBBBBB,
        };
        let high_contrast = Ink { contrast: Some(contrast), ..ink };
        cx.update(|_, cx| set_style(high_contrast, Some(0.8), cx));
        assert_fill(cx, 1.0);
    }

    #[cfg(all(windows, feature = "snapshot"))]
    #[gpui::test]
    fn the_glass_palette_keeps_the_keyboard_highlight_under_the_pointer(
        cx: &mut gpui::TestAppContext,
    ) {
        let (palette, cx) = cx.add_window_view(|window, cx| {
            let entries = ["Open Settings", "Open Help"]
                .map(|title| Entry {
                    title: title.into(),
                    detail: "Workspace".into(),
                    pick: Pick::Command(Command::NewTab),
                })
                .into();
            set_style(Ink::for_dark(true), Some(0.5), cx);
            Palette::new(entries, "Find a command…", window, cx)
        });
        cx.simulate_resize(gpui::size(px(480.0), px(340.0)));
        for dark in [true, false] {
            let ink = Ink::for_dark(dark);
            for scale in [1.0, 1.25, 1.5] {
                cx.update(|window, cx| {
                    window.set_scale_factor(scale);
                    set_style(ink, Some(0.5), cx);
                    palette.update(cx, |_, cx| cx.notify());
                });
                cx.simulate_keystrokes("up");
                cx.run_until_parked();
                let first = cx.debug_bounds("palette-result-0").unwrap();
                let second = cx.debug_bounds("palette-result-1").unwrap();
                cx.simulate_mouse_move(first.center(), None, gpui::Modifiers::default());
                cx.run_until_parked();
                let expect_highlight =
                    |cx: &mut gpui::VisualTestContext,
                     selected: gpui::Bounds<gpui::Pixels>,
                     other: gpui::Bounds<gpui::Pixels>| {
                        cx.update(|window, _| {
                            let point = selected.center().scale(scale);
                            let fill = rgb(ink.accent).opacity(Chrome::SELECTION_OPACITY);
                            assert!(
                                window.painted_quads().iter().any(|quad| {
                                    quad.background.as_solid() == Some(fill.into())
                                        && quad.bounds.contains(&point)
                                        && quad.content_mask.bounds.contains(&point)
                                }),
                                "missing keyboard highlight with dark={dark} and scale={scale}"
                            );
                            let foreground = ink.over_windows_glass(0.5);
                            let mark = rgb(foreground.text).opacity(foreground.text_alpha);
                            let has_mark = |row: gpui::Bounds<gpui::Pixels>| {
                                let point =
                                    gpui::point(row.left() + px(3.0), row.center().y).scale(scale);
                                window.painted_quads().iter().any(|quad| {
                                    quad.background.as_solid() == Some(mark.into())
                                        && quad.bounds.contains(&point)
                                        && quad.content_mask.bounds.contains(&point)
                                })
                            };
                            assert!(has_mark(selected) && !has_mark(other));
                        });
                    };
                expect_highlight(cx, first, second);
                cx.simulate_keystrokes("down");
                cx.run_until_parked();
                expect_highlight(cx, second, first);
            }
        }
    }

    #[cfg(all(windows, feature = "snapshot"))]
    #[gpui::test]
    fn page_keys_move_and_reveal_filtered_results_in_a_short_palette(
        cx: &mut gpui::TestAppContext,
    ) {
        let (palette, cx) = cx.add_window_view(|window, cx| {
            let entries = (0..60)
                .map(|index| Entry {
                    title: format!("Open item {index}"),
                    detail: if index % 2 == 0 { "Workspace" } else { "Terminal" }.into(),
                    pick: Pick::Host(format!("host-{index}")),
                })
                .collect();
            set_style(Ink::for_dark(true), Some(0.5), cx);
            Palette::new(entries, "Find a command…", window, cx)
        });
        let chosen = std::rc::Rc::new(std::cell::RefCell::new(None));
        cx.update(|_, cx| {
            let chosen = chosen.clone();
            cx.subscribe(&palette, move |_, event, _| {
                if let Event::Choose(Pick::Host(host)) = event {
                    chosen.replace(Some(host.clone()));
                }
            })
            .detach();
        });
        cx.simulate_resize(gpui::size(px(476.0), px(220.0)));
        cx.simulate_input("workspace");
        cx.run_until_parked();

        let list = cx.update(|_, cx| palette.read(cx).scroll.bounds());
        let page = (f32::from(list.size.height) / RESULT_HEIGHT).floor() as usize;
        assert!((2..8).contains(&page), "{list:?}");
        for (key, index) in [("pagedown", 2 * page), ("pagedown", 4 * page), ("pageup", 2 * page)] {
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            cx.update(|window, cx| {
                let palette = palette.read(cx);
                assert_eq!(palette.selected, Some(index));
                let scroll = &palette.scroll;
                let row = scroll.bounds_for_item(index / 2).unwrap();
                let y = scroll.offset().y;
                assert!(row.top() + y >= list.top() && row.bottom() + y <= list.bottom());
                let field = palette.field.read(cx);
                assert!(field.focus_handle().is_focused(window));
                assert_eq!(field.text(), "workspace");
            });
        }
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(*chosen.borrow(), Some(format!("host-{}", 2 * page)));
    }

    #[cfg(feature = "snapshot")]
    #[gpui::test]
    fn the_open_palette_repaints_the_current_result_in_the_system_selection(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut ink = Ink::for_dark(true);
        let (palette, cx) = cx.add_window_view(move |window, cx| {
            let entry = |title: &str| Entry {
                title: title.into(),
                detail: "Workspace".into(),
                pick: Pick::Command(Command::NewTab),
            };
            set_style(ink, None, cx);
            Palette::new(
                vec![entry("Open Settings"), entry("Open Help")],
                "Find a command…",
                window,
                cx,
            )
        });
        cx.simulate_input("open");
        cx.simulate_keystrokes("down");
        let contrast = cordis_ui_gpui::Contrast {
            selection: 0xD6F550,
            selected_text: 0x201000,
            disabled: 0xBBBBBB,
        };
        ink.contrast = Some(contrast);
        cx.update(|_, cx| set_style(ink, None, cx));
        cx.run_until_parked();
        let earlier = cx.debug_bounds("palette-result-0").unwrap();
        let current = cx.debug_bounds("palette-result-1").unwrap();
        cx.update(|window, cx| {
            let palette = palette.read(cx);
            assert_eq!(palette.selected, Some(1));
            assert_eq!(palette.field.read(cx).text(), "open");
            let quads = window.painted_quads();
            let highlighted = |bounds: gpui::Bounds<gpui::Pixels>| {
                let center = bounds.center().scale(window.scale_factor());
                quads.iter().any(|quad| {
                    quad.background.as_solid() == Some(rgb(contrast.selection).into())
                        && quad.bounds.contains(&center)
                        && quad.content_mask.bounds.contains(&center)
                })
            };
            assert!(highlighted(current));
            assert!(!highlighted(earlier));
        });
    }
}
