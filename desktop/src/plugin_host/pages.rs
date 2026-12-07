//! Plugins' native web pages: the one covering the inspector or its
//! popup, and those running unseen behind it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use cordis_desktop_core::plugins::POPUP_SIZE_KEY;
use cordis_desktop_core::split::PaneId;
use cordis_desktop_core::sync::lock;
use cordis_desktop_core::web_plugins::{PageCall, WebPage};
#[cfg(windows)]
use cordis_view::SurfaceOverlay;
use gpui::{Context, Window};

use super::Plugins;
#[cfg(windows)]
use super::popup::PopupLayout;
use super::popup::{POPUP_HEIGHTS, POPUP_WIDTHS, popup_height};
use crate::platform::{self, PageView};
use crate::workspace::Desktop;

/// A popup nobody has resized: this wide, and as tall as its page says,
/// or as this when the page has not said.
const POPUP_WIDTH: f32 = 460.0;
const POPUP_CONTENT_HEIGHT: f32 = 96.0;
/// A plugin's list over its meter, drawn as a menu: this wide, and its rows
/// shown up to this tall before they scroll.
const MENU_WIDTH: f32 = 380.0;
const MENU_LIST: f32 = 16.0 * cordis_ui_gpui::menu::MENU_ROW;

/// Where a plugin's menu opens: from the meter, as a menu opens from its
/// title, its bottom as far above the status bar as the host picker's.
fn menu_rect(
    anchor: cordis_ui::Rect,
    status: cordis_ui::Rect,
    window_width: f32,
    height: f32,
) -> cordis_ui::Rect {
    use cordis_ui::Chrome;
    use cordis_ui_gpui::menu::MENU_GAP;
    let inset = Chrome::SPACE_INSET;
    let width = MENU_WIDTH.min((window_width - inset * 2.0).max(0.0));
    let height = height.min((status.y - MENU_GAP - Chrome::TITLEBAR).max(0.0));
    cordis_ui::Rect {
        x: anchor.x.clamp(inset, (window_width - width - inset).max(inset)),
        y: status.y - MENU_GAP - height,
        width,
        height,
    }
}

/// The plugins' web views.
pub(super) struct PageState {
    /// The page covering the inspector, when the open plugin names one.
    pub(super) web_page: Option<WebPage>,
    pub(super) web_view: Option<PageView>,
    web_view_for: Option<(WebPage, bool)>,
    /// A page that failed to open, by its files and its call. It is not tried again.
    web_failed: Option<(PathBuf, PathBuf, usize)>,
    background_pages: HashMap<String, Option<PageView>>,
    pub(super) background_dirty: bool,
}

impl PageState {
    pub(super) fn new() -> Self {
        Self {
            web_page: None,
            web_view: None,
            web_view_for: None,
            web_failed: None,
            background_pages: HashMap::new(),
            background_dirty: true,
        }
    }

    fn hide(&mut self) {
        self.web_view = None;
        self.web_view_for = None;
    }

    /// Every view gone, as the window closes.
    pub(super) fn close_all(&mut self) {
        self.hide();
        self.background_pages.clear();
        self.web_page = None;
    }

    pub(super) fn flush(&mut self) {
        if let Some(view) = &mut self.web_view {
            view.flush();
        }
        for view in self.background_pages.values_mut().flatten() {
            view.flush();
        }
    }

    #[cfg(windows)]
    pub(super) fn take_popup_escape(&self) -> bool {
        self.web_view.as_ref().is_some_and(PageView::take_popup_escape)
            && self.web_page.as_ref().is_some_and(|page| self.showing(page, true))
    }

    /// The allocation behind `call`. A trait-object pointer is fat, so the
    /// data address is what distinguishes one attachment from the next.
    fn call_key(call: &Arc<dyn PageCall>) -> usize {
        Arc::as_ptr(call) as *const () as usize
    }

    fn failed(&self, page: &WebPage) -> bool {
        self.web_failed.as_ref().is_some_and(|(root, entry, call)| {
            root == &page.root && entry == &page.entry && *call == Self::call_key(&page.call)
        })
    }

    /// The view on screen is this page, opened as a popup or not as asked.
    fn showing(&self, page: &WebPage, popup: bool) -> bool {
        self.web_view.is_some()
            && self.web_view_for.as_ref().is_some_and(|(opened, was_popup)| {
                *was_popup == popup
                    && opened.root == page.root
                    && opened.entry == page.entry
                    && Arc::ptr_eq(&opened.call, &page.call)
            })
    }

