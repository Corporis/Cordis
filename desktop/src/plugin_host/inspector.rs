//! The inspector column and the status bar's toggles: which plugin is
//! shown, and what it shows.

use std::sync::Arc;

use cordis_desktop_core::split::PaneId;
use cordis_ui::panel::PanelEvent;
use cordis_ui_gpui::AccessoryButton;
use gpui::{AsyncWindowContext, Context, WeakEntity};

use crate::workspace::Desktop;

/// A plugin closing its own panel. `false` when the window is gone.
pub(super) fn answer_dismiss(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    plugin: String,
) -> bool {
    this.update_in(cx, |this, _, cx| {
        if this.plugins.inspector.as_deref() == Some(plugin.as_str()) {
            if this.dismiss_plugin_popup(cx) {
                return;
            }
            this.close_inspector(cx);
        }
        this.sync_plugins(cx);
    })
    .is_ok()
}

/// A plugin opening its own panel, docked. `false` when the window is gone.
pub(super) fn answer_show(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    plugin: String,
) -> bool {
    this.update_in(cx, |this, _, cx| {
        this.plugins.popup_anchor = None;
        let shell = this
            .plugins
            .accessories()
            .into_iter()
            .find(|(id, button)| id == &plugin && button.shell)
            .map(|(_, button)| button.name);
        this.plugins.inspector = Some(plugin);
        this.chrome.update(cx, |view, cx| {
            let title = shell.filter(|_| view.phone().is_some());
            let sheet = title.is_some();
            view.phone.shell_panel = sheet.then(|| this.plugins.panel.clone());
            if let Some(title) = title {
                view.phone.shell_title = title;
            }
            view.workspace.inspector = !sheet;
            view.workspace.zen = false;
            cx.notify();
        });
        this.sync_plugins(cx);
    })
    .is_ok()
}

