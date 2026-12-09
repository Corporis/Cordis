//! The controls a form and an alert share: a button, a text field's frame,
//! and the focus ring around either. One height, one corner, one ring, in
//! whatever ink the window they are in draws with — Settings' own, or a
//! workspace's terminal theme. Settings and every `Dialog` draw these, so the
//! two cannot drift apart.

use gpui::{ElementId, FocusHandle, Rgba, SharedString, Stateful, div, prelude::*, px};

use crate::paint::paint;
use crate::view::Ink;
use cordis_ui::Chrome;

/// AppKit's line, as a multiple of the type: ascender to descender, where
/// GPUI's own is taller. A form's and an alert's text.
pub const LINE: f32 = 1.2;
/// The keyboard focus ring: its width, and its opacity over the accent.
pub const RING: f32 = 2.0;
const RING_ALPHA: f32 = 0.55;
/// The least width of a button that ends a form or an alert: Cancel, Save.
pub const BUTTON_MIN_WIDTH: f32 = 72.0;
/// A button that cannot be pressed.
const DISABLED_OPACITY: f32 = 0.45;
/// A field's hairline: the separator, this much stronger.
const FIELD_EDGE: f32 = 1.6;
/// A button's fill over a surface that has no control colour of its own:
/// the text colour, this faint, as Settings' grey sits over its window.
const CONTROL_WASH: f32 = 0.10;

/// How big a control is: one height for fields and buttons, one corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlSize {
    pub height: f32,
    pub radius: f32,
}

impl ControlSize {
    /// A Mac's: AppKit's regular control.
    pub const MAC: Self = Self { height: 22.0, radius: Chrome::CONTROL_RADIUS };
    /// A phone's: UIKit's.
    pub const PHONE: Self = Self { height: 32.0, radius: 8.0 };

    /// What a control takes, its focus ring's room included.
    pub fn outer(self) -> f32 {
        self.height + RING
    }
}

/// The colours a control is drawn in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlInk {
    pub chrome: Ink,
    /// Inside a text field.
    pub field: u32,
    /// A button's fill, and its opacity.
    pub control: u32,
    pub control_alpha: f32,
}

impl ControlInk {
    /// Controls on `ink`'s own surface — a workspace's theme: a field is the
    /// surface inside its hairline, a button the text colour washed over it.
    /// A contrast theme's button is the surface, framed by the ring's edge.
    pub fn on_surface(ink: Ink) -> Self {
        let (control, control_alpha) =
            if ink.contrast.is_some() { (ink.surface, 1.0) } else { (ink.text, CONTROL_WASH) };
        Self { chrome: ink, field: ink.surface, control, control_alpha }
    }

    /// The fill of what is chosen or pressed by Return, and its text.
    pub fn highlight(self) -> (u32, u32) {
        self.chrome.highlight()
    }

    /// The focus ring's colour.
    pub fn ring(self) -> Rgba {
        let alpha = if self.chrome.contrast.is_some() { 1.0 } else { RING_ALPHA };
        paint(self.chrome.accent, alpha)
    }
}

/// What a button does when pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ButtonRole {
    /// Return presses it: filled with the highlight.
    pub default: bool,
    /// It destroys something: its word is red, or its fill when it is Return's too.
    pub destructive: bool,
    /// It can be pressed. A disabled one is faint, or framed in a contrast
    /// theme's disabled colour.
    pub enabled: bool,
}

impl ButtonRole {
    pub const PLAIN: Self = Self { default: false, destructive: false, enabled: true };
}

/// The fill and shape every button-like control shares.
pub fn chip(ink: ControlInk, size: ControlSize, id: impl Into<ElementId>) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .h(px(size.outer()))
        .px(px(Chrome::SPACE_INSET - RING))
        .rounded(px(size.radius))
        .bg(paint(ink.control, ink.control_alpha))
}

/// A push button: `title` on the control fill, centred, drawn as `role`
/// says. The caller makes it pressable ([`focus_ring`], a click).
pub fn button(
    ink: ControlInk,
    size: ControlSize,
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    role: ButtonRole,
) -> Stateful<gpui::Div> {
    let title = title.into();
    let (highlight, highlighted_text) = ink.highlight();
    let danger = ink.chrome.danger;
    chip(ink, size, id)
        .role(gpui::Role::Button)
        .aria_label(title.clone())
        .justify_center()
        .map(|chip| match (role.enabled, role.default, role.destructive) {
            (true, true, true) => {
                chip.bg(paint(danger, 1.0)).text_color(paint(highlighted_text, 1.0))
            }
            (true, true, false) => {
                chip.bg(paint(highlight, 1.0)).text_color(paint(highlighted_text, 1.0))
            }
            (true, false, true) => chip.text_color(paint(danger, 1.0)),
            (true, false, false) => chip,
            (false, ..) => match ink.chrome.contrast {
                Some(colors) => chip
                    .border(px(RING))
                    .border_color(paint(colors.disabled, 1.0))
                    .text_color(paint(colors.disabled, 1.0)),
                None => chip.opacity(DISABLED_OPACITY),
            },
        })
        .child(div().min_w(px(0.0)).truncate().child(title))
}

/// A checkbox's box: AppKit's small square, a corner of a third of it.
const CHECK_BOX: f32 = 14.0;
const CHECK_RADIUS: f32 = 4.0;

