//! A plugin's popup over the status bar: dragged to a size, kept, and dismissed.

use cordis_desktop_core::plugins::POPUP_SIZE_KEY;
use cordis_desktop_core::sync::lock;
#[cfg(windows)]
use cordis_ui::{Chrome, Rect};
use gpui::Context;

use super::Plugins;
use crate::workspace::Desktop;

/// How wide and tall a plugin's popup may be dragged.
pub(super) const POPUP_WIDTHS: std::ops::RangeInclusive<f32> = 280.0..=560.0;
pub(super) const POPUP_HEIGHTS: std::ops::RangeInclusive<f32> = 72.0..=720.0;

pub(super) fn popup_height(height: f32) -> f32 {
    height.clamp(*POPUP_HEIGHTS.start(), *POPUP_HEIGHTS.end())
}

#[cfg(windows)]
const POPUP_INSET: f32 = 8.0;
#[cfg(windows)]
const POPUP_GAP: f32 = 4.0;

/// The adjustable upper corner of a Windows page popup.
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PopupGrip {
    Left,
    Right,
}

#[cfg(windows)]
impl PopupGrip {
    pub(crate) fn at(anchor: Rect, width: f32) -> Self {
        if anchor.x + anchor.width * 0.5 >= width * 0.5 { Self::Left } else { Self::Right }
    }
}

/// The fixed corner and available space for an open page popup.
#[cfg(windows)]
#[derive(Clone, Copy)]
pub(super) struct PopupLayout {
    grip: PopupGrip,
    fixed_x: f32,
    bottom: f32,
    maximum: (f32, f32),
}

#[cfg(windows)]
impl PopupLayout {
    pub(super) fn new(anchor: Rect, window_width: f32) -> Self {
        let left = POPUP_INSET;
        let right = (window_width - POPUP_INSET).max(left);
        let width = (right - left).min(*POPUP_WIDTHS.end());
        let grip = PopupGrip::at(anchor, window_width);
        let fixed_x = match grip {
            PopupGrip::Left => (anchor.x + anchor.width).clamp(left + width, right),
            PopupGrip::Right => anchor.x.clamp(left, right - width),
        };
        let bottom = anchor.y - POPUP_GAP;
        let height = (bottom - Chrome::TITLEBAR - POPUP_INSET).clamp(0.0, *POPUP_HEIGHTS.end());
        Self { grip, fixed_x, bottom, maximum: (width, height) }
    }

    pub(super) fn rect(self, (width, height): (f32, f32)) -> Rect {
        let width = width.min(self.maximum.0);
        let height = height.min(self.maximum.1);
        let x = if self.grip == PopupGrip::Left { self.fixed_x - width } else { self.fixed_x };
        Rect { x, y: self.bottom - height, width, height }
    }
}

#[cfg(windows)]
pub(super) struct PopupDrag {
    start: gpui::Point<gpui::Pixels>,
    visible: Rect,
    layout: PopupLayout,
    preferred: (f32, f32),
    size: (f32, f32),
}

#[cfg(windows)]
impl PopupDrag {
    fn new(
        start: gpui::Point<gpui::Pixels>,
        visible: Rect,
        layout: PopupLayout,
        preferred: (f32, f32),
    ) -> Self {
        Self { start, visible, layout, preferred, size: preferred }
    }

    pub(super) fn size(&self) -> (f32, f32) {
        self.size
    }

    fn update(&mut self, position: gpui::Point<gpui::Pixels>) -> bool {
        let delta = position - self.start;
        let dx = f32::from(delta.x);
        let outward = if self.layout.grip == PopupGrip::Left { -dx } else { dx };
        let width = resize_axis(
            self.preferred.0,
            self.visible.width,
            outward,
            *POPUP_WIDTHS.start(),
            self.layout.maximum.0,
        );
        let height = resize_axis(
            self.preferred.1,
            self.visible.height,
            -f32::from(delta.y),
            *POPUP_HEIGHTS.start(),
            self.layout.maximum.1,
        );
        let size = (width, height);
        std::mem::replace(&mut self.size, size) != size
    }
}

