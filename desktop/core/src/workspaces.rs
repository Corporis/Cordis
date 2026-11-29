//! Terminals and the tabs that lay them out: the Mac `TabSet`.
//!
//! The strip has one chip per terminal. A workspace (a tab page) holds
//! terminals in the order they joined and, when it is split, the layout of
//! the ones on screen. `selected` is a terminal; selecting one shows its
//! workspace with that terminal focused. Every change returns a new value.

use crate::split::{Direction, PaneId, Split};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WorkspaceId(u64);

#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub id: WorkspaceId,
    /// `Tab N`, numbered as tabs open; what Close Tab names.
    pub name: String,
    pub terminals: Vec<PaneId>,
    pub focused: PaneId,
    /// `None` shows the focused terminal alone.
    pub layout: Option<Split>,
}

impl Workspace {
    /// What is on screen.
    pub fn visible(&self) -> Split {
        self.layout.clone().unwrap_or(Split::Pane(self.focused))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workspaces {
    pages: Vec<Workspace>,
    selected: Option<PaneId>,
    next: u64,
}

impl Workspaces {
    pub fn pages(&self) -> &[Workspace] {
        &self.pages
    }

    pub fn selected(&self) -> Option<PaneId> {
        self.selected
    }

    /// Every terminal, in strip order.
    pub fn strip(&self) -> Vec<PaneId> {
        self.pages.iter().flat_map(|page| page.terminals.iter().copied()).collect()
    }

    pub fn containing(&self, id: PaneId) -> Option<&Workspace> {
        self.pages.iter().find(|page| page.terminals.contains(&id))
    }

    pub fn current(&self) -> Option<&Workspace> {
        self.containing(self.selected?)
    }

    /// A tab back from history or another device, at `index`, selected.
    pub fn reopening(
        &self,
        index: usize,
        name: String,
        terminals: Vec<PaneId>,
        focused: PaneId,
        layout: Option<Split>,
    ) -> Self {
        let mut next = self.clone();
        next.next += 1;
        next.pages.insert(
            index.min(next.pages.len()),
            Workspace { id: WorkspaceId(next.next), name, terminals, focused, layout },
        );
        next.selected = Some(focused);
        next
    }

    /// `TabSet.adopt`: into `page`, or a new tab; then selected.
    pub fn adopting(&self, id: PaneId, page: Option<WorkspaceId>) -> Self {
        let mut next = self.clone();
        match page.and_then(|page| next.pages.iter_mut().find(|p| p.id == page)) {
            Some(page) => page.terminals.push(id),
            None => {
                next.next += 1;
                let name = format!("Tab {}", next.pages.len() + 1);
                next.pages.push(Workspace {
                    id: WorkspaceId(next.next),
                    name,
                    terminals: vec![id],
                    focused: id,
                    layout: None,
                });
            }
        }
        next.selecting(id)
    }

    /// `TabSet.select`: a terminal not on screen takes the focused one's place.
    pub fn selecting(&self, id: PaneId) -> Self {
        let mut next = self.clone();
        let Some(page) = next.pages.iter_mut().find(|page| page.terminals.contains(&id)) else {
            return self.clone();
        };
        if let Some(layout) = &page.layout
            && !layout.contains(id)
        {
            page.layout = Some(layout.replacing(page.focused, &Split::Pane(id)));
        }
        page.focused = id;
        next.selected = Some(id);
        next
    }

    /// `TabSet.split`: `new` joins `beside`'s tab, on the named side, selected.
    pub fn splitting(&self, beside: PaneId, new: PaneId, direction: Direction) -> Self {
        let Some(page) = self.containing(beside) else { return self.clone() };
        let base = page.visible();
        let base = if base.contains(beside) {
            base
        } else {
            base.replacing(page.focused, &Split::Pane(beside))
        };
        let layout = base.splitting(beside, new, direction);
        let id = page.id;
        let mut next = self.adopting(new, Some(id));
        if let Some(page) = next.pages.iter_mut().find(|page| page.id == id) {
            page.layout = Some(layout);
        }
        next
    }

    /// `TabSet.close`: the terminal leaves its tab, the split folds, and
    /// the focus moves to the first pane left. A tab left empty goes, and
    /// the selection moves to the last tab's focused terminal.
    pub fn closing(&self, id: PaneId) -> Self {
        let mut next = self.clone();
        let Some(index) = next.pages.iter().position(|page| page.terminals.contains(&id)) else {
            return self.clone();
        };
        let page = &mut next.pages[index];
        page.terminals.retain(|terminal| *terminal != id);
        let remaining = page.layout.as_ref().and_then(|layout| layout.removing(id));
        page.layout = remaining.clone().filter(|layout| layout.ids().len() > 1);
        if page.terminals.is_empty() {
            next.pages.remove(index);
        } else if page.focused == id {
            let focus = remaining
                .and_then(|layout| layout.ids().first().copied())
                .unwrap_or(page.terminals[0]);
            page.focused = focus;
            if next.selected == Some(id) {
                next.selected = Some(focus);
            }
        }
        if next.selected == Some(id) {
            next.selected = next.pages.last().map(|page| page.focused);
        }
        next
    }

    /// `closing`, in a strip that shows only the terminals `shown` names:
    /// a selection that left with the tab moves to the last tab still in
    /// that strip, not to one that is not on screen.
    pub fn closing_among(&self, id: PaneId, shown: impl Fn(PaneId) -> bool) -> Self {
        let next = self.closing(id);
        if next.selected == self.selected || next.selected.is_some_and(&shown) {
            return next;
        }
        let visible = next.pages.iter().rev().find_map(|page| {
            Some(page.focused)
                .filter(|focused| shown(*focused))
                .or_else(|| page.terminals.iter().copied().find(|terminal| shown(*terminal)))
        });
        match visible {
            Some(terminal) => next.selecting(terminal),
            None => next,
        }
    }

    /// `closeWorkspace`: every terminal in the tab, in a strip that shows
    /// only the terminals `shown` names. Returns the ones that went.
    pub fn closing_page_among(
        &self,
        page: WorkspaceId,
        shown: impl Fn(PaneId) -> bool,
    ) -> (Self, Vec<PaneId>) {
        let terminals = self
            .pages
            .iter()
            .find(|p| p.id == page)
            .map(|p| p.terminals.clone())
            .unwrap_or_default();
        let next =
            terminals.iter().fold(self.clone(), |state, id| state.closing_among(*id, &shown));
        (next, terminals)
    }

    /// `cycleTerminal`: the next or previous terminal of the selected tab, wrapping.
    pub fn cycling_terminal(&self, forward: bool) -> Self {
        let Some(page) = self.current() else { return self.clone() };
        let ids = &page.terminals;
        let index = self.selected.and_then(|id| ids.iter().position(|t| *t == id)).unwrap_or(0);
        let next =
            if forward { (index + 1) % ids.len() } else { (index + ids.len() - 1) % ids.len() };
        self.selecting(ids[next])
    }

    /// `joinSplits`: the tab shows its focused terminal alone again.
    pub fn joining(&self, page: WorkspaceId) -> Self {
        let mut next = self.clone();
        if let Some(page) = next.pages.iter_mut().find(|p| p.id == page) {
            page.layout = None;
        }
        next
    }

    /// `page`, at the terminal it last had in front.
    pub fn selecting_page(&self, page: WorkspaceId) -> Self {
        match self.pages.iter().find(|candidate| candidate.id == page) {
            Some(page) => self.selecting(page.focused),
            None => self.clone(),
        }
    }

    /// `cycleTab` over `pages` only — the tabs one host shows.
    pub fn cycling_tab_among(&self, pages: &[WorkspaceId], forward: bool) -> Self {
        if pages.is_empty() {
            return self.clone();
        }
        let current =
            self.current().and_then(|page| pages.iter().position(|id| *id == page.id)).unwrap_or(0);
        let next = if forward {
            (current + 1) % pages.len()
        } else {
            (current + pages.len() - 1) % pages.len()
        };
        self.selecting_page(pages[next])
    }

    /// `TabSet.rename` for a tab: an empty name keeps the one it had.
    pub fn renaming_page(&self, page: WorkspaceId, name: &str) -> Self {
        let mut next = self.clone();
        let name = name.trim();
        if let Some(page) = next.pages.iter_mut().find(|p| p.id == page)
            && !name.is_empty()
        {
            page.name = name.to_owned();
        }
        next
    }

    /// `TabSet.reorder`: `dragged` moves beside `target` in the strip.
    /// Within its tab only the chip order changes. From another tab it
    /// leaves that tab's split and becomes a tab of its own at the new
    /// place; a tab it was alone in moves whole. Selected after.
    pub fn reordering(&self, dragged: PaneId, target: PaneId, before: bool) -> Self {
        let Some(source) = self.pages.iter().position(|p| p.terminals.contains(&dragged)) else {
            return self.clone();
        };
        if dragged == target || self.containing(target).is_none() {
            return self.clone();
        }
        let mut next = self.clone();
        if next.pages[source].terminals.contains(&target) {
            let page = &mut next.pages[source];
            page.terminals.retain(|id| *id != dragged);
            let at = page.terminals.iter().position(|id| *id == target).unwrap_or(0);
            page.terminals.insert(if before { at } else { at + 1 }, dragged);
            page.focused = dragged;
            return next.selecting(dragged);
        }
        let carried = next.carry(source, dragged);
        let at = next.pages.iter().position(|p| p.terminals.contains(&target)).unwrap_or(0);
        let at = if before { at } else { at + 1 };
        next.pages.insert(at.min(next.pages.len()), carried);
        next.selecting(dragged)
    }

    /// `dragged` out of the tab at `source`, as a tab of its own: the whole
    /// tab when it was alone there.
    fn carry(&mut self, source: usize, dragged: PaneId) -> Workspace {
        if self.pages[source].terminals.len() == 1 {
            return self.pages.remove(source);
        }
        self.leave(source, dragged);
        self.next += 1;
        let name = format!("Tab {}", self.pages.len() + 1);
        Workspace {
            id: WorkspaceId(self.next),
            name,
            terminals: vec![dragged],
            focused: dragged,
            layout: None,
        }
    }

    /// `dragged` leaves the tab at `source`; its split folds and the focus
    /// moves to the first pane left. The tab stays even if it empties.
    fn leave(&mut self, source: usize, dragged: PaneId) {
        let page = &mut self.pages[source];
        page.terminals.retain(|id| *id != dragged);
        let remaining = page.layout.as_ref().and_then(|layout| layout.removing(dragged));
        page.layout = remaining.clone().filter(|layout| layout.ids().len() > 1);
        if page.focused == dragged
            && let Some(first) = page.terminals.first().copied()
        {
            page.focused =
                remaining.and_then(|layout| layout.ids().first().copied()).unwrap_or(first);
        }
    }

    /// `TabSet.place`: `dragged` joins `target`'s tab on the `edge` side of
    /// it. The session stays; only the layout changes. Selected after.
    pub fn placing(&self, dragged: PaneId, target: PaneId, edge: Direction) -> Self {
        let Some(source) = self.pages.iter().position(|p| p.terminals.contains(&dragged)) else {
            return self.clone();
        };
        if dragged == target || self.containing(target).is_none() {
            return self.clone();
        }
        let mut next = self.clone();
        next.leave(source, dragged);
        if next.pages[source].terminals.is_empty() {
            next.pages.remove(source);
        }
        let Some(page) = next.pages.iter_mut().find(|p| p.terminals.contains(&target)) else {
            return self.clone();
        };
        page.terminals.push(dragged);
        let current = page.layout.clone().unwrap_or(Split::Pane(target));
        let rooted = if current.contains(target) { current } else { Split::Pane(target) };
        page.layout = Some(rooted.splitting(target, dragged, edge));
        page.focused = dragged;
        next.selecting(dragged)
    }

    pub fn with_fraction(&self, page: WorkspaceId, path: &[bool], fraction: f32) -> Self {
        let mut next = self.clone();
        if let Some(page) = next.pages.iter_mut().find(|p| p.id == page) {
            page.layout = page.layout.as_ref().map(|layout| layout.with_fraction(path, fraction));
        }
        next
    }
}

/// Which side of a pane a tab dropped at `x`, `y` from its top left takes
/// (`TabDrag.split`): a tall pane splits up or down, any other left or right.
pub fn drop_side(x: f32, y: f32, width: f32, height: f32) -> Option<Direction> {
    if !(width > 0.0 && height > 0.0) {
        return None;
    }
    Some(if height > width {
        if y < height / 2.0 { Direction::Up } else { Direction::Down }
    } else if x < width / 2.0 {
        Direction::Left
    } else {
        Direction::Right
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_takes_the_half_of_the_pane_it_lands_in() {
        assert_eq!(drop_side(10.0, 50.0, 400.0, 300.0), Some(Direction::Left));
        assert_eq!(drop_side(390.0, 50.0, 400.0, 300.0), Some(Direction::Right));
        assert_eq!(drop_side(10.0, 10.0, 300.0, 400.0), Some(Direction::Up));
        assert_eq!(drop_side(10.0, 390.0, 300.0, 400.0), Some(Direction::Down));
        assert_eq!(drop_side(0.0, 0.0, 0.0, 400.0), None);
    }

    const A: PaneId = PaneId(1);
    const B: PaneId = PaneId(2);
    const C: PaneId = PaneId(3);
    const HIDDEN: PaneId = PaneId(4);
    const NEW: PaneId = PaneId(5);

    fn pair(direction: Direction, first: Split, second: Split) -> Split {
        Split::Branch { direction, first: Box::new(first), second: Box::new(second), fraction: 0.5 }
    }

    fn layout(state: &Workspaces) -> Option<Split> {
        state.current().and_then(|page| page.layout.clone())
    }

    // `WorkspaceSplitTests.leadingSplits`.
    #[test]
    fn left_and_up_remain_in_visual_order_through_nesting_and_close() {
        let state = Workspaces::default()
            .adopting(A, None)
            .splitting(A, B, Direction::Left)
            .splitting(A, C, Direction::Up);
        let expected = pair(
            Direction::Left,
            Split::Pane(B),
            pair(Direction::Up, Split::Pane(C), Split::Pane(A)),
        );
        assert_eq!(layout(&state), Some(expected));
        assert_eq!(state.selected(), Some(C));
        assert_eq!(state.strip(), [A, B, C]);

        let state = state.closing(A);
        assert_eq!(layout(&state), Some(pair(Direction::Left, Split::Pane(B), Split::Pane(C))));
        assert_eq!(state.selected(), Some(C));
        let state = state.closing(C);
        assert_eq!(layout(&state), None);
        assert_eq!(state.selected(), Some(B));
    }

    // `WorkspaceSplitTests.selectionAndJoin`, up to the join.
    #[test]
    fn selection_changes_only_the_focused_pane() {
        let state = Workspaces::default().adopting(A, None);
        let page = state.current().unwrap().id;
        let state = state
            .adopting(HIDDEN, Some(page))
            .selecting(A)
            .splitting(A, B, Direction::Right)
            .selecting(A)
            .selecting(HIDDEN);
        assert_eq!(
            layout(&state),
            Some(pair(Direction::Right, Split::Pane(HIDDEN), Split::Pane(B)))
        );
        let state = state.adopting(NEW, Some(page));
        assert_eq!(layout(&state), Some(pair(Direction::Right, Split::Pane(NEW), Split::Pane(B))));
        assert_eq!(state.strip().len(), 4);
        assert_eq!(state.selected(), Some(NEW));
    }

    #[test]
    fn closing_the_last_terminal_of_a_tab_selects_the_last_tab() {
        let state = Workspaces::default().adopting(A, None).adopting(B, None).adopting(C, None);
        let state = state.selecting(A).closing(A);
        assert_eq!(state.selected(), Some(C));
        assert_eq!(state.pages().len(), 2);
        let state = state.closing(B).closing(C);
        assert_eq!(state.selected(), None);
        assert!(state.pages().is_empty());
    }

    // Two tabs on one host, then a tab on another: closing the first
    // host's selected tab must not select the other host's.
    #[test]
    fn closing_a_tab_selects_within_the_strip_on_screen() {
        let state = Workspaces::default().adopting(A, None).adopting(B, None).adopting(C, None);
        let local = |id: PaneId| id != C;
        let closed = state.selecting(B).closing_among(B, local);
        assert_eq!(closed.selected(), Some(A));
        let page = state.containing(B).unwrap().id;
        let (closed, gone) = state.selecting(B).closing_page_among(page, local);
        assert_eq!((closed.selected(), gone), (Some(A), vec![B]));
        // Nothing of that strip left: the selection is whatever `closing` chose.
        assert_eq!(closed.closing_among(A, local).selected(), Some(C));
        // A terminal closed behind the selection leaves it alone.
        assert_eq!(state.closing_among(A, |id| id == A).selected(), Some(C));
    }

    #[test]
    fn closing_a_tab_closes_its_terminals() {
        let state = Workspaces::default()
            .adopting(A, None)
            .splitting(A, B, Direction::Down)
            .adopting(C, None);
        let page = state.containing(A).unwrap().id;
        let (state, gone) = state.closing_page_among(page, |_| true);
        assert_eq!(gone, [A, B]);
        assert_eq!(state.strip(), [C]);
        assert_eq!(state.selected(), Some(C));
    }

    #[test]
    fn cycling_wraps_within_a_tab_and_across_tabs() {
        let state = Workspaces::default().adopting(A, None);
        let page = state.current().unwrap().id;
        let state = state.adopting(B, Some(page)).adopting(C, None);
        assert_eq!(state.pages()[0].name, "Tab 1");
        assert_eq!(state.pages()[1].name, "Tab 2");
        let state = state.selecting(A);
        assert_eq!(state.cycling_terminal(true).selected(), Some(B));
        assert_eq!(state.cycling_terminal(false).selected(), Some(B));
        let tabs: Vec<WorkspaceId> = state.pages().iter().map(|page| page.id).collect();
        assert_eq!(state.cycling_tab_among(&tabs, true).selected(), Some(C));
        let twice = state.cycling_tab_among(&tabs, true).cycling_tab_among(&tabs, true);
        assert_eq!(twice.selected(), Some(A));
        assert_eq!(state.cycling_tab_among(&tabs, false).selected(), Some(C));
    }

    #[test]
    fn a_tab_is_renamed_and_an_empty_name_keeps_the_old_one() {
        let state = Workspaces::default().adopting(A, None);
        let page = state.current().unwrap().id;
        let state = state.renaming_page(page, "  logs ");
        assert_eq!(state.pages()[0].name, "logs");
        assert_eq!(state.renaming_page(page, "   ").pages()[0].name, "logs");
    }

    // `TabSet.reorder`, within a tab and across tabs.
    #[test]
    fn a_reorder_moves_the_chip_and_keeps_tabs_apart() {
        let state = Workspaces::default().adopting(A, None);
        let page = state.current().unwrap().id;
        let state = state.adopting(B, Some(page)).adopting(C, None);
        let within = state.reordering(B, A, true);
        assert_eq!(within.strip(), [B, A, C]);
        assert_eq!(within.selected(), Some(B));
        assert_eq!(within.pages().len(), 2);

        // A tab alone moves whole, before the target's tab.
        let whole = state.reordering(C, A, true);
        assert_eq!(whole.strip(), [C, A, B]);
        assert_eq!(whole.pages()[0].terminals, [C]);

        // Out of a split: a tab of its own after the target's tab.
        let split = Workspaces::default().adopting(A, None).splitting(A, B, Direction::Right);
        let split = split.adopting(C, None);
        let out = split.reordering(B, C, false);
        assert_eq!(out.strip(), [A, C, B]);
        assert_eq!(out.pages().len(), 3);
        assert_eq!(out.pages()[0].layout, None);
        assert_eq!(out.pages()[0].focused, A);
        assert_eq!(state.reordering(A, A, true), state);
    }

    // `TabSet.place`: a tab dropped on a terminal becomes one split with it.
    #[test]
    fn a_tab_placed_on_a_terminal_splits_beside_it() {
        let state = Workspaces::default().adopting(A, None).adopting(B, None);
        let placed = state.placing(B, A, Direction::Left);
        assert_eq!(placed.pages().len(), 1);
        assert_eq!(layout(&placed), Some(pair(Direction::Left, Split::Pane(B), Split::Pane(A))));
        assert_eq!(placed.selected(), Some(B));
        let below = state.placing(B, A, Direction::Down);
        assert_eq!(layout(&below), Some(pair(Direction::Down, Split::Pane(A), Split::Pane(B))));
        assert_eq!(state.placing(A, A, Direction::Left), state);
        assert_eq!(state.placing(A, HIDDEN, Direction::Left), state);
    }

    #[test]
    fn a_reopened_tab_is_a_new_value_and_the_old_one_stays() {
        let state = Workspaces::default().adopting(A, None).adopting(B, None);
        let reopened = state.reopening(1, "Build".into(), vec![C, NEW], NEW, None);
        assert_eq!(state.strip(), [A, B]);
        assert_eq!(reopened.strip(), [A, C, NEW, B]);
        assert_eq!(reopened.pages()[1].name, "Build");
        assert_eq!(reopened.selected(), Some(NEW));
    }

    #[test]
    fn unknown_terminals_change_nothing() {
        let state = Workspaces::default().adopting(A, None);
        assert_eq!(state.selecting(B), state);
        assert_eq!(state.closing(B), state);
        assert_eq!(state.splitting(B, C, Direction::Right), state);
    }
}