/// A checkbox and its label: the box framed by a field's hairline, filled
/// with the highlight and ticked while `checked`. The caller makes it
/// pressable ([`focus_ring`], a click).
pub fn checkbox(
    ink: ControlInk,
    size: ControlSize,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
) -> Stateful<gpui::Div> {
    let label = label.into();
    let (highlight, ticked) = ink.highlight();
    let mark = div()
        .flex_none()
        .size(px(CHECK_BOX))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(CHECK_RADIUS))
        .text_size(px(CHECK_BOX - 3.0))
        .line_height(px(CHECK_BOX))
        .map(|mark| {
            if checked {
                mark.bg(paint(highlight, 1.0)).text_color(paint(ticked, 1.0)).child("✓")
            } else {
                mark.bg(paint(ink.field, 1.0)).border(px(Chrome::HAIRLINE)).border_color(paint(
                    ink.chrome.separator,
                    ink.chrome.separator_alpha * FIELD_EDGE,
                ))
            }
        });
    div()
        .id(id)
        .role(gpui::Role::CheckBox)
        .aria_label(label.clone())
        .aria_toggled(if checked { gpui::Toggled::True } else { gpui::Toggled::False })
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
        .h(px(size.outer()))
        .px(px(RING))
        .rounded(px(size.radius))
        .child(mark)
        .child(div().min_w(px(0.0)).truncate().child(label))
}

/// `element` as a stop for Tab: it holds `focus` and draws the ring while
/// the keyboard put it there. A contrast theme frames it in the text
/// colour the rest of the time. Space and Return are the caller's.
pub fn focus_ring(
    element: Stateful<gpui::Div>,
    focus: &FocusHandle,
    ink: ControlInk,
) -> Stateful<gpui::Div> {
    let ring = ink.ring();
    let border = ink
        .chrome
        .contrast
        .map_or(gpui::transparent_black(), |_| paint(ink.chrome.text, 1.0).into());
    element
        .track_focus(focus)
        .border(px(RING))
        .border_color(border)
        .focus_visible(move |style| style.border_color(ring))
}

/// A text field's frame: the field's fill inside a hairline, and the
/// accent's ring while the caret is in it. The field goes inside; the
/// caller sets its width.
pub fn field_frame(ink: ControlInk, size: ControlSize, focused: bool) -> gpui::Div {
    let border = if focused {
        ink.ring()
    } else {
        paint(ink.chrome.separator, ink.chrome.separator_alpha * FIELD_EDGE)
    };
    div()
        .min_w(px(Chrome::FIELD_MIN_WIDTH))
        .h(px(size.outer()))
        .flex()
        .items_center()
        .px(px(Chrome::SPACE_INLINE))
        .rounded(px(size.radius))
        .bg(paint(ink.field, 1.0))
        .border(px(if focused { RING } else { Chrome::HAIRLINE }))
        .border_color(border)
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use crate::Contrast;
    use gpui::{TestAppContext, size};

    struct Buttons(ControlInk, Vec<(&'static str, ButtonRole)>);

    impl gpui::Render for Buttons {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let ink = self.0;
            div().flex().gap(px(8.0)).children(self.1.iter().map(|(name, role)| {
                let name = *name;
                button(ink, ControlSize::MAC, name, name, *role).debug_selector(move || name.into())
            }))
        }
    }

    /// The colour painted under the middle of `selector`.
    fn fill(cx: &mut gpui::VisualTestContext, selector: &'static str) -> Vec<gpui::Hsla> {
        let bounds = cx.debug_bounds(selector).expect("drawn");
        cx.update(|window, _| {
            let center = bounds.center().scale(window.scale_factor());
            window
                .painted_quads()
                .iter()
                .filter(|quad| quad.bounds.contains(&center))
                .filter_map(|quad| quad.background.as_solid())
                .collect()
        })
    }

    #[gpui::test]
    fn the_default_button_is_the_accent_and_the_rest_the_control_wash(cx: &mut TestAppContext) {
        let ink = ControlInk::on_surface(Ink::for_dark(true).on(0x282A36));
        let roles = vec![
            ("cancel", ButtonRole::PLAIN),
            ("save", ButtonRole { default: true, ..ButtonRole::PLAIN }),
            ("delete", ButtonRole { destructive: true, ..ButtonRole::PLAIN }),
        ];
        let (_, cx) = cx.add_window_view(|_, _| Buttons(ink, roles));
        cx.simulate_resize(size(px(400.0), px(100.0)));
        let accent: gpui::Hsla = paint(ink.chrome.accent, 1.0).into();
        let wash: gpui::Hsla = paint(ink.chrome.text, CONTROL_WASH).into();
        assert!(fill(cx, "save").contains(&accent));
        assert!(fill(cx, "cancel").contains(&wash) && !fill(cx, "cancel").contains(&accent));
        assert!(fill(cx, "delete").contains(&wash), "a destructive verb is red words, not a fill");
    }

    #[test]
    fn a_contrast_theme_fills_with_its_selection_and_frames_its_buttons() {
        let colors = Contrast { selection: 0x00FFFF, selected_text: 0x000000, disabled: 0x3FF23F };
        let ink = ControlInk::on_surface(Ink { contrast: Some(colors), ..Ink::for_dark(true) });
        assert_eq!(ink.highlight(), (0x00FFFF, 0x000000));
        assert_eq!((ink.control, ink.control_alpha), (ink.chrome.surface, 1.0));
        assert_eq!(ink.ring(), paint(ink.chrome.accent, 1.0));
        let themed = ControlInk::on_surface(Ink::for_dark(false).on(0xFDF6E3));
        assert_eq!(themed.highlight(), (themed.chrome.accent, 0xFFFFFF));
        assert_eq!(themed.field, 0xFDF6E3, "a field is the theme's surface");
    }
}