#[cfg(windows)]
fn resize_axis(preferred: f32, visible: f32, movement: f32, minimum: f32, maximum: f32) -> f32 {
    if movement.abs() < 2.0 {
        return preferred;
    }
    let size = (visible + movement).clamp(minimum.min(maximum), maximum);
    if size != visible { size } else { preferred }
}

impl Plugins {
    /// Keeps the size a popup was dragged to; empty forgets it. Not kept,
    /// the popup only opens at its default size next time.
    fn remember_popup_size(&self, plugin: &str, size: &str) {
        let mut store = lock(&self.store);
        if let Err(error) = store.set(plugin, POPUP_SIZE_KEY, size) {
            eprintln!("cordis-desktop: plugins: {plugin}: popup size: {error}");
        }
    }
}

impl Desktop {
    #[cfg(windows)]
    pub(crate) fn move_status_popup_anchor(
        &mut self,
        index: usize,
        anchor: cordis_ui::Rect,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.popup_anchor.is_some_and(|previous| previous != anchor)
            && self
                .plugins
                .accessories()
                .get(index)
                .is_some_and(|(id, _)| self.plugins.inspector.as_deref() == Some(id.as_str()))
        {
            self.plugins.popup_anchor = Some(anchor);
            cx.notify();
        }
    }

    pub(crate) fn begin_plugin_popup_resize(
        &mut self,
        event: &gpui::MouseDownEvent,
        rect: cordis_ui::Rect,
        cx: &mut Context<Self>,
    ) {
        if event.click_count == 2 {
            #[cfg(windows)]
            {
                self.plugins.popup_drag = None;
            }
            if let Some(plugin) = &self.plugins.inspector {
                self.plugins.popup_sizes.remove(plugin);
                self.plugins.remember_popup_size(plugin, "");
                cx.notify();
            }
        } else {
            #[cfg(not(windows))]
            {
                self.plugins.popup_drag = Some((event.position, rect));
            }
            #[cfg(windows)]
            if let (Some(anchor), Some(plugin), Some(page)) = (
                self.plugins.popup_anchor,
                self.plugins.inspector.as_deref(),
                self.plugins.pages.web_page.as_ref(),
            ) {
                let width = self.chrome.read(cx).workspace.width;
                let anchor = Rect { y: rect.y + rect.height + POPUP_GAP, ..anchor };
                let layout = PopupLayout::new(anchor, width);
                let preferred = self.preferred_popup_size(plugin, page);
                self.plugins.popup_drag =
                    Some(PopupDrag::new(event.position, rect, layout, preferred));
            }
        }
    }

    #[cfg(windows)]
    pub(crate) fn cancel_plugin_popup_resize(&mut self, cx: &mut Context<Self>) {
        if self.plugins.popup_drag.take().is_some_and(|drag| drag.size != drag.preferred) {
            cx.notify();
        }
    }

    #[cfg(windows)]
    pub(crate) fn resize_plugin_popup(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        ended: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.plugins.popup_drag.as_mut() else { return false };
        if drag.update(position) {
            cx.notify();
        }
        if ended
            && let Some(drag) = self.plugins.popup_drag.take()
            && drag.size != drag.preferred
            && let Some(plugin) = &self.plugins.inspector
        {
            self.plugins.popup_sizes.insert(plugin.clone(), drag.size);
            self.plugins.remember_popup_size(plugin, &serde_json::json!(drag.size).to_string());
        }
        true
    }

