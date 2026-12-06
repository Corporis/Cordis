//! A login's questions, put to the window one at a time from any thread.

use std::time::Duration;

use cordis_desktop_core::dialog::{Dialog, Reply};
use cordis_desktop_core::split::PaneId;
use tokio::sync::{mpsc, oneshot};

/// A question nobody answers ends the login (`IdentityModel` "No answer in time.").
const ANSWER: Duration = Duration::from_secs(90);

/// A question for the window, and where its answer goes.
pub struct Question {
    pub pane: Option<PaneId>,
    pub dialog: Dialog,
    pub answer: oneshot::Sender<Option<Reply>>,
    /// Told when the question goes up: its time to answer starts then.
    pub shown: oneshot::Sender<()>,
}

/// Puts a login's questions to the window, from any thread.
#[derive(Clone)]
pub struct Asker {
    pub pane: Option<PaneId>,
    pub questions: mpsc::UnboundedSender<Question>,
    pub runtime: tokio::runtime::Handle,
}

impl Asker {
    /// The reply, or `None` when the person declined, the window went away,
    /// or nobody answered in time.
    pub async fn ask(&self, dialog: Dialog) -> Option<Reply> {
        self.ask_within(dialog, ANSWER).await
    }

    /// Questions go up one at a time, so `limit` runs from when this one is
    /// shown: one still waiting behind another cannot run out unseen.
    async fn ask_within(&self, dialog: Dialog, limit: Duration) -> Option<Reply> {
        let (answer, reply) = oneshot::channel();
        let (shown, presented) = oneshot::channel();
        let affirm = dialog.clone();
        self.questions.send(Question { pane: self.pane, dialog, answer, shown }).ok()?;
        // Dropped unshown: its terminal went, or the window did.
        presented.await.ok()?;
        // A GPUI task can ask too. Bind the timer to the session runtime
        // before awaiting it on the caller's executor.
        let timed = {
            let _runtime = self.runtime.enter();
            tokio::time::timeout(limit, reply)
        };
        let reply = timed.await.ok()?.ok()??;
        affirm.affirms(&reply).then_some(reply)
    }
}

#[cfg(test)]
mod asker_tests {
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    use cordis_desktop_core::login;

    use super::*;

    #[test]
    fn a_ui_task_can_ask_without_entering_tokio() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (questions, mut inbox) = mpsc::unbounded_channel();
        let asker = Asker { pane: None, questions, runtime: runtime.handle().clone() };
        let mut reply = std::pin::pin!(asker.ask(login::password("Test host", "localhost")));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(reply.as_mut().poll(&mut cx), Poll::Pending);
        let question = inbox.try_recv().unwrap();
        question.shown.send(()).unwrap();
        question
            .answer
            .send(Some(Reply { action: 1, values: vec!["test password".into()] }))
            .unwrap();
        let Poll::Ready(Some(answer)) = reply.as_mut().poll(&mut cx) else {
            panic!("the UI task did not receive the answer");
        };
        assert_eq!(answer.values, ["test password"]);
    }

    /// Two questions, one sheet at a time: the second waits longer than its
    /// limit behind the first and is still answerable once it is shown.
    #[test]
    fn a_queued_question_does_not_run_out_before_it_is_shown() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (questions, mut inbox) = mpsc::unbounded_channel();
        let asker = Asker { pane: None, questions, runtime: runtime.handle().clone() };
        let limit = Duration::from_millis(40);
        runtime.block_on(async {
            let waiting = asker.clone();
            let queued = tokio::spawn(async move {
                waiting.ask_within(login::password("Test host", "localhost"), limit).await
            });
            let question = inbox.recv().await.unwrap();
            tokio::time::sleep(limit * 3).await;
            assert!(!queued.is_finished());
            question.shown.send(()).unwrap();
            question.answer.send(Some(Reply { action: 1, values: vec!["late".into()] })).unwrap();
            assert_eq!(queued.await.unwrap().unwrap().values, ["late"]);

            // Shown and left alone, it does run out.
            let unanswered = asker.ask_within(login::password("Test host", "localhost"), limit);
            let shown = async {
                let question = inbox.recv().await.unwrap();
                question.shown.send(()).unwrap();
                // Kept open: nobody answers.
                question.answer
            };
            let (reply, _answer) = tokio::join!(unanswered, shown);
            assert_eq!(reply, None);
        });
    }
}
