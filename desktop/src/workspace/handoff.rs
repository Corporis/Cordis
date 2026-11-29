//! A workspace handed to or from another device (Handoff).
//!
//! A received workspace can arrive before its hosts have synced: the pages
//! whose host is here open, and the rest wait, so the handoff is let go of
//! only once every page has opened or never can.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use gpui::{Context, Window};
use serde_json::Value;
use tether_desktop_core::history::{Tab, Target};
use tether_desktop_core::hosts::Host;
use tether_desktop_core::split::PaneId;

use super::Desktop;

/// The most terminals one handed-over workspace opens.
pub(crate) const MAX_TERMINALS: usize = 64;

/// What became of each page of the workspace being received.
#[derive(Default)]
pub(crate) struct Progress {
    /// The snapshot these pages are of.
    snapshot: Option<u64>,
    /// Pages opened, or that never can: this run does not open them again.
    settled: HashSet<usize>,
    /// Terminals opened from it so far.
    terminals: usize,
}

/// One page's turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fate {
    /// Opened already, or never can.
    Settled,
    Open,
    /// Its host is not in this library yet.
    Wait,
    /// More terminals than are left under the cap.
    OverCap,
}

impl Progress {
    /// Starts over when `snapshot` is not the one these pages were of.
    pub(crate) fn begin(&mut self, snapshot: &Value) {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        snapshot.to_string().hash(&mut hasher);
        let id = hasher.finish();
        if self.snapshot != Some(id) {
            *self = Self { snapshot: Some(id), ..Self::default() };
        }
    }

    /// Page `index`'s fate: `listed` when its host is here, `terminals` when
    /// it reads as a page at all. A page that opens is counted.
    pub(crate) fn decide(&mut self, index: usize, listed: bool, terminals: Option<usize>) -> Fate {
        if self.settled.contains(&index) {
            return Fate::Settled;
        }
        if !listed {
            return Fate::Wait;
        }
        let Some(terminals) = terminals else {
            self.settled.insert(index);
            return Fate::Settled;
        };
        self.settled.insert(index);
        if self.terminals + terminals > MAX_TERMINALS {
            return Fate::OverCap;
        }
        self.terminals += terminals;
        Fate::Open
    }
}

/// What one call made of the pages.
#[derive(Default)]
struct Outcome {
    opened: bool,
    waiting: usize,
    over_cap: usize,
    focus: Option<PaneId>,
}

impl Desktop {
    pub(crate) fn handoff_snapshot(&self) -> Value {
        let mut pages = Vec::new();
        let mut selected = 0;
        for (index, workspace) in self.workspaces.pages().iter().enumerate() {
            let Some(tab) = self.tab_snapshot(workspace, index, &workspace.terminals, true) else {
                continue;
            };
            if self.workspaces.selected().is_some_and(|id| workspace.terminals.contains(&id)) {
                selected = pages.len();
            }
            let names: Vec<_> = workspace
                .terminals
                .iter()
                .map(|id| self.title_of(*id).unwrap_or_else(|| "Terminal".into()))
                .collect();
            pages.push(tab.handoff(&names));
        }
        serde_json::json!({"pages":pages,"selected":selected})
    }