    /// Opens `page` over `rect`; one that will not open is not tried again.
    fn open(
        &mut self,
        window: &Window,
        page: WebPage,
        rect: cordis_ui::Rect,
        popup: bool,
        #[cfg(windows)] overlays: &[SurfaceOverlay],
        #[cfg(windows)] look: platform::PageLook,
    ) {
        self.hide();
        match PageView::open(
            window,
            &page,
            rect,
            false,
            popup,
            #[cfg(windows)]
            overlays,
            #[cfg(windows)]
            Some(look),
        ) {
            Ok(view) => {
                self.web_view_for = Some((page, popup));
                self.web_view = Some(view);
            }
            Err(error) => {
                eprintln!("cordis-desktop: plugin page: {error}");
                self.web_failed = Some((page.root, page.entry, Self::call_key(&page.call)));
                self.hide();
            }
        }
    }

    /// Moves the open view to `rect`.
    fn place(
        &mut self,
        rect: cordis_ui::Rect,
        window: &Window,
        #[cfg(windows)] overlays: &[SurfaceOverlay],
        #[cfg(windows)] look: platform::PageLook,
    ) {
        let Some(view) = self.web_view.as_mut() else { return };
        #[cfg(windows)]
        view.set_look(look);
        view.place(
            rect,
            window,
            #[cfg(windows)]
            overlays,
        );
        // It waited for the network rules and they never came: it is a
        // page that failed to open, like any other.
        if view.refused() {
            eprintln!("cordis-desktop: plugin page could not apply its isolation rules");
            if let Some(page) = self.web_page.clone() {
                self.web_failed = Some((page.root, page.entry, Self::call_key(&page.call)));
            }
            self.hide();
        }
    }
}

impl Plugins {
    pub(super) fn drop_plugin_pages(&mut self, id: &str) {
        self.pages.background_pages.remove(id);
        if self.inspector.as_deref() == Some(id) {
            self.pages.hide();
        }
    }
}

impl Desktop {
    pub(super) fn status_page(&self, id: &str) -> Option<WebPage> {
        self.enabled(id)?;
        self.plugins.registry.package(id)?.status_page(self.plugins.host(id))
    }

    /// The list the plugin's status contribution hands the host to draw.
    pub(super) fn status_panel(&self, id: &str) -> Option<cordis_plugin::Panel> {
        self.enabled(id)?.status_panel()
    }

    /// The popup over the status meter shows the open plugin's list, drawn
    /// by the host. `false` when it has none, or no popup is up.
    pub(super) fn present_status_panel(&mut self, open: bool, cx: &mut Context<Self>) -> bool {
        let panel = (open && self.plugins.popup_anchor.is_some())
            .then(|| self.plugins.inspector.as_deref().and_then(|id| self.status_panel(id)))
            .flatten();
        self.plugins.status_panel =
            panel.as_ref().map(|panel| cordis_ui_gpui::menu_view_height(panel, MENU_LIST));
        let Some(panel) = panel else { return false };
        self.plugins.clear_drawn();
        self.plugins.pages.web_page = None;
        self.plugins.menu.update(cx, |view, cx| view.show(panel, cx));
        cx.notify();
        true
    }

    pub(crate) fn activate_plugin_notification(
        &mut self,
        id: &str,
        token: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self.enabled(id) else { return };
        let listed = plugin.status_panel().is_some();
        if !listed && self.status_page(id).is_none() {
            return;
        }
        // After Hide the window is ordered out and off the Dock: bring both back.
        platform::reveal();
        window.activate_window();
        self.show_plugin(id, cx);
        if listed {
            plugin.notification_activated(token);
        } else if let Some(page) = &self.plugins.pages.web_page {
            page.call.activate(token);
        }
        self.sync(cx);
    }

    /// The open attachment's page covers the column. `false` leaves the
    /// panel or the painted view in place.
    pub(super) fn present_page(
        &mut self,
        wanted: Option<&(PaneId, String)>,
        open: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let page = open
            .then(|| self.plugins.inspector.as_deref().and_then(|id| self.status_page(id)))
            .flatten()
            .or_else(|| {
                wanted.and_then(|(pane, plugin)| self.plugins.attachments.page(*pane, plugin))
            });
        let Some(page) = page.filter(|page| !self.plugins.pages.failed(page)) else {
            if self.plugins.pages.web_page.take().is_some() {
                cx.notify();
            }
            return false;
        };
        self.plugins.clear_drawn();
        let panel = wanted
            .and_then(|(pane, plugin)| self.plugins.attachments.get(*pane, plugin))
            .map(|attachment| attachment.inspector())
            .unwrap_or_default();
        self.plugins.panel.update(cx, |view, cx| view.show(panel, cx));
        self.plugins.pages.web_page = Some(page);
        // A reply from the page is flushed on the next frame.
        cx.notify();
        true
    }