impl Desktop {
    /// Use the native menu for status contributions hidden by the window width.
    #[cfg(windows)]
    pub(crate) fn open_status_menu(
        &self,
        indices: &[usize],
        button: cordis_ui::Rect,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        use cordis_desktop_core::tab_menu::Entry;

        let anchor = crate::choice_menu::Anchor::button(button, true);
        let accessories = self.plugins.accessories();
        let choices: Vec<_> = indices.iter().filter_map(|&index| accessories.get(index)).collect();
        let entries: Vec<_> = choices
            .iter()
            .enumerate()
            .map(|(choice, (_, accessory))| Entry::Item {
                title: accessory.name.replace(['\r', '\n', '\t'], " "),
                enabled: true,
                checked: accessory.showing,
                choice,
            })
            .collect();
        let ids: Vec<_> = choices.into_iter().map(|(id, _)| id.clone()).collect();
        let reply = anchor.show(&entries, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(id) = reply.await.ok().and_then(|choice| ids.get(choice)) else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let accessories = this.plugins.accessories();
                if let Some((index, (_, accessory))) =
                    accessories.iter().enumerate().find(|(_, (candidate, _))| candidate == id)
                {
                    this.toggle_inspector(index, accessory.status_meter.then_some(button), cx);
                    window.focus(&this.focus, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// No plugin is shown in the inspector, and the chrome closes it.
    pub(crate) fn close_inspector(&mut self, cx: &mut Context<Self>) {
        self.plugins.inspector = None;
        self.chrome.update(cx, |view, cx| {
            view.workspace.inspector = false;
            view.phone.shell_panel = None;
            cx.notify();
        });
    }

    /// Every enabled plugin on every open terminal: after one was turned
    /// on, installed, updated or reloaded.
    pub(crate) fn attach_plugins_everywhere(&mut self) {
        for pane in self.terminals.lives().map(|(id, _)| id).collect::<Vec<_>>() {
            self.attach_plugins(pane);
        }
    }

    /// A toggle on the status bar (`TabSet.toggleInspector`): the inspector
    /// on that plugin, or closed if it already is. Zen is left, since asking
    /// for the inspector is asking to leave it.
    pub(crate) fn toggle_inspector(
        &mut self,
        index: usize,
        anchor: Option<cordis_ui::Rect>,
        cx: &mut Context<Self>,
    ) {
        let Some((id, button)) = self.plugins.accessories().into_iter().nth(index) else { return };
        #[cfg(any(target_os = "macos", windows))]
        let anchor = anchor.or_else(|| {
            (self.status_page(&id).is_some() || self.status_panel(&id).is_some()).then(|| {
                self.chrome.read(cx).status_anchor(index).unwrap_or(cordis_ui::Rect {
                    x: 75.0,
                    y: 0.0,
                    width: 40.0,
                    height: 24.0,
                })
            })
        });
        if self.shown().is_none() && anchor.is_none() {
            return;
        }
        let open = self.chrome.read(cx).workspace.inspector
            || self.chrome.read(cx).phone.shell_panel.is_some()
            || self.plugins.popup_anchor.is_some();
        let showing = open && self.plugins.inspector.as_deref() == Some(id.as_str());
        self.plugins.popup_anchor =
            if cfg!(any(target_os = "macos", windows)) && !showing { anchor } else { None };
        self.plugins.popup_drag = None;
        self.plugins.inspector = (!showing).then_some(id);
        let docked = !showing && self.plugins.popup_anchor.is_none();
        self.chrome.update(cx, |view, cx| {
            let sheet = docked && button.shell && view.phone().is_some();
            view.phone.shell_panel = sheet.then(|| self.plugins.panel.clone());
            if sheet {
                view.phone.shell_title = button.name.clone();
            }
            view.workspace.inspector = docked && !sheet;
            if !showing {
                view.workspace.zen = false;
            }
            cx.notify();
        });
        self.sync_plugins(cx);
        cx.notify();
    }

    /// The inspector's panel and the status bar's toggles, from where things stand.
    pub(crate) fn sync_plugins(&mut self, cx: &mut Context<Self>) {
        if self.plugins.shutting_down {
            return;
        }
        self.settle_reconnects();
        #[cfg(windows)]
        self.persist_history();
        #[cfg(any(target_os = "macos", target_os = "ios", windows))]
        {
            self.plugins.pages.background_dirty = true;
        }
        let open = {
            let workspace = &self.chrome.read(cx).workspace;
            (workspace.inspector
                || self.chrome.read(cx).phone.shell_panel.is_some()
                || self.plugins.popup_anchor.is_some())
                && !workspace.zen
        };
        if self.plugins.inspector.is_none() {
            self.plugins.popup_anchor = None;
            self.plugins.popup_drag = None;
        }
        let wanted = match (&self.plugins.inspector, self.shown()) {
            (Some(plugin), Some(pane)) if open => Some((pane, plugin.clone())),
            _ => None,
        };
        self.mark_shown(&wanted);
        self.present(wanted.as_ref(), open, cx);
        #[cfg(any(target_os = "macos", windows))]
        if wanted.is_some()
            && self.plugins.pages.web_page.is_none()
            && self.plugins.status_panel.is_none()
            && self.plugins.popup_anchor.take().is_some()
        {
            self.chrome.update(cx, |view, cx| {
                view.workspace.inspector = true;
                cx.notify();
            });
        }
        let buttons: Vec<AccessoryButton> =
            self.plugins.accessories().into_iter().map(|(_, button)| button).collect();
        self.chrome.update(cx, |view, cx| {
            if view.accessories != buttons {
                view.accessories = buttons;
                cx.notify();
            }
        });
        self.publish_living(cx);
        self.sync_tab_chips(cx);
    }

    /// Answers the plugins waiting on a reconnect that has finished, either way.
    fn settle_reconnects(&mut self) {
        use crate::hosting::Stage;
        self.plugins.reconnects.retain(|pane, waiters| match self.terminals.stage(*pane) {
            Some(Stage::Connecting | Stage::Asking) => {
                waiters.retain(|reply| !reply.is_closed());
                !waiters.is_empty()
            }
            stage => {
                let connected = stage == Some(&Stage::Connected);
                for reply in waiters.drain(..) {
                    let _ = reply.send(connected);
                }
                false
            }
        });
    }

    /// Tells the attachment leaving the inspector, and the one arriving.
    fn mark_shown(&mut self, wanted: &Option<(PaneId, String)>) {
        let told = self.plugins.shown.take();
        self.plugins.shown = self.plugins.attachments.show(told, wanted.as_ref());
    }

    /// Puts the open plugin's inspector in the column: its view, or its panel.
    /// `open` asks for the shown plugin's status page first. A web page is
    /// shown by the platform's own web view, where there is one.
    fn present(
        &mut self,
        wanted: Option<&(PaneId, String)>,
        #[cfg_attr(
            not(any(target_os = "macos", target_os = "ios", windows)),
            expect(unused_variables)
        )]
        open: bool,
        cx: &mut Context<Self>,
    ) {
        #[cfg(any(target_os = "macos", target_os = "ios", windows))]
        if self.present_status_panel(open, cx) || self.present_page(wanted, open, cx) {
            return;
        }
        let before = (self.plugins.drawn.is_some(), self.plugins.drawn_for.clone());
        match wanted {
            Some((pane, plugin)) => match self.plugins.attachments.column(*pane, plugin) {
                cordis_desktop_core::plugins::Column::Panel(panel) => {
                    self.plugins.clear_drawn();
                    let sheet = self.chrome.read(cx).phone.shell_panel.is_some();
                    self.plugins.panel.update(cx, |view, cx| {
                        if view.shell_sheet != sheet {
                            view.shell_sheet = sheet;
                            cx.notify();
                        }
                        view.show(panel, cx);
                    });
                }
                cordis_desktop_core::plugins::Column::Drawn(any) => {
                    self.mount_or_redraw(*pane, plugin, any, cx);
                }
            },
            None => {
                self.plugins.clear_drawn();
                self.plugins.panel.update(cx, |view, cx| view.show(Default::default(), cx));
            }
        }
        let after = (self.plugins.drawn.is_some(), self.plugins.drawn_for.clone());
        if before != after {
            cx.notify();
        }
    }

    fn mount_or_redraw(
        &mut self,
        pane: PaneId,
        plugin: &str,
        any: Arc<dyn std::any::Any + Send + Sync>,
        cx: &mut Context<Self>,
    ) {
        let Ok(canvas) = any.downcast::<cordis_plugin_draw::Canvas>() else {
            self.plugins.clear_drawn();
            let panel = self
                .plugins
                .attachments
                .get_mut(pane, plugin)
                .map(|attachment| attachment.inspector())
                .unwrap_or_default();
            self.plugins.panel.update(cx, |view, cx| view.show(panel, cx));
            return;
        };
        let key = (pane, plugin.to_owned());
        let same = self.plugins.drawn_for.as_ref() == Some(&key)
            && self.plugins.drawn_canvas.as_ref().is_some_and(|have| Arc::ptr_eq(have, &canvas));
        if same {
            canvas.redraw(cx);
        } else {
            self.plugins.drawn = Some(canvas.mount(cx));
            self.plugins.drawn_canvas = Some(canvas);
            self.plugins.drawn_for = Some(key);
        }
    }

    pub(super) fn panel_event(&mut self, event: PanelEvent, cx: &mut Context<Self>) {
        // A label picks the shell. Its disclosure and toolbar buttons stay in the sheet.
        let picked = if let PanelEvent::Press(id) = &event
            && self.chrome.read(cx).phone.shell_panel.is_some()
        {
            self.plugins.panel.read(cx).panel.rows.iter().flatten().any(|item|{
                matches!(item,cordis_ui::panel::Item::Text{press:Some(target),..} if target==id)
            })
        } else {
            false
        };
        if let Some((pane, plugin)) = self.plugins.shown.clone()
            && let Some(attachment) = self.plugins.attachments.get_mut(pane, &plugin)
        {
            attachment.event(event);
        }
        if picked {
            self.close_inspector(cx);
        }
        self.sync_plugins(cx);
    }

    /// A press in the status popup's menu, for the plugin whose list it is.
    pub(super) fn status_menu_event(&mut self, event: PanelEvent, cx: &mut Context<Self>) {
        if let Some(plugin) = self.plugins.inspector.as_deref().and_then(|id| self.enabled(id)) {
            plugin.status_panel_event(event);
        }
        self.sync_plugins(cx);
    }

    pub(super) fn enabled(&self, id: &str) -> Option<Arc<dyn cordis_plugin::Plugin>> {
        self.plugins.enabled().into_iter().find(|plugin| plugin.metadata().id == id)
    }

    /// A notice was clicked: its plugin opens, and hears what it carried.
    pub(crate) fn open_notice(
        &mut self,
        id: &str,
        activation: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.show_plugin(id, cx);
        if let Some(token) = activation
            && let Some(plugin) = self.plugins.enabled().into_iter().find(|p| p.metadata().id == id)
        {
            plugin.notification_activated(token);
        }
    }

    /// A plugin's page, from outside the window: its Live Activity tapped.
    /// One that is not enabled any more opens nothing.
    pub(crate) fn open_plugin(
        &mut self,
        id: &str,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = cordis_desktop_core::live::terminal_key(id) {
            return self.open_terminal_activity(key, window, cx);
        }
        if self.enabled(id).is_none() {
            return;
        }
        crate::platform::reveal();
        window.activate_window();
        self.show_plugin(id, cx);
        self.sync(cx);
    }

    pub(crate) fn show_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.plugins.inspector.as_deref() == Some(id)
            && (self.chrome.read(cx).workspace.inspector || self.plugins.popup_anchor.is_some())
        {
            return;
        }
        if let Some(index) = self.plugins.accessories().iter().position(|(plugin, _)| plugin == id)
        {
            self.toggle_inspector(index, None, cx);
        }
    }
}
