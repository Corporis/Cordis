//! Where the plugins' buttons sit on the status bar, and in what order.
//!
//! The bar is the host cluster, then a leading group of buttons; a gap;
//! then a trailing group, then Settings. By default a plugin that shows a
//! status meter leads and the rest trail, in the order they were
//! registered. Settings ▸ Extensions can move a button within its group or
//! to the other one. What a person arranged is kept by plugin id; a plugin
//! it does not name — one installed since — goes where it would by default.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Beside the host cluster.
    Leading,
    /// Beside Settings.
    Trailing,
}

/// A move Settings offers for one button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Earlier,
    Later,
    /// To the other group, at its end.
    Across,
}

/// The arrangement a person chose, by plugin id. Empty is the default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    #[serde(default)]
    pub leading: Vec<String>,
    #[serde(default)]
    pub trailing: Vec<String>,
}

impl Layout {
    /// The buttons there are — by id, with the side each would take by
    /// default, in registration order — as the bar shows them: the
    /// leading group, then the trailing one.
    pub fn arrange(&self, buttons: &[(String, Side)]) -> (Vec<String>, Vec<String>) {
        let present = |id: &String| buttons.iter().any(|(button, _)| button == id);
        let mut leading: Vec<String> = Vec::new();
        let mut trailing: Vec<String> = Vec::new();
        for id in self.leading.iter().filter(|id| present(id)) {
            if !leading.contains(id) {
                leading.push(id.clone());
            }
        }
        for id in self.trailing.iter().filter(|id| present(id)) {
            if !leading.contains(id) && !trailing.contains(id) {
                trailing.push(id.clone());
            }
        }
        for (id, side) in buttons {
            if leading.contains(id) || trailing.contains(id) {
                continue;
            }
            match side {
                Side::Leading => leading.push(id.clone()),
                Side::Trailing => trailing.push(id.clone()),
            }
        }
        (leading, trailing)
    }

    /// The arrangement after `id` moves. Unchanged when it cannot: the first
    /// button cannot go earlier, nor the last later.
    pub fn moved(&self, buttons: &[(String, Side)], id: &str, step: Move) -> Layout {
        let (mut leading, mut trailing) = self.arrange(buttons);
        let (group, other) = if leading.iter().any(|button| button == id) {
            (&mut leading, &mut trailing)
        } else if trailing.iter().any(|button| button == id) {
            (&mut trailing, &mut leading)
        } else {
            return self.clone();
        };
        let Some(at) = group.iter().position(|button| button == id) else { return self.clone() };
        match step {
            Move::Earlier if at > 0 => group.swap(at, at - 1),
            Move::Later if at + 1 < group.len() => group.swap(at, at + 1),
            Move::Across => {
                let button = group.remove(at);
                other.push(button);
            }
            _ => return self.clone(),
        }
        Layout { leading, trailing }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buttons() -> Vec<(String, Side)> {
        vec![
            ("meter".into(), Side::Leading),
            ("tmux".into(), Side::Trailing),
            ("files".into(), Side::Trailing),
            ("ports".into(), Side::Trailing),
        ]
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn nothing_arranged_is_meters_leading_and_the_rest_trailing_in_order() {
        let (leading, trailing) = Layout::default().arrange(&buttons());
        assert_eq!(leading, ids(&["meter"]));
        assert_eq!(trailing, ids(&["tmux", "files", "ports"]));
    }

    #[test]
    fn a_button_moves_within_its_group_and_across() {
        let layout = Layout::default().moved(&buttons(), "ports", Move::Earlier);
        assert_eq!(layout.arrange(&buttons()).1, ids(&["tmux", "ports", "files"]));
        let layout = layout.moved(&buttons(), "tmux", Move::Across);
        let (leading, trailing) = layout.arrange(&buttons());
        assert_eq!(leading, ids(&["meter", "tmux"]));
        assert_eq!(trailing, ids(&["ports", "files"]));
        let layout = layout.moved(&buttons(), "tmux", Move::Earlier);
        assert_eq!(layout.arrange(&buttons()).0, ids(&["tmux", "meter"]));
    }

    #[test]
    fn an_end_does_not_move_past_itself() {
        let layout = Layout::default();
        assert_eq!(layout.moved(&buttons(), "tmux", Move::Earlier), layout);
        assert_eq!(layout.moved(&buttons(), "ports", Move::Later), layout);
        assert_eq!(layout.moved(&buttons(), "gone", Move::Across), layout);
    }

    /// A plugin installed since goes where it would by default; one removed
    /// since is not shown, and its place is not held.
    #[test]
    fn plugins_installed_or_removed_since_keep_the_rest_in_place() {
        let layout = Layout { leading: ids(&["files"]), trailing: ids(&["ports", "gone", "tmux"]) };
        let mut now = buttons();
        now.push(("new".into(), Side::Trailing));
        let (leading, trailing) = layout.arrange(&now);
        assert_eq!(leading, ids(&["files", "meter"]));
        assert_eq!(trailing, ids(&["ports", "tmux", "new"]));
    }

    #[test]
    fn the_arrangement_survives_being_written_and_read() {
        let layout = Layout { leading: ids(&["a"]), trailing: ids(&["b", "c"]) };
        let text = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<Layout>(&text).unwrap(), layout);
        assert_eq!(serde_json::from_str::<Layout>("{}").unwrap(), Layout::default());
    }
}