    pub(crate) fn plugin_popup(
        &self,
        status: cordis_ui::Rect,
        width: f32,
    ) -> Option<(cordis_ui::Rect, cordis_ui::Rect)> {
        let mut anchor = self.plugins.popup_anchor?;
        anchor.y = status.y;
        let Some(page) = self.plugins.pages.web_page.as_ref() else {
            return self
                .plugins
                .status_panel
                .map(|height| (anchor, menu_rect(anchor, status, width, height)));
        };
        let plugin = self.plugins.inspector.as_ref()?;
        #[cfg(windows)]
        let rect = {
            let size = self
                .plugins
                .popup_drag
                .as_ref()
                .map(super::popup::PopupDrag::size)
                .unwrap_or_else(|| self.preferred_popup_size(plugin, page));
            PopupLayout::new(anchor, width).rect(size)
        };
        #[cfg(not(windows))]
        let rect = {
            let (preferred_width, preferred_height) = self.preferred_popup_size(plugin, page);
            let panel_width = preferred_width.min((width - 16.0).max(0.0));
            let panel_height = preferred_height.min((status.y - 12.0).max(0.0));
            let x = (anchor.x + anchor.width * 0.5 - panel_width * 0.5)
                .clamp(8.0, (width - panel_width - 8.0).max(8.0));
            cordis_ui::Rect {
                x,
                y: status.y - panel_height - 4.0,
                width: panel_width,
                height: panel_height,
            }
        };
        Some((anchor, rect))
    }

    pub(super) fn preferred_popup_size(&self, plugin: &str, page: &WebPage) -> (f32, f32) {
        self.plugins
            .popup_sizes
            .get(plugin)
            .copied()
            .or_else(|| {
                let store = lock(&self.plugins.store);
                let value = store.get(plugin, POPUP_SIZE_KEY)?;
                serde_json::from_str::<(f32, f32)>(&value).ok().filter(|(width, height)| {
                    POPUP_WIDTHS.contains(width) && POPUP_HEIGHTS.contains(height)
                })
            })
            .unwrap_or_else(|| {
                let content = page.call.panel_height().unwrap_or(POPUP_CONTENT_HEIGHT);
                (POPUP_WIDTH, popup_height(content + crate::canvas::PAGE_POPUP_HEADER))
            })
    }

    /// Lays the open page over `rect`. No rect, or no page, removes the view.
    pub(crate) fn place_plugin_page(
        &mut self,
        rect: Option<cordis_ui::Rect>,
        #[cfg(target_os = "macos")] obscured: bool,
        #[cfg(windows)] interactive: bool,
        window: &Window,
        #[cfg(windows)] overlays: &[SurfaceOverlay],
        #[cfg(windows)] look: platform::PageLook,
    ) {
        self.place_background_pages(window);
        let pages = &mut self.plugins.pages;
        let (Some(rect), Some(page)) = (rect, pages.web_page.as_ref()) else {
            pages.hide();
            return;
        };
        if pages.failed(page) {
            pages.hide();
            return;
        }
        let popup = self.plugins.popup_anchor.is_some();
        let same = pages.showing(page, popup);
        #[cfg(target_os = "macos")]
        if obscured {
            if same && let Some(view) = pages.web_view.as_mut() {
                view.place(cordis_ui::Rect { width: 0.0, ..rect }, window);
            } else {
                pages.hide();
            }
            return;
        }
        if same {
            pages.place(
                rect,
                window,
                #[cfg(windows)]
                overlays,
                #[cfg(windows)]
                look,
            );
        } else {
            let page = page.clone();
            pages.open(
                window,
                page,
                rect,
                popup,
                #[cfg(windows)]
                overlays,
                #[cfg(windows)]
                look,
            );
        }
        #[cfg(windows)]
        if let Some(view) = &pages.web_view {
            view.set_interactive(interactive);
        }
    }

    #[cfg(windows)]
    pub(crate) fn set_plugin_tooltip(&mut self, tooltip: Option<SurfaceOverlay>, window: &Window) {
        if let Some(view) = &mut self.plugins.pages.web_view {
            view.set_tooltip_overlay(tooltip, window);
        }
    }

    fn place_background_pages(&mut self, window: &Window) {
        let rect = cordis_ui::Rect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };
        if std::mem::take(&mut self.plugins.pages.background_dirty) {
            let enabled = self.plugins.enabled();
            self.plugins
                .pages
                .background_pages
                .retain(|id, _| enabled.iter().any(|plugin| plugin.metadata().id == *id));
            for plugin in enabled {
                let id = plugin.metadata().id;
                if self.plugins.pages.background_pages.contains_key(&id) {
                    continue;
                }
                let package = self.plugins.registry.package(&id);
                let page =
                    package.and_then(|package| package.background_page(self.plugins.host(&id)));
                let view = page.and_then(|page| {
                    PageView::open(
                        window,
                        &page,
                        rect,
                        true,
                        false,
                        #[cfg(windows)]
                        &[],
                        #[cfg(windows)]
                        None,
                    )
                    .map_err(|error| eprintln!("cordis-desktop: plugin background page: {error}"))
                    .ok()
                });
                self.plugins.pages.background_pages.insert(id, view);
            }
        }
        for view in self.plugins.pages.background_pages.values_mut().flatten() {
            view.place(
                rect,
                window,
                #[cfg(windows)]
                &[],
            );
        }
    }
}
