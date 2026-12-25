//! Each terminal's view as the workspace hears it: the view's events mapped
//! to the workspace's actions, and the hooks it answers — typed input goes
//! through the plugins' queue, and a wheel is offered to the plugins first.

use std::path::PathBuf;
use std::sync::Arc;

use cordis_core::TerminalSession;
use cordis_core::terminal::{Input, Key, KeyAction, Link, Modifiers};
use cordis_desktop_core::split::PaneId;
use cordis_plugin::WheelClaim;
use cordis_view::keys::OptionAsMeta;
use cordis_view::{ChildSurface, TerminalEvent, TerminalStyle, TerminalView, Wheel, WheelRoute};
use gpui::{App, AppContext, ClipboardItem, Context, Focusable, IntoElement, Window};

use super::Desktop;
use crate::pane::Pane;

impl Desktop {
    /// A view of `session` for terminal `id`, wired to the workspace.
    pub(crate) fn terminal_pane(
        &mut self,
        id: PaneId,
        session: Arc<TerminalSession>,
        surface: ChildSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        let style = self.terminal_style(cx);
        let view = cx.new(|cx| TerminalView::new(session.clone(), surface, style, cx));
        let desktop = cx.entity().downgrade();
        let option = option_as_meta(cx);
        #[cfg(windows)]
        let tip_radius = gpui::px(crate::theme::current(cx).chrome.radius.popover);
        view.update(cx, |view, _| {
            view.set_option_as_meta(option);
            let typed = desktop.clone();
            let owner = window.window_handle();
            view.route_input(move |input, cx| {
                match typed.update(cx, |this, _| this.typed(id, input)) {
                    // After this view's update: a reconnect gives it a new session.
                    Ok(true) => {
                        let desktop = typed.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |_, window, cx| {
                                desktop.update(cx, |this, cx| {
                                    this.reconnect_pane(id, window, cx);
                                    this.sync(cx);
                                })
                            });
                        });
                    }
                    Ok(false) => {}
                    Err(error) => eprintln!("cordis-desktop: input: {error}"),
                }
            });
            let wheeled = desktop.clone();
            view.claim_wheel(move |wheel, cx| {
                let claimed =
                    wheeled.update(cx, |this, _| this.plugins.claim_wheel(id, plugin_wheel(wheel)));
                claimed.map_or(WheelRoute::Pass, route)
            });
            let link_tip = move |hint: &str, _: &mut Window, cx: &mut App| {
                cordis_ui_gpui::tip_card(crate::theme::current(cx).chrome, hint).into_any_element()
            };
            #[cfg(windows)]
            view.set_rounded_link_tip(tip_radius, link_tip);
            #[cfg(not(windows))]
            view.set_link_tip(link_tip);
        });
        let ended = session.clone();
        let events = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            this.terminal_event(id, &ended, event, window, cx);
        });
        Pane::new(session, view, events)
    }

    fn terminal_event(
        &mut self,
        id: PaneId,
        session: &Arc<TerminalSession>,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _doing = cordis_desktop_core::stall::doing("terminal event");
        match event {
            TerminalEvent::Pressed => {
                self.select(id, cx);
                // A tap on a phone's terminal brings its keyboard up.
                if self.on_phone(cx) {
                    window.request_virtual_keyboard();
                }
            }
            TerminalEvent::Changed => {
                self.terminal_changed(id, cx);
                self.found_changed(id, cx);
                self.guard_changed(id, cx);
            }
            TerminalEvent::Ended(_) => {
                self.stopped(id, session, window, cx);
                #[cfg(windows)]
                if self.terminals.live(id).is_some_and(|pane| Arc::ptr_eq(&pane.session, session)) {
                    self.terminal_progress(id, None, cx);
                }
            }
            TerminalEvent::LinkActivated(link) => self.open_link(id, link, cx),
            TerminalEvent::ContextMenu(link) => {
                self.select(id, cx);
                self.open_terminal_menu(id, link.clone(), window, cx)
            }
            TerminalEvent::Clipboard(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            }
            TerminalEvent::FilesDropped(paths) => {
                self.drop_files(id, paths);
                self.select(id, cx);
            }
            TerminalEvent::SurfaceFailed(problem) => self.surface_failed(id, problem, cx),
            // A chip is named from the program in front and the directory
            // (`refreshLabels`), not from the title a program sets.
            TerminalEvent::TitleChanged(_) => {}
            TerminalEvent::Notice(notice) => self.terminal_notice(id, notice, cx),
            TerminalEvent::Progress(progress) => {
                #[cfg(windows)]
                if !self.is_live(id)
                    || !self
                        .terminals
                        .live(id)
                        .is_some_and(|pane| Arc::ptr_eq(&pane.session, session))
                {
                    return;
                }
                self.terminal_progress(id, *progress, cx);
            }
            TerminalEvent::Zoom(step) => self.step_text_size(Some(*step), cx),
            TerminalEvent::Picked(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
            }
            TerminalEvent::Latched(held) => self.show_latch(*held, cx),
        }
    }

    /// The screen changed: what the chip is named from, and the history.
    fn terminal_changed(&mut self, id: PaneId, cx: &mut Context<Self>) {
        let renamed = self.terminals.live_mut(id).is_some_and(Pane::refresh_labels);
        self.check_history(id, cx);
        if renamed {
            self.sync(cx);
        }
    }

    /// A terminal that cannot be drawn says so once, naming its host; it is
    /// not tried again until its size changes.
    fn surface_failed(&mut self, id: PaneId, problem: &str, cx: &mut Context<Self>) {
        let Some(record) = self.terminals.get_mut(id).filter(|record| !record.told.surface) else {
            return;
        };
        record.told.surface = true;
        let title = format!("Could Not Draw Terminal for {}", self.host_name(id));
        self.tell(cordis_desktop_core::dialog::Dialog::notice(title, problem.to_owned()), cx);
    }

    /// A web page opens in the browser; a path, with the tab's plugins.
    fn open_link(&mut self, pane: PaneId, link: &Link, cx: &mut Context<Self>) {
        if let Some(address) = cordis_view::links::web_address(link) {
            cx.open_url(address);
        } else if let Some(file) = self.file_link(pane, link, cx) {
            self.open_printed_path(pane, file, None);
        }
    }

    /// Paths on the shell's machine, typed at its prompt as words, with no
    /// Return, behind any key still waiting for it.
    pub(crate) fn paste_paths(&self, pane: PaneId, paths: &[String]) {
        let Some(session) = self.terminals.live(pane).map(|target| target.session.clone()) else {
            return;
        };
        let text = cordis_desktop_core::dropped::words_for_session(paths, &session);
        if text.is_empty() {
            return;
        }
        let waits = self.plugins.input_waits(pane);
        self.plugins.dispatch_key(pane, Input::Paste(text), waits, move |input| {
            if let Err(error) = session.send(&input) {
                eprintln!("cordis-desktop: drop: {error}");
            }
        });
    }

    /// Files from this machine: a local shell types their paths; elsewhere a
    /// path here means nothing there, so the first plugin to take them decides.
    fn drop_files(&mut self, pane: PaneId, paths: &[PathBuf]) {
        let local = self.terminals.host(pane) == Some(cordis_desktop_core::hosts::LOCAL_ID);
        if local {
            let paths: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
            if let Some(target) = self.terminals.live(pane) {
                target.type_paths(&paths);
            }
            return;
        }
        let paths: Vec<String> = paths.iter().map(|path| path.display().to_string()).collect();
        self.plugins.offer_files(pane, &paths);
    }

    /// What was typed in `id`. Return in a terminal the status bar offers
    /// to reconnect asks for it again, as that button does: `true` then,
    /// and nothing is sent.
    pub(crate) fn typed(&self, id: PaneId, input: Input) -> bool {
        if !self.is_live(id) && is_return(&input) && self.offers_reconnect(id) {
            return true;
        }
        self.send_to(id, input);
        false
    }

    /// Typed input for terminal `id`, through the plugins' queue: sent now
    /// when it is idle and the shell is at its prompt.
    /// What was typed in `id`: to it, and while its tab broadcasts, to
    /// every other terminal there that is live, as if typed in each.
    pub(crate) fn send_to(&self, id: PaneId, input: Input) {
        let others: Vec<PaneId> = self
            .workspaces
            .containing(id)
            .filter(|page| self.broadcasting.contains(&page.id))
            .map(|page| page.terminals.iter().copied().filter(|other| *other != id).collect())
            .unwrap_or_default();
        for other in others {
            self.send_one(other, input.clone());
        }
        self.send_one(id, input);
    }

    pub(super) fn send_one(&self, id: PaneId, input: Input) {
        if !self.is_live(id) {
            return;
        }
        let Some(session) = self.terminals.live(id).map(|pane| pane.session.clone()) else {
            return;
        };
        let waits = self.plugins.input_waits(id);
        self.plugins.dispatch_key(id, input, waits, move |input| {
            if let Err(error) = session.send(&input) {
                eprintln!("cordis-desktop: input: {error}");
            }
        });
    }

    /// How every terminal is drawn now: in the app's style.
    pub(crate) fn terminal_style(&self, cx: &App) -> TerminalStyle {
        crate::pane::style(self.terminal_appearance(), &crate::theme::current(cx))
    }

    /// The app's style changed: a theme, light or dark, the accent, or
    /// `style.json`. A terminal view is the SDK's, which reads no global of
    /// the app's, so its style is handed to it.
    pub(crate) fn restyle_terminals(&mut self, cx: &mut Context<Self>) {
        let style = self.terminal_style(cx);
        for (_, pane) in self.terminals.lives() {
            pane.view.update(cx, |view, cx| view.set_style(style.clone(), cx));
        }
    }

    /// Settings ▸ General ▸ Option as Meta changed, or the keyboard layout
    /// Automatic reads it against did.
    pub(crate) fn apply_option_key(&mut self, cx: &mut Context<Self>) {
        let option = option_as_meta(cx);
        for (_, pane) in self.terminals.lives() {
            pane.view.update(cx, |view, _| view.set_option_as_meta(option));
        }
    }

    /// The palette's background under the terminals, and how opaque.
    pub(crate) fn backdrop(&self, cx: &App) -> (u32, f32) {
        crate::pane::backdrop(&crate::theme::current(cx))
    }

    /// Whether the keyboard is the workspace's: the window's own focus or a
    /// terminal's, not a field in the chrome or the palette.
    pub(crate) fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window)
            || self.terminals.lives().any(|(_, pane)| pane.view.focus_handle(cx).is_focused(window))
    }

    /// The keyboard follows the terminal on screen: while the workspace has
    /// it, the shown terminal's view does, wherever the selection moved.
    pub(crate) fn follow_focus(&self, window: &mut Window, cx: &mut App) {
        #[cfg(windows)]
        {
            let chrome = self.chrome.read(cx);
            if chrome.tabs_have_focus(window)
                && (chrome.tabs.is_empty() || chrome.workspace.zen || !chrome.workspace.tab_bar)
            {
                window.focus(&self.focus, cx);
            }
        }
        let Some(shown) = self.shown().and_then(|id| self.terminals.live(id)) else { return };
        let target = shown.view.focus_handle(cx);
        if !target.is_focused(window) && self.has_keyboard(window, cx) {
            window.focus(&target, cx);
        }
    }
}

