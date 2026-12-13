//! A question put to the person: the Mac `Dialog`.
//!
//! A title that is the action, a line only when the button cannot say it,
//! and verbs. Return chooses the default action; Escape cancels; a
//! destructive verb has no Return unless the caller opts in. The platform
//! shows it (`platform::ask`); this is what is shown.

/// A notice's one button.
const NOTICE_DISMISS: &str = "OK";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Confirm,
    Destructive,
    Cancel,
}

/// A key that chooses an action while the dialog is up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    Enter,
    /// ⌘ and a key: the chord that asked confirms.
    Command(char),
    /// ⌥⌘ and a key.
    CommandOption(char),
}

/// How a field shows what is typed (`Dialog.Field.Kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// Shown as typed.
    Text,
    /// Hidden, and a saved password where one fits.
    Password,
    /// Hidden, and a verification code where one fits.
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub placeholder: String,
    pub kind: FieldKind,
    pub initial: String,
}

impl Field {
    pub fn new(placeholder: impl Into<String>, kind: FieldKind) -> Self {
        Self { placeholder: placeholder.into(), kind, initial: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub title: String,
    pub role: Role,
    pub shortcuts: Vec<Shortcut>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub title: String,
    pub message: Option<String>,
    /// Data shown with the question — a diff — never a second sentence.
    pub detail: Option<String>,
    pub fields: Vec<Field>,
    /// In reading order.
    pub actions: Vec<Action>,
    /// A checkbox under the question — "Don't ask again", as an alert's
    /// suppression button — by its label; `None` is none.
    pub suppression: Option<String>,
}

impl Action {
    /// `Dialog.Action.cancel`: Escape's.
    pub fn cancel(title: &str) -> Self {
        Self { title: title.into(), role: Role::Cancel, shortcuts: Vec::new() }
    }

    /// An ordinary verb; the first one is Return's.
    pub fn confirm(title: &str) -> Self {
        Self { title: title.into(), role: Role::Confirm, shortcuts: Vec::new() }
    }
}

/// What a person chose: the action, one value per field, and whether the
/// dialog's suppression checkbox was ticked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub action: usize,
    pub values: Vec<String>,
    pub suppressed: bool,
}

impl Reply {
    /// `action` chosen with `values` typed, the checkbox left alone.
    pub fn new(action: usize, values: Vec<String>) -> Self {
        Self { action, values, suppressed: false }
    }
}

impl Dialog {
    pub fn new(
        title: impl Into<String>,
        message: Option<String>,
        fields: Vec<Field>,
        actions: Vec<Action>,
    ) -> Self {
        Self { title: title.into(), message, detail: None, fields, actions, suppression: None }
    }

    /// With a diff shown under the question; an empty one is none.
    pub fn with_detail(self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self { detail: (!detail.is_empty()).then_some(detail), ..self }
    }

    /// With a checkbox under the question: ticked, the reply says so
    /// whichever button answers.
    pub fn with_suppression(self, label: impl Into<String>) -> Self {
        Self { suppression: Some(label.into()), ..self }
    }

    /// What the dialog says — title, message and detail, a blank line
    /// apart — as ⌘C copies it: a failure is something to paste elsewhere.
    pub fn text(&self) -> String {
        std::iter::once(self.title.as_str())
            .chain(self.message.as_deref())
            .chain(self.detail.as_deref())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Whether `reply` chose a verb rather than the way out.
    pub fn affirms(&self, reply: &Reply) -> bool {
        self.actions.get(reply.action).is_some_and(|action| action.role != Role::Cancel)
    }

    /// `Dialog.confirm`: Cancel, then the verb.
    pub fn confirm(
        title: impl Into<String>,
        message: Option<String>,
        verb: impl Into<String>,
        role: Role,
        shortcuts: Vec<Shortcut>,
    ) -> Self {
        Self {
            title: title.into(),
            message,
            detail: None,
            fields: Vec::new(),
            actions: vec![
                Action { title: "Cancel".into(), role: Role::Cancel, shortcuts: Vec::new() },
                Action { title: verb.into(), role, shortcuts },
            ],
            suppression: None,
        }
    }

    /// `Dialog.notice`: something that has already happened, and OK, which
    /// is the way out. An empty message is none.
    pub fn notice(title: impl Into<String>, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            title: title.into(),
            message: (!message.is_empty()).then_some(message),
            detail: None,
            fields: Vec::new(),
            actions: vec![Action::cancel(NOTICE_DISMISS)],
            suppression: None,
        }
    }

    /// An explicit Enter action, or the first ordinary confirmation.
    pub fn default_action(&self) -> Option<usize> {
        self.actions
            .iter()
            .position(|action| action.shortcuts.contains(&Shortcut::Enter))
            .or_else(|| self.actions.iter().position(|action| action.role == Role::Confirm))
    }

    /// The action Escape performs.
    pub fn cancel_action(&self) -> Option<usize> {
        self.actions.iter().position(|action| action.role == Role::Cancel)
    }

