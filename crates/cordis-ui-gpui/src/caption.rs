//! The Windows caption buttons painted in the app's own title strip.

use cordis_ui::Chrome;
use gpui::{
    AccessibleAction, App, Bounds, Global, Pixels, Role, Text, Window, WindowControlArea, canvas,
    div, prelude::*, px,
};

use crate::paint::paint;
use crate::view::Ink;

/// The desktop host's native execution of a caption button's accessible action.
pub struct CaptionActions(pub fn(&Window, WindowControlArea));

impl Global for CaptionActions {}

type CaptionArea = (WindowControlArea, Bounds<Pixels>);

/// Reports layout bounds to the Windows host for native caption hit testing.
pub struct CaptionHitTest(pub fn(&Window, Option<CaptionArea>));

impl Global for CaptionHitTest {}

pub(crate) fn begin_layout(window: &Window, cx: &App) {
    if let Some(hit_test) = cx.try_global::<CaptionHitTest>() {
        (hit_test.0)(window, None);
    }
}

pub(crate) fn control_area<E>(element: E, area: WindowControlArea, enabled: bool, cx: &App) -> E
where
    E: InteractiveElement + ParentElement + FluentBuilder,
{
    if !enabled {
        return element;
    }
    let report = cx.try_global::<CaptionHitTest>().map(|hit_test| hit_test.0);
    element.window_control_area(area).when_some(report, |element, report| {
        element.child(
            canvas(move |bounds, window, _| report(window, Some((area, bounds))), |_, (), _, _| {})
                .absolute()
                .size_full(),
        )
    })
}

pub(crate) fn buttons(ink: Ink, height: f32, window: &Window, cx: &App) -> gpui::Div {
    let invoke = cx.try_global::<CaptionActions>().map(|actions| actions.0);
    let active_label = paint(ink.text, ink.text_alpha);
    let window_label = if window.is_window_active() || ink.contrast.is_some() {
        active_label
    } else {
        paint(ink.subtle, ink.subtle_alpha)
    };
    let (zoom_id, zoom_label, zoom_glyph) = if window.is_maximized() {
        ("caption-restore", "Restore", "\u{e923}")
    } else {
        ("caption-maximize", "Maximize", "\u{e922}")
    };
    let buttons = [
        (
            "caption-minimize",
            "Minimize",
            "\u{e921}",
            WindowControlArea::Min,
            window.is_minimizable(),
        ),
        (zoom_id, zoom_label, zoom_glyph, WindowControlArea::Max, window.is_resizable()),
        ("caption-close", "Close", "\u{e8bb}", WindowControlArea::Close, true),
    ];
    div().flex().flex_none().children(buttons.map(|(id, label, glyph, area, enabled)| {
        let label_color = match (enabled, ink.contrast) {
            (true, _) => window_label,
            (false, Some(contrast)) => paint(contrast.disabled, 1.0),
            (false, None) => paint(ink.text, ink.subtle_alpha * Chrome::DISABLED_OPACITY),
        };
        let button = div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .accessibility_id(match area {
                WindowControlArea::Max => "caption-zoom",
                _ => id,
            })
            .role(Role::Button)
            .aria_label(label)
            .when(!enabled, |button| button.aria_description("Unavailable in this window"))
            .when_some(invoke.filter(|_| enabled), |button, invoke| {
                button.on_a11y_action(AccessibleAction::Click, move |_, window, _| {
                    invoke(window, area);
                })
            })
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .w(px(Chrome::CAPTION_BUTTON_WIDTH))
            .h(px(height))
            .font_family("Segoe MDL2 Assets")
            .text_size(px(Chrome::CAPTION_GLYPH))
            .text_color(label_color)
            .when(enabled, |button| {
                if let Some(contrast) = ink.contrast {
                    let fill = gpui::rgb(contrast.selection);
                    let text = gpui::rgb(contrast.selected_text);
                    button
                        .hover(move |style| style.bg(fill).text_color(text))
                        .active(move |style| style.bg(fill).text_color(text))
                } else if id == "caption-close" {
                    button
                        .hover(|style| {
                            style
                                .bg(gpui::rgb(cordis_ui::ink::system::CLOSE_HOVER))
                                .text_color(gpui::white())
                        })
                        .active(|style| {
                            style
                                .bg(gpui::rgb(cordis_ui::ink::system::CLOSE_PRESSED))
                                .text_color(gpui::white())
                        })
                } else {
                    button
                        .hover(move |style| {
                            style
                                .bg(paint(ink.text, Chrome::CAPTION_HOVER))
                                .text_color(active_label)
                        })
                        .active(move |style| {
                            style
                                .bg(paint(ink.text, Chrome::CAPTION_PRESSED))
                                .text_color(active_label)
                        })
                }
            })
            .child(Text::new_inaccessible(glyph.into()));
        control_area(button, area, enabled, cx)
    }))
}
