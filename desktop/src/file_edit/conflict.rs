//! The question a copy and its file both having changed is, and what each
//! answer does.

use std::path::Path;

use tether_core::RemoteFiles;
use tether_desktop_core::dialog::{Action, Dialog, Role, Shortcut};

use super::record::{Aside, Record};
use super::remote::{publish, pull, save_copy, upload_beside};
use super::roots::drop_aside;
use super::{Conflict, Deferred, SET_ASIDE};

/// A verb of the conflict question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    SaveCopy,
    Replace,
    Discard,
    Later,
}

/// The question's verbs, in order. Bytes a pull wrote over are kept beside
/// the far side's file or let go; the copy itself already matches it.
fn choices(record: &Record, exists: bool) -> &'static [Choice] {
    use Choice::*;
    match (record.aside == Some(Aside::Offered), exists) {
        (true, _) => &[SaveCopy, Discard, Later],
        (false, true) => &[SaveCopy, Replace, Discard, Later],
        (false, false) => &[SaveCopy, Later],
    }
}

/// The question a copy and its file both having changed is. No verb here is
/// Return's: a Return typed at the terminal as the sheet comes up must not
/// choose one. Return and Escape are both Later.
pub(super) fn conflict_dialog(record: &Record, label: &str, exists: bool) -> Dialog {
    let verb = |title: &str, role| Action { title: title.into(), role, shortcuts: Vec::new() };
    let actions = choices(record, exists)
        .iter()
        .map(|choice| match choice {
            Choice::SaveCopy => verb("Save as Copy", Role::Confirm),
            Choice::Replace => verb("Replace", Role::Destructive),
            Choice::Discard => verb("Discard My Changes", Role::Destructive),
            Choice::Later => Action {
                title: "Later".into(),
                role: Role::Cancel,
                shortcuts: vec![Shortcut::Enter],
            },
        })
        .collect();
    Dialog::new(
        if record.legacy {
            format!("Recover “{}” on {label}?", record.name)
        } else {
            format!("“{}” Changed on {label}", record.name)
        },
        record.legacy.then(|| record.path.clone()),
        Vec::new(),
        actions,
    )
}

/// Does what was chosen. Only Later puts the question off: a choice that
/// fails, or a question that got no answer, is asked again.
pub(super) async fn settle(
    files: &RemoteFiles,
    directory: &Path,
    record: &mut Record,
    deferred: &mut Deferred,
    conflict: Conflict,
    reply: Option<u64>,
) -> Result<(), String> {
    let (stamp, current, _) = conflict;
    let offered = record.aside == Some(Aside::Offered);
    let choice = reply
        .and_then(|reply| usize::try_from(reply).ok())
        .and_then(|reply| choices(record, current.is_some()).get(reply).copied());
    match (choice, current) {
        (Some(Choice::SaveCopy), _) if offered => {
            let aside = directory.join(SET_ASIDE);
            upload_beside(files, &aside, &record.path).await?;
            drop_aside(directory, record)
        }
        (Some(Choice::Discard), _) if offered => drop_aside(directory, record),
        (Some(Choice::SaveCopy), _) => save_copy(files, directory, record, stamp).await,
        (Some(Choice::Replace), Some(current)) => {
            publish(files, directory, record, stamp, current).await
        }
        // Into the copy, whatever it holds: the person said so.
        (Some(Choice::Discard), Some(current)) => {
            pull(files, directory, record, stamp, current, None).await.map(|_| ())
        }
        (Some(Choice::Later), _) => {
            deferred.insert(directory.to_owned(), conflict);
            Ok(())
        }
        _ => Err("The question could not be asked.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_verb_of_the_conflict_question_is_returns() {
        let mut record = Record::blank();
        for (aside, exists, verbs) in [
            (None, true, 4),
            (None, false, 2),
            (Some(Aside::Offered), true, 3),
            (Some(Aside::Offered), false, 3),
        ] {
            record.aside = aside;
            let dialog = conflict_dialog(&record, "Test host", exists);
            assert_eq!(dialog.default_action(), dialog.cancel_action());
            assert_eq!(dialog.cancel_action(), Some(dialog.actions.len() - 1));
            assert_eq!(dialog.actions[0].title, "Save as Copy");
            assert_eq!(dialog.actions.len(), verbs);
        }
    }
}
