//! A plugin's popup over the status bar: dragged to a size, kept, and dismissed.

use gpui::Context;
use tether_desktop_core::plugins::POPUP_SIZE_KEY;
use tether_desktop_core::sync::lock;

use super::Plugins;
use crate::workspace::Desktop;

/// How wide and tall a plugin's popup may be dragged.
pub(super) const POPUP_WIDTHS: std::ops::RangeInclusive<f32> = 280.0..=560.0;
pub(super) const POPUP_HEIGHTS: std::ops::RangeInclusive<f32> = 72.0..=720.0;

pub(super) fn popup_height(height: f32) -> f32 {
    height.clamp(*POPUP_HEIGHTS.start(), *POPUP_HEIGHTS.end())
}

impl Plugins {
    /// Keeps the size a popup was dragged to; empty forgets it. Not kept,
    /// the popup only opens at its default size next time.
    fn remember_popup_size(&self, plugin: &str, size: &str) {
        let mut store = lock(&self.store);
        if let Err(error) = store.set(plugin, POPUP_SIZE_KEY, size) {
            eprintln!("tether-desktop: plugins: {plugin}: popup size: {error}");
        }
    }
}

impl Desktop {
    pub(crate) fn begin_plugin_popup_resize(
        &mut self,
        event: &gpui::MouseDownEvent,
        rect: tether_ui::Rect,
        cx: &mut Context<Self>,
    ) {
        if event.click_count == 2 {
            if let Some(plugin) = &self.plugins.inspector {
                self.plugins.popup_sizes.remove(plugin);
                self.plugins.remember_popup_size(plugin, "");
                cx.notify();
            }
        } else {
            self.plugins.popup_drag = Some((event.position, rect));
        }
    }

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
        self.plugins.inspector = None;
        self.plugins.popup_drag = None;
        self.sync_plugins(cx);
        cx.notify();
        true
    }
}