fn plugin_wheel(wheel: Wheel) -> cordis_plugin::Wheel {
    cordis_plugin::Wheel { lines: wheel.lines, column: wheel.column, row: wheel.row }
}

fn route(claim: WheelClaim) -> WheelRoute {
    match claim {
        WheelClaim::Pass => WheelRoute::Pass,
        WheelClaim::Taken => WheelRoute::Taken,
        WheelClaim::Report => WheelRoute::Report,
    }
}

/// Which Option keys every terminal takes for Meta now: the setting, read
/// against the keyboard layout in use. Only a Mac has Option; elsewhere Alt
/// is Meta.
fn option_as_meta(cx: &App) -> OptionAsMeta {
    if !cfg!(target_os = "macos") {
        return OptionAsMeta::BOTH;
    }
    let setting = cordis_desktop_core::quick::Preferences::load().option_key;
    let (left, right) = setting.meta(cx.keyboard_layout().id());
    OptionAsMeta { left, right }
}

/// Return pressed on its own: what asks a terminal that went down to
/// come back. Held with a modifier it is a program's key, never this.
fn is_return(input: &Input) -> bool {
    matches!(
        input,
        Input::Key(key)
            if key.key == Key::Enter
                && key.modifiers == Modifiers::NONE
                && key.action == KeyAction::Press
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cordis_core::terminal::KeyEvent;

    #[test]
    fn only_a_plain_return_asks_a_down_terminal_back() {
        assert!(is_return(&Input::Key(KeyEvent::new(Key::Enter, Modifiers::NONE))));
        let shifted = Modifiers { shift: true, ..Modifiers::NONE };
        assert!(!is_return(&Input::Key(KeyEvent::new(Key::Enter, shifted))));
        let released =
            KeyEvent { action: KeyAction::Release, ..KeyEvent::new(Key::Enter, Modifiers::NONE) };
        assert!(!is_return(&Input::Key(released)));
        assert!(!is_return(&Input::Key(KeyEvent::new(Key::Char('r'), Modifiers::NONE))));
        assert!(!is_return(&Input::Paste("\r".into())));
    }

    #[test]
    fn a_wheel_reaches_the_plugins_and_their_claim_comes_back() {
        let wheel = plugin_wheel(Wheel { lines: -3, row: 4, column: 7 });
        assert_eq!((wheel.lines, wheel.row, wheel.column), (-3, 4, 7));
        assert_eq!(route(WheelClaim::Pass), WheelRoute::Pass);
        assert_eq!(route(WheelClaim::Taken), WheelRoute::Taken);
        assert_eq!(route(WheelClaim::Report), WheelRoute::Report);
    }
}
