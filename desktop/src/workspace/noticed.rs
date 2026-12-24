//! Another device's notice, tapped on this iPhone: the terminal it is
//! about. A Mac's plugin names one as `host.focus` does — a machine and
//! its tty (`host.notifyDevices`); here that is a terminal on the saved
//! host of that name, where tmux's pane claim selects the tty's pane, or
//! else the terminal itself, continued from the Mac that sent the notice
//! (Decisions/0042).

use std::time::{Duration, Instant};

use cordis_core::Ending;
use cordis_desktop_core::handoff::{NOT_THERE, Offer};
use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::split::PaneId;
use cordis_plugin::{FocusRequest, TerminalTarget};
use gpui::{AsyncWindowContext, Context, Window};
use serde_json::{Value, json};

use super::Desktop;
use crate::handoff::Continued;
use crate::hosting::Stage;
use crate::platform;

/// How long a terminal opened for a notice has to find its pane: a login,
/// and tmux read once.
const LANDING_WAIT: Duration = Duration::from_secs(45);
/// How often iCloud's answer is looked for, and for how long: past the
/// Apple services' own wait for the account's database.
const OFFER_POLL: Duration = Duration::from_millis(250);
const OFFER_WAIT: Duration = Duration::from_secs(40);
const NOT_OPENED: &str = "Could Not Open the Session";

impl Desktop {
    /// The terminal the notice names, brought forward; one on its host
    /// opened when none here shows it; for a machine this library does not
    /// have — a Mac's own terminal — the Mac's, when it offered them. A
    /// notice that names no terminal only opens the app.
    pub(crate) fn open_noticed(
        &mut self,
        payload: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let asked = json!({"action": "openedNotice", "userInfo": payload});
        let Some(Ok(Value::String(raw))) = platform::apple_service(&asked) else {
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
            return match cordis_desktop_core::web_plugins::notice_mac(&raw) {
                Some(mac) => self.fetch_offer(mac, target, window, cx),
                None => self.notice(NOT_OPENED, &not_offered(&target.host), window),
            };
        };
        self.move_to_host(host);
        self.open(None, window, cx);
        self.noticed = Some((target, Instant::now()));
        self.sync(cx);
    }

    /// The offer `mac` last sent with a notice, read from iCloud, and
    /// `target` continued by it.
    fn fetch_offer(
        &mut self,
        mac: String,
        target: TerminalTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let fetched = offer_from(&mac, cx).await;
            let _ = this.update_in(cx, |this, window, cx| match fetched {
                Ok(offer) => this.continue_noticed(&offer, &target, window, cx),
                Err(problem) => this.notice(NOT_OPENED, &problem, window),
            });
        })
        .detach();
    }

    /// The Mac `host` is, and the terminal wanted there, when a notice led
    /// to it (`continue_noticed`).
    pub(crate) fn noticed_from(&self, host: &str) -> Option<(String, TerminalTarget)> {
        let mac = self.continued.iter().find(|mac| mac.host.id == host)?;
        let target = cordis_desktop_core::web_plugins::notice_target(mac.terminal.as_ref()?)?;
        Some((mac.host.hostname.clone(), target))
    }

    /// Reconnect to such a Mac: by the offer it last sent, since the key in
    /// an older one went with the run of Cordis that made it. Without an
    /// answer from iCloud, by the offer it was reached with before.
    pub(crate) fn renew_noticed(
        &mut self,
        ids: Vec<PaneId>,
        host: Host,
        mac: String,
        target: TerminalTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for id in &ids {
            self.terminals.set_stage(*id, Stage::Connecting);
        }
        self.sync(cx);
        cx.spawn_in(window, async move |this, cx| {
            let fetched = offer_from(&mac, cx).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let renewed = fetched.and_then(|offer| {
                    let host = offer.host_for(&target);
                    let terminal =
                        Some(cordis_desktop_core::web_plugins::notice_target_json(&target, None));
                    this.trust(&offer, Continued { host: host.clone(), terminal })?;
                    Ok(host)
                });
                let host = renewed.unwrap_or_else(|error| {
                    eprintln!("cordis-desktop: handoff: {error}");
                    host
                });
                let open: Vec<_> = ids
                    .into_iter()
                    .filter(|id| this.workspaces.containing(*id).is_some())
                    .collect();
                if !open.is_empty() {
                    this.redial(open, host, window, cx);
                }
            });
        })
        .detach();
    }

    /// The Mac has no such terminal, and Reconnect would be answered the
    /// same: its page goes, and why is said. `false` for any other ending.
    pub(crate) fn not_on_the_mac(
        &mut self,
        id: PaneId,
        ending: Option<&Ending>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let noticed = self.terminals.host(id).and_then(|host| self.noticed_from(host));
        let Some((_, target)) = noticed else { return false };
        if ending != Some(&Ending::Exited(NOT_THERE)) {
            return false;
        }
        self.discard_terminal(id);
        self.sync(cx);
        self.follow_screen(window, cx);
        self.notice(NOT_OPENED, &not_there(&target.host), window);
        true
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
        // Selected is not shown: the phone may be at its host list.
        self.show_terminal(window, cx);
        true
    }
}

fn not_there(machine: &str) -> String {
    format!(
        "Cordis on {machine} could not reach that session. It may have ended, or be running in \
         another terminal app outside tmux."
    )
}

/// What a notice from a Mac that offered nothing says when tapped.
fn not_offered(machine: &str) -> String {
    format!(
        "The session is on {machine}, which this iPhone has no host for. To open it here, turn on \
         Offer Terminals to My Other Devices in Cordis on the Mac."
    )
}

/// `mac`'s offer, asked for and then looked for until iCloud answers.
async fn offer_from(mac: &str, cx: &mut AsyncWindowContext) -> Result<Offer, String> {
    let asked = service(cx, json!({"action": "noticeOffer", "mac": mac}))?;
    let collect = json!({"action": "noticeOfferResult", "id": asked["id"]});
    let deadline = Instant::now() + OFFER_WAIT;
    while Instant::now() < deadline {
        cx.background_executor().timer(OFFER_POLL).await;
        let answer = service(cx, collect.clone())?;
        if let Some(offer) = answer["offer"].as_str() {
            let info = serde_json::from_str(offer).map_err(|error| error.to_string())?;
            return Offer::from_user_info(&info);
        }
    }
    Err("iCloud did not answer in time.".into())
}

/// A call on the Apple services, which are the main thread's.
fn service(cx: &mut AsyncWindowContext, request: Value) -> Result<Value, String> {
    cx.update(|_, _| platform::apple_service(&request))
        .map_err(|error| error.to_string())?
        .unwrap_or_else(|| Err("Apple services are not available.".into()))
}