    /// The order buttons are added in: the
    /// primary action, then Cancel, then the rest.
    pub fn button_order(&self) -> Vec<usize> {
        let primary = self
            .default_action()
            .or_else(|| self.actions.iter().position(|action| action.role == Role::Destructive));
        // A question whose Return is its Cancel has that button once.
        let cancel = self.cancel_action().filter(|cancel| Some(*cancel) != primary);
        let rest = (0..self.actions.len())
            .filter(|index| Some(*index) != primary && Some(*index) != cancel);
        primary.into_iter().chain(cancel).chain(rest).collect()
    }

    /// How an alert drawn here lays its buttons out (macOS 27): one or two
    /// side by side, Cancel leading and the primary trailing; three or more
    /// stacked, the primary on top and Cancel at the bottom.
    pub fn buttons(&self) -> Buttons {
        let mut order = self.button_order();
        if order.len() <= 2 {
            order.reverse();
            return Buttons::Row(order);
        }
        if let Some(cancel) = self.cancel_action()
            && let Some(at) = order.iter().position(|index| *index == cancel)
        {
            order.remove(at);
            order.push(cancel);
        }
        Buttons::Stack(order)
    }
}

/// An alert's buttons, by index into its actions, in the order drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Buttons {
    /// Side by side, leading to trailing, equally wide.
    Row(Vec<usize>),
    /// One over another, top to bottom, each the alert's width.
    Stack(Vec<usize>),
}

impl Buttons {
    /// The buttons in the order drawn, leading to trailing or top to bottom.
    pub fn order(&self) -> &[usize] {
        match self {
            Self::Row(order) | Self::Stack(order) => order,
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_dialog_s_text_is_its_title_message_and_detail() {
        let failure = Dialog::confirm(
            "Could Not Connect to Arrhenius",
            Some("bind: Operation not permitted".into()),
            "Retry",
            Role::Confirm,
            vec![],
        );
        assert_eq!(
            failure.text(),
            "Could Not Connect to Arrhenius\n\nbind: Operation not permitted"
        );
        let diff = Dialog::new("Import?", None, vec![], vec![]).with_detail("+ lab");
        assert_eq!(diff.text(), "Import?\n\n+ lab");
    }

    use super::*;

    #[test]
    fn closing_a_live_shell_leads_with_the_verb_and_has_no_return() {
        let dialog = Dialog::confirm(
            "Close vim?",
            Some("vim may stop.".into()),
            "Close",
            Role::Destructive,
            vec![Shortcut::Command('w')],
        );
        assert_eq!(dialog.default_action(), None);
        assert_eq!(dialog.cancel_action(), Some(0));
        assert_eq!(dialog.button_order(), [1, 0]);
    }

    #[test]
    fn a_cancel_that_is_also_returns_is_one_button() {
        let later =
            Action { title: "Later".into(), role: Role::Cancel, shortcuts: vec![Shortcut::Enter] };
        let keep = Action { title: "Keep".into(), role: Role::Confirm, shortcuts: Vec::new() };
        let dialog = Dialog::new("Changed", None, Vec::new(), vec![keep, later]);
        assert_eq!(dialog.default_action(), Some(1));
        assert_eq!(dialog.button_order(), [1, 0]);
    }

    #[test]
    fn a_notice_is_its_title_its_reason_and_ok_as_the_way_out() {
        let dialog = Dialog::notice("Could Not Connect", "Connection refused.");
        assert_eq!(dialog.title, "Could Not Connect");
        assert_eq!(dialog.message.as_deref(), Some("Connection refused."));
        assert_eq!(dialog.actions, [Action::cancel("OK")]);
        assert!(dialog.fields.is_empty());
        assert_eq!(dialog.cancel_action(), Some(0));
        assert_eq!(dialog.default_action(), None);
        assert_eq!(dialog.button_order(), [0]);
        assert!(!dialog.affirms(&Reply::new(0, Vec::new())));
        assert_eq!(Dialog::notice("Done", "").message, None);
    }

    #[test]
    fn two_buttons_put_cancel_leading_and_the_verb_trailing() {
        let close = Dialog::confirm("Close vim?", None, "Close", Role::Destructive, Vec::new());
        assert_eq!(close.buttons(), Buttons::Row(vec![0, 1]));
        let import = Dialog::confirm("Import?", None, "Import", Role::Confirm, Vec::new());
        assert_eq!(import.buttons(), Buttons::Row(vec![0, 1]));
        assert_eq!(Dialog::notice("Done", "").buttons(), Buttons::Row(vec![0]));
    }

    #[test]
    fn three_buttons_stack_with_the_primary_on_top_and_cancel_last() {
        let dialog = Dialog::new(
            "Unsaved changes",
            None,
            Vec::new(),
            vec![
                Action::cancel("Cancel"),
                Action { title: "Discard".into(), role: Role::Destructive, shortcuts: Vec::new() },
                Action::confirm("Save"),
            ],
        );
        assert_eq!(dialog.buttons(), Buttons::Stack(vec![2, 1, 0]));
        assert_eq!(dialog.buttons().order(), [2, 1, 0]);
    }

    #[test]
    fn an_ordinary_confirmation_is_the_default() {
        let dialog = Dialog::confirm("Import?", None, "Import", Role::Confirm, Vec::new());
        assert_eq!(dialog.default_action(), Some(1));
        assert_eq!(dialog.button_order(), [1, 0]);
    }
}