    /// The pages of a workspace handed over, each on a host this library
    /// has. `true` once every page has opened or never can: until then the
    /// handoff is kept, and the pages whose hosts arrive later open then.
    /// `quiet` says nothing when none could open: a saved workspace whose
    /// hosts have not arrived yet waits for them unannounced.
    pub(crate) fn open_handoff(
        &mut self,
        snapshot: &Value,
        quiet: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pages) = snapshot["pages"].as_array() else { return true };
        self.handoff.begin(snapshot);
        let outcome = self.open_handoff_pages(pages, snapshot["selected"].as_u64(), window, cx);
        if let Some(focus) = outcome.focus {
            self.focus_terminal(focus);
        }
        if outcome.over_cap > 0 {
            let message = format!("A workspace opens at most {MAX_TERMINALS} terminals.");
            self.notice(&format!("Could Not Open {} Tabs", outcome.over_cap), &message, window);
        }
        if outcome.opened {
            window.activate_window();
            window.focus(&self.focus, cx);
            self.sync(cx);
        } else if outcome.waiting > 0 && !quiet {
            self.notice(
                "Could Not Open Workspace",
                "None of its hosts are available in this library.",
                window,
            );
        }
        outcome.waiting == 0
    }

    fn open_handoff_pages(
        &mut self,
        pages: &[Value],
        wanted: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        for (index, page) in pages.iter().enumerate() {
            let host = self.handoff_host(page);
            let tab = host.as_ref().and_then(|(_, target)| {
                Tab::from_handoff(page, target.clone(), self.workspaces.pages().len())
            });
            let terminals = tab.as_ref().map(|tab| tab.terminals.len());
            match self.handoff.decide(index, host.is_some(), terminals) {
                Fate::Open => {
                    let (Some((host, _)), Some(tab)) = (host, tab) else { continue };
                    let pane = self.open_tab_record(tab, host, true, window, cx);
                    if Some(index as u64) == wanted {
                        outcome.focus = Some(pane);
                    }
                    outcome.opened = true;
                }
                Fate::Wait => outcome.waiting += 1,
                Fate::OverCap => outcome.over_cap += 1,
                Fate::Settled => {}
            }
        }
        outcome
    }

    /// The host a handed-over page names, when this library has it and can reach it.
    fn handoff_host(&self, page: &Value) -> Option<(Host, Target)> {
        let id = page["hostID"].as_str()?;
        let host = self
            .hosts
            .iter()
            .find(|host| host.id.eq_ignore_ascii_case(id) && host.route_problem().is_none())?;
        Some((host.clone(), Target::of(host, self.library.as_ref())?))
    }
}

/// The plugin states kept for a terminal, checked as anything handed over
/// is: so many, each named, and none larger than a plugin may hand on.
pub(crate) fn plugin_states(attachments: &[Value]) -> Vec<(String, Vec<u8>)> {
    use base64::Engine;
    let limit = crate::plugin_host::MAX_HANDOFF_STATE;
    attachments
        .iter()
        .take(32)
        .filter_map(|item| {
            let id = item["pluginID"].as_str()?.to_owned();
            let text = item["state"].as_str()?;
            if id.len() > 128 || text.len() > limit.div_ceil(3) * 4 {
                return None;
            }
            let data = base64::engine::general_purpose::STANDARD.decode(text).ok()?;
            (data.len() <= limit).then_some((id, data))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page whose host has not synced waits; the pages that opened are
    /// not opened again when it arrives; one past the cap is said once
    /// and does not hold the handoff.
    #[test]
    fn pages_open_as_their_hosts_arrive_and_the_cap_is_not_waited_on() {
        let snapshot = serde_json::json!({"pages":[]});
        let mut progress = Progress::default();
        progress.begin(&snapshot);
        assert_eq!(progress.decide(0, true, Some(2)), Fate::Open);
        assert_eq!(progress.decide(1, false, Some(3)), Fate::Wait);
        assert_eq!(progress.decide(2, true, Some(MAX_TERMINALS)), Fate::OverCap);
        assert_eq!(progress.decide(3, true, None), Fate::Settled);
        // The host arrived: only the page that waited opens.
        progress.begin(&snapshot);
        assert_eq!(progress.decide(0, true, Some(2)), Fate::Settled);
        assert_eq!(progress.decide(1, true, Some(3)), Fate::Open);
        assert_eq!(progress.decide(2, true, Some(MAX_TERMINALS)), Fate::Settled);
        // Another workspace starts over.
        progress.begin(&serde_json::json!({"pages":[{}]}));
        assert_eq!(progress.decide(0, true, Some(2)), Fate::Open);
    }

    #[test]
    fn a_plugin_state_larger_than_a_plugin_may_hand_on_is_left_out() {
        use base64::Engine;
        let encode = |n| base64::engine::general_purpose::STANDARD.encode(vec![7u8; n]);
        let limit = crate::plugin_host::MAX_HANDOFF_STATE;
        let kept = serde_json::json!({"pluginID":"tmux","state":encode(limit)});
        let large = serde_json::json!({"pluginID":"files","state":encode(limit + 1)});
        let states = plugin_states(&[kept, large]);
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].0, "tmux");
    }
}
