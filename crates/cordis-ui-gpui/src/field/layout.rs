//! The shaped line used by the field's painter, pointer, and input method.

use std::ops::Range;
use std::rc::Rc;

use cordis_ui::Chrome;
use gpui::{
    Bounds, ContentMask, Context, ElementInputHandler, IntoElement, MouseButton, MouseMoveEvent,
    Pixels, Point, ShapedLine, SharedString, TextAlign, TextRun, UnderlineStyle, Window, canvas,
    fill, point, prelude::*, px, rgb, size,
};

use super::{Prompt, TextField};

const MASK: char = '•';

fn single_line(text: &str) -> SharedString {
    text.replace(['\n', '\r', '\t'], " ").into()
}

struct DisplayText {
    text: SharedString,
    byte_len: usize,
    masked_offsets: Option<Vec<usize>>,
}

impl DisplayText {
    fn new(text: &str, secure: bool) -> Self {
        let (shown, masked_offsets) = if secure {
            let offsets: Vec<_> =
                text.char_indices().map(|(byte, _)| byte).chain([text.len()]).collect();
            let shown: String = std::iter::repeat_n(MASK, offsets.len() - 1).collect();
            (shown.into(), Some(offsets))
        } else {
            (single_line(text), None)
        };
        Self { text: shown, byte_len: text.len(), masked_offsets }
    }

    fn display_byte(&self, byte: usize) -> usize {
        self.masked_offsets.as_ref().map_or(byte, |offsets| {
            offsets.partition_point(|offset| *offset < byte) * MASK.len_utf8()
        })
    }

    fn source_byte(&self, shown: usize) -> usize {
        self.masked_offsets.as_ref().map_or(shown.min(self.byte_len), |offsets| {
            offsets.get(shown / MASK.len_utf8()).copied().unwrap_or(self.byte_len)
        })
    }

    fn display_range(&self, range: Range<usize>) -> Range<usize> {
        self.display_byte(range.start)..self.display_byte(range.end)
    }
}

pub(super) struct FieldLayout {
    pub(super) bounds: Bounds<Pixels>,
    origin: Point<Pixels>,
    line: ShapedLine,
    display: DisplayText,
}

impl FieldLayout {
    fn x_for_byte(&self, byte: usize) -> Pixels {
        self.origin.x + self.line.x_for_index(self.display.display_byte(byte))
    }

    pub(super) fn nearest_byte(&self, point: Point<Pixels>) -> usize {
        let x = point.x - self.origin.x;
        let mut byte = self.line.closest_index_for_x(x);
        // The layout's last glyph has the end-of-line advance as its far edge.
        if byte == self.line.len()
            && let Some(previous) = self.line.index_for_x(x)
            && x - self.line.x_for_index(previous) < self.line.width - x
        {
            byte = previous;
        }
        self.display.source_byte(byte)
    }

    pub(super) fn hit_byte(&self, point: Point<Pixels>) -> usize {
        let byte = self.line.index_for_x(point.x - self.origin.x).unwrap_or(self.line.len());
        self.display.source_byte(byte)
    }

    pub(super) fn range_bounds(&self, range: Range<usize>) -> Bounds<Pixels> {
        let clipped_x = |byte| self.x_for_byte(byte).clamp(self.bounds.left(), self.bounds.right());
        let start = clipped_x(range.start);
        let end = clipped_x(range.end);
        Bounds::new(
            point(start.min(end), self.bounds.top()),
            size((end - start).abs().max(px(1.0)), self.bounds.size.height),
        )
    }
}

