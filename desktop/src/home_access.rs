//! The home folder, asked for once (`cordis_desktop_core::home`).
//!
//! A Mac's sandbox keeps the app out of `~/.ssh` until the person chooses
//! their home folder in an open panel, and nothing else lets them in: the
//! panel is the system's own question. So launch asks first, before the
//! configuration is read, and says what the panel is and what to do in it —
//! the one dialog here with a sentence, because the step after it is not
//! ours to word. Then the panel opens at the home folder, its button says
//! Allow. A folder that does not hold `~/.ssh` is said, and the panel is
//! offered again. A no — to the question or the panel — ends quietly and is
//! not asked again; the built-in client logs in without `~/.ssh`, and
//! Settings ▸ Identities ▸ SSH Config can still open the panel. Everywhere
//! else the folder is already reachable and nothing is asked.

use cordis_desktop_core::dialog::{Dialog, Role};
use cordis_desktop_core::folder_grants::Grants;
use cordis_desktop_core::home;
use gpui::{AsyncApp, Context, WeakEntity, Window};

use crate::platform;
use crate::workspace::Desktop;

/// The button in Settings that opens the panel.
pub(crate) const ALLOW: &str = "home-access";

impl Desktop {
    /// At launch: the home folder asked for when it is neither kept nor
    /// refused, and then `~/.ssh/config` offered for import. Asked of the
    /// window itself, not through a login's asker: a question left
    /// unanswered there runs out, and that is not the person's no.
    pub(crate) fn reach_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = home::folder()
            .filter(|folder| home::reachable().is_none() && Grants::load().asks_for(folder))
        else {
            return self.offer_import(cx);
        };
        let question = Dialog::confirm(
            "Allow Access to ~/.ssh?",
            Some("In the next panel, just click Allow.".into()),
            "Continue",
            Role::Confirm,
            Vec::new(),
        );
        let answer = platform::ask(window, &question);
        cx.spawn(async move |this, cx| {
            // The window went before an answer: asked again next launch.
            let Ok(reply) = answer.await else { return };
            match reply.filter(|reply| question.affirms(reply)) {
                Some(_) => choose(&folder, &this, cx),
                None => refused(),
            }
        })
        .detach();
    }

    /// Settings' button: the panel, without the question — pressing it
    /// was the answer.
    pub(crate) fn allow_home(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = home::folder() else { return };
        cx.spawn(async move |this, cx| choose(&folder, &this, cx)).detach();
    }
}

/// What the panel says above its list.
const PANEL: &str = "Click Allow to give Cordis access to ~/.ssh.";

/// The open panel at `folder`. Chosen, or a folder that holds it, it is
/// kept, and `~/.ssh/config` is read. Another folder is said, and the panel
/// offered again; closing the panel is a no.
fn choose(folder: &std::path::Path, this: &WeakEntity<Desktop>, cx: &mut AsyncApp) {
    let Some(chosen) = platform::allow_directory(folder, PANEL) else { return refused() };
    if !folder.starts_with(&chosen) {
        return again(folder, this, cx);
    }
    let kept = platform::keep_folder(&chosen);
    let _ = this.update(cx, |this, cx| {
        if let Err(error) = kept {
            this.tell(Dialog::notice("Could Not Keep Access to ~/.ssh", error), cx);
        }
        this.offer_import(cx);
        this.show_settings(cx);
    });
}

/// A folder that does not hold `~/.ssh` was chosen: the panel again, if
/// they want it. Not answering is not a no; launch asks next time.
fn again(folder: &std::path::Path, this: &WeakEntity<Desktop>, cx: &mut AsyncApp) {
    let folder = folder.to_path_buf();
    let retry = Dialog::confirm(
        "Wrong Folder",
        Some("Just click Allow, without choosing a folder.".into()),
        "Try Again",
        Role::Confirm,
        Vec::new(),
    );
    let _ = this.update(cx, |this, cx| {
        let asker = this.asker(None);
        cx.spawn(async move |this, cx| match asker.ask(retry.clone()).await {
            Some(reply) if retry.affirms(&reply) => choose(&folder, &this, cx),
            Some(_) => refused(),
            None => {}
        })
        .detach();
    });
}

/// Their own no: kept, so launch does not ask again.
fn refused() {
    if let Err(error) = platform::decline_home() {
        eprintln!("cordis-desktop: home folder: {error}");
    }
}