    #[cfg(not(windows))]
    pub(crate) fn resize_plugin_popup(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        ended: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((start, rect)) = self.plugins.popup_drag else { return false };
        if ended {
            self.plugins.popup_drag = None;
        }
        let delta = position - start;
        if let Some(plugin) = &self.plugins.inspector
            && (delta.x.abs() >= gpui::px(2.0)
                || delta.y.abs() >= gpui::px(2.0)
                || self.plugins.popup_sizes.contains_key(plugin))
        {
            let width =
                (rect.width + f32::from(delta.x)).clamp(*POPUP_WIDTHS.start(), *POPUP_WIDTHS.end());
            let height = popup_height(rect.height - f32::from(delta.y));
            self.plugins.popup_sizes.insert(plugin.clone(), (width, height));
            if ended {
                let size = serde_json::json!([width, height]).to_string();
                self.plugins.remember_popup_size(plugin, &size);
            }
            cx.notify();
        }
        true
    }

    pub(crate) fn dismiss_plugin_popup(&mut self, cx: &mut Context<Self>) -> bool {
        if self.plugins.popup_anchor.take().is_none() {
            return false;
        }
        #[cfg(windows)]
        if let Some(view) = self.plugins.pages.web_view.as_ref() {
            // Return native keyboard focus from WebView2 before closing the child.
            view.set_interactive(false);
        }
        self.plugins.inspector = None;
        self.plugins.popup_drag = None;
        self.sync_plugins(cx);
        cx.notify();
        true
    }

    #[cfg(windows)]
    pub(crate) fn dismiss_plugin_popup_and_focus(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.dismiss_plugin_popup(cx) {
            return false;
        }
        window.focus(&self.focus, cx);
        true
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use gpui::{point, px};

    #[test]
    fn a_popup_corner_follows_the_pointer_while_the_opposite_corner_stays_put() {
        for (x, grip, dx) in [(96.0, PopupGrip::Right, 48.0), (1060.0, PopupGrip::Left, -48.0)] {
            let anchor = Rect { x, y: 680.0, width: 26.0, height: 24.0 };
            let layout = PopupLayout::new(anchor, 1200.0);
            assert_eq!(layout.grip, grip);
            let preferred = (380.0, 180.0);
            let before = layout.rect(preferred);
            let moving_edge =
                |rect: Rect| if grip == PopupGrip::Left { rect.x } else { rect.x + rect.width };
            let fixed_edge =
                |rect: Rect| if grip == PopupGrip::Left { rect.x + rect.width } else { rect.x };
            let start = point(px(moving_edge(before)), px(before.y));
            let mut drag = PopupDrag::new(start, before, layout, preferred);
            assert!(drag.update(start + point(px(dx), px(-33.0))));
            let after = layout.rect(drag.size());
            assert_eq!(after.width, before.width + 48.0);
            assert_eq!(moving_edge(after), moving_edge(before) + dx);
            assert_eq!(fixed_edge(after), fixed_edge(before));
            assert_eq!(after.y, before.y - 33.0);
            assert_eq!(after.y + after.height, before.y + before.height);
        }
    }

    #[test]
    fn dragging_in_a_narrow_window_only_changes_the_axes_that_resize() {
        let anchor = Rect { x: 458.0, y: 310.0, width: 26.0, height: 24.0 };
        let layout = PopupLayout::new(anchor, 500.0);
        let preferred = (560.0, 640.0);
        let before = layout.rect(preferred);
        assert_eq!((before.width, before.height), (484.0, 266.0));
        assert_eq!(before.y, Chrome::TITLEBAR + POPUP_INSET);
        let start = point(px(before.x), px(before.y));
        let mut drag = PopupDrag::new(start, before, layout, preferred);
        assert!(!drag.update(start + point(px(1.0), px(1.0))));
        assert!(!drag.update(start + point(px(-50.0), px(-50.0))));
        assert_eq!(drag.size(), preferred);

        assert!(drag.update(start + point(px(80.0), px(-25.0))));
        assert_eq!(drag.size(), (404.0, 640.0));
        assert!(drag.update(start + point(px(-1.0), px(40.0))));
        assert_eq!(drag.size(), (560.0, 226.0));
        assert!(drag.update(start));
        assert_eq!(drag.size(), preferred);
    }
}