impl TextField {
    pub(super) fn line_element(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let focused = self.focus.is_focused(window);
        let form = self.form.as_ref();
        let display = DisplayText::new(self.line.text(), form.is_some_and(|style| style.secure));
        let prompt =
            form.filter(|_| display.byte_len == 0 && (!focused || self.focused_placeholder));
        let prompt_inset = if focused && prompt.is_some_and(|style| style.leading) {
            px(Chrome::FIELD_LEAD)
        } else {
            px(0.0)
        };
        let text =
            prompt.map_or_else(|| display.text.clone(), |style| single_line(&style.placeholder));
        let style = window.text_style();
        let ink = Self::ink(cx);
        let color = match prompt.map(|style| style.prompt) {
            Some(_) if ink.contrast.is_some() => rgb(ink.text).into(),
            Some(Prompt::Subtle) => rgb(ink.subtle).opacity(ink.subtle_alpha).into(),
            Some(Prompt::Faint(alpha)) => rgb(ink.text).opacity(alpha).into(),
            Some(Prompt::Fixed(color, alpha)) => rgb(color).opacity(alpha).into(),
            None => style.color,
        };
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let marked = self.line.marked();
        #[cfg(windows)]
        let ime_start = marked.as_ref().filter(|_| focused).map(|range| range.start);
        let selection = self.line.selection();
        let runs = if let Some(span) = marked.as_ref() {
            let mut composition = run.clone();
            composition.underline =
                Some(UnderlineStyle { color: Some(color), thickness: px(1.0), wavy: false });
            runs_with_span(run, composition, display.display_range(span.clone()))
        } else if selection.is_empty() {
            vec![run]
        } else {
            let (background, foreground) = Self::selection_paint(ink);
            let mut selected = run.clone();
            selected.background_color = Some(background.into());
            if let Some(foreground) = foreground {
                selected.color = foreground.into();
            }
            runs_with_span(run, selected, display.display_range(selection.clone()))
        };

        let line = window.text_system().shape_line(
            text,
            style.font_size.to_pixels(window.rem_size()),
            &runs,
            None,
        );
        let height = window.line_height();
        let caret_width = px(if ink.contrast.is_some() { Chrome::RULE } else { Chrome::HAIRLINE });
        let minimum = (line.width + caret_width).min(px(Chrome::TAB_TITLE_WIDTH));
        let full_width = form.is_some();
        let trailing = form.is_some_and(|style| !style.leading);
        let show_caret = focused && selection.is_empty() && marked.is_none();
        let caret_color = rgb(ink.text);
        let head = self.line.head();
        let previous_scroll = self.scroll;
        let record = cx.weak_entity();
        let input = cx.entity();
        let pointer = cx.weak_entity();
        let focus = self.focus.clone();

        canvas(
            move |bounds, _window, cx| {
                let viewport = (bounds.size.width - caret_width).max(px(0.0));
                let advance = line.x_for_index(display.display_byte(head));
                let left_limit = (advance - viewport).max(px(0.0));
                let right_limit = advance.min((line.width - viewport).max(px(0.0)));
                let scroll = previous_scroll.clamp(left_limit, right_limit.max(left_limit));
                let alignment = if trailing {
                    let padding = if show_caret { caret_width } else { px(0.0) };
                    (bounds.size.width - padding - line.width).max(px(0.0))
                } else {
                    px(0.0)
                };
                let origin = point(bounds.left() + alignment - scroll, bounds.top());
                let layout = Rc::new(FieldLayout { bounds, origin, line, display });
                let _ = record.update(cx, |field, _| {
                    #[cfg(windows)]
                    {
                        // GPUI anchors a single-line composition at its start.
                        let position = ime_start.map(|start| {
                            (layout.range_bounds(start..start), _window.scale_factor())
                        });
                        if field.ime_position != position && position.is_some() {
                            _window.invalidate_character_coordinates();
                        }
                        field.ime_position = position;
                    }
                    field.layout = Some(Rc::clone(&layout));
                    field.scroll = scroll;
                });
                layout
            },
            move |bounds, layout, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, input), cx);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase.bubble()
                        && event.pressed_button == Some(MouseButton::Left)
                        && pointer
                            .read_with(cx, |field, _| field.selection_pointer.is_some())
                            .unwrap_or(false)
                    {
                        let _ = pointer.update(cx, |field, cx| {
                            field.pointer_drag(event.position, window, cx);
                        });
                    }
                });
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let text_origin = point(layout.origin.x + prompt_inset, layout.origin.y);
                    let _ = layout.line.paint_background(
                        text_origin,
                        height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    let _ =
                        layout.line.paint(text_origin, height, TextAlign::Left, None, window, cx);
                    if show_caret {
                        let caret = Bounds::new(
                            point(layout.x_for_byte(head), bounds.top()),
                            size(caret_width, height),
                        );
                        window.paint_quad(fill(caret, caret_color));
                    }
                });
            },
        )
        .h(height)
        .when(full_width, |canvas| canvas.w_full())
        .when(!full_width, |canvas| canvas.w(minimum))
    }
}

fn runs_with_span(run: TextRun, mut span: TextRun, range: Range<usize>) -> Vec<TextRun> {
    span.len = range.len();
    [TextRun { len: range.start, ..run.clone() }, span, TextRun { len: run.len - range.end, ..run }]
        .into_iter()
        .filter(|run| run.len > 0)
        .collect()
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use crate::field::FormStyle;

    #[gpui::test]
    fn a_focused_search_prompt_is_displayed_only_while_the_value_is_empty(
        cx: &mut gpui::TestAppContext,
    ) {
        let prompt = "Find a command…";
        let (field, cx) = cx.add_window_view(|_, cx| {
            let style = FormStyle {
                placeholder: prompt.into(),
                secure: false,
                prompt: Prompt::Fixed(0x999999, 1.0),
                leading: true,
            };
            TextField::form("", style, cx).with_focused_placeholder(true)
        });
        cx.update(|window, cx| window.focus(&field.read(cx).focus_handle().clone(), cx));
        cx.run_until_parked();

        let expect = |cx: &mut gpui::VisualTestContext, value: &str, shown: &str| {
            cx.update(|window, cx| {
                let field = field.read(cx);
                assert!(field.focus_handle().is_focused(window));
                assert_eq!(field.text(), value);
                assert_eq!(field.layout.as_ref().unwrap().line.len(), shown.len());
            });
        };
        expect(cx, "", prompt);
        cx.simulate_input("s");
        expect(cx, "s", "s");
        cx.simulate_keystrokes("backspace");
        expect(cx, "", prompt);
    }
}
