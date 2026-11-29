//! Every terminal the window has, and everything kept about each: one
//! table, read and written only through [`Terminals`]. A terminal is made
//! here with its host and dropped here, whole.

mod record;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use tether_desktop_core::hosts::Host;
use tether_desktop_core::split::PaneId;

pub(crate) use self::record::Terminal;
use crate::hosting::Stage;
use crate::pane::Pane;

#[derive(Default)]
pub(crate) struct Terminals {
    terminals: HashMap<PaneId, Terminal>,
    /// The last id given: ids and `Terminal N` count up from it.
    made: u64,
}

impl Terminals {
    /// A new terminal on `host`, which it keeps for its life.
    pub(crate) fn create(&mut self, host: &str) -> PaneId {
        self.made += 1;
        let id = PaneId(self.made);
        let serial = format!("Terminal {}", self.made);
        self.terminals.insert(id, Terminal::new(host.to_owned(), serial));
        id
    }

    /// The one way a terminal goes: everything kept about it, whose
    /// session the caller closes.
    pub(crate) fn remove(&mut self, id: PaneId) -> Option<Terminal> {
        self.terminals.remove(&id)
    }

    pub(crate) fn get(&self, id: PaneId) -> Option<&Terminal> {
        self.terminals.get(&id)
    }

    pub(crate) fn get_mut(&mut self, id: PaneId) -> Option<&mut Terminal> {
        self.terminals.get_mut(&id)
    }

    /// Every terminal, on any host.
    pub(crate) fn ids(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.terminals.keys().copied()
    }

    pub(crate) fn host(&self, id: PaneId) -> Option<&str> {
        self.get(id).map(|terminal| terminal.host.as_str())
    }

    /// `host`'s terminals.
    pub(crate) fn on_host<'a>(&'a self, host: &'a str) -> impl Iterator<Item = PaneId> + 'a {
        self.terminals.iter().filter(move |(_, terminal)| terminal.host == host).map(|(id, _)| *id)
    }

    /// Whether `id` is there and dialled `host` as the library has it now.
    pub(crate) fn dialled_as(&self, id: PaneId, host: &Host) -> bool {
        self.get(id).is_some_and(|terminal| terminal.reach.dialled_as(host))
    }

    pub(crate) fn stage(&self, id: PaneId) -> Option<&Stage> {
        self.get(id)?.stage.as_ref()
    }

    /// Moves `id` to `stage`, returning where it was. A terminal that is
    /// gone stays gone.
    pub(crate) fn set_stage(&mut self, id: PaneId, stage: Stage) -> Option<Stage> {
        self.get_mut(id)?.stage.replace(stage)
    }

    /// `id`'s session and view, while it has them.
    pub(crate) fn live(&self, id: PaneId) -> Option<&Pane> {
        self.get(id)?.live.as_ref()
    }

    pub(crate) fn live_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.get_mut(id)?.live.as_mut()
    }

    /// Every terminal with a session and view.
    pub(crate) fn lives(&self) -> impl Iterator<Item = (PaneId, &Pane)> {
        self.terminals.iter().filter_map(|(id, terminal)| Some((*id, terminal.live.as_ref()?)))
    }

    /// `pane` becomes `id`'s session and view. What comes back is for the
    /// caller to close: the one it replaced, or `pane` itself when `id` is gone.
    #[must_use]
    pub(crate) fn attach(&mut self, id: PaneId, pane: Pane) -> Option<Pane> {
        match self.get_mut(id) {
            Some(terminal) => terminal.live.replace(pane),
            None => Some(pane),
        }
    }

    /// `id` was on screen as the window left its host: the one to return
    /// to, in place of any other there.
    pub(crate) fn mark_shown(&mut self, id: PaneId) {
        let Some(host) = self.host(id).map(str::to_owned) else { return };
        for (other, terminal) in &mut self.terminals {
            if terminal.host == host {
                terminal.last_shown = *other == id;
            }
        }
    }

    /// The terminal last shown on `host` as the window left it
    /// (`lastByHost`); none once that one has gone.
    pub(crate) fn last_shown_on(&self, host: &str) -> Option<PaneId> {
        self.terminals
            .iter()
            .find(|(_, terminal)| terminal.host == host && terminal.last_shown)
            .map(|(id, _)| *id)
    }
}
