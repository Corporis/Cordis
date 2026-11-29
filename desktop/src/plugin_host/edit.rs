//! What a file being edited on a Mac asks of the window.

use gpui::{AsyncWindowContext, WeakEntity};
use tether_desktop_core::dialog::Dialog;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use super::requests::{Request, roundtrip};
use crate::platform;
use crate::workspace::Desktop;

pub(crate) enum EditAction {
    Apple(serde_json::Value),
    Ask(Dialog),
}

#[derive(Clone)]
pub(crate) struct EditUi(pub(super) UnboundedSender<Request>);

impl EditUi {
    #[cfg(test)]
    pub(crate) fn closed() -> Self {
        let (sender, _) = tokio::sync::mpsc::unbounded_channel();
        Self(sender)
    }

    pub(crate) async fn request(&self, action: EditAction) -> Option<serde_json::Value> {
        roundtrip(&self.0, |reply| Request::Edit { action, reply }).await.flatten()
    }

    pub(crate) fn refresh(&self) {
        let _ = self.0.send(Request::Refresh);
    }
}

/// An editor's request: an Apple service call, or a question. `false` when the window is gone.
pub(super) fn answer_edit(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    action: EditAction,
    reply: oneshot::Sender<Option<serde_json::Value>>,
) -> bool {
    let result = this.update_in(cx, |_, window, _| match action {
        EditAction::Apple(request) => Ok(platform::apple_service(&request).and_then(Result::ok)),
        EditAction::Ask(dialog) => {
            platform::present_for_question();
            Err(platform::ask(window, &dialog))
        }
    });
    match result {
        Ok(Ok(index)) => {
            let _ = reply.send(index);
            true
        }
        Ok(Err(pending)) => {
            // Off the loop: an open question holds up no other plugin's request.
            cx.background_executor()
                .spawn(async move {
                    let answer = pending.await.ok().flatten();
                    let _ = reply.send(answer.map(|answer| serde_json::json!(answer.action)));
                })
                .detach();
            true
        }
        Err(_) => false,
    }
}
