//! Another device's notice, tapped on this iPhone: the terminal it is
//! about. A Mac's plugin names one as `host.focus` does — a machine and
//! its tty (`host.notifyDevices`); here that is a terminal on the saved
//! host of that name, where tmux's pane claim selects the tty's pane.

use std::time::{Duration, Instant};

use cordis_plugin::{FocusRequest, TerminalTarget};
use gpui::{Context, Window};

use super::Desktop;
use crate::platform;

/// How long a terminal opened for a notice has to find its pane: a login,
/// and tmux read once.
const LANDING_WAIT: Duration = Duration::from_secs(45);

impl Desktop {
    /// The terminal the notice names, brought forward; one on its host
    /// opened when none here shows it. A notice that names none, or a
    /// machine this library does not have — a Mac's own terminal — only
    /// opens the app.
    pub(crate) fn open_noticed(
        &mut self,
        payload: &serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let asked = serde_json::json!({"action": "openedNotice", "userInfo": payload});
        let Some(Ok(serde_json::Value::String(raw))) = platform::apple_service(&asked) else {
            return;
        };
        let Some(target) = cordis_desktop_core::web_plugins::notice_target(&raw) else { return };
        if self.land_notice(&target, window, cx) {
            return;
        }
        let Some(host) = self
            .hosts
            .iter()
            .find(|host| {
                !host.is_this_machine() && host.display_name().eq_ignore_ascii_case(&target.host)
            })
            .map(|host| host.id.clone())
        else {
            return;
        };
        self.move_to_host(host);
        self.open(None, window, cx);
        self.noticed = Some((target, Instant::now()));
        self.sync(cx);
    }

    /// Asked again as the window polls: a terminal just opened knows its
    /// tmux panes only once it has logged in and read the server.
    pub(super) fn land_pending_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((target, asked)) = self.noticed.clone() else { return };
        if asked.elapsed() >= LANDING_WAIT || self.land_notice(&target, window, cx) {
            self.noticed = None;
        }
    }

    fn land_notice(
        &mut self,
        target: &TerminalTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let request = FocusRequest { target: Some(target.clone()), directory: None, url: None };
        let Some(id) = self.find_terminal(&request) else { return false };
        self.focus_terminal(id);
        window.focus(&self.focus, cx);
        self.sync(cx);
        true
    }
}
