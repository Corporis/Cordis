//! Links asked whether they still answer when they may have died without
//! a word: after a sleep, or when the network changed
//! (`cordis_desktop_core::links`). A link that died that way looks open
//! and shows nothing, and its keepalive takes half a minute to give up on
//! it. One asked twice that answers neither time is ended, and its host's
//! terminals reconnect without asking, as they do after time away.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use cordis_core::{Connection, TerminalSession};
use cordis_desktop_core::hosts::LOCAL_ID;
use cordis_desktop_core::links::{self, Watch};
use cordis_desktop_core::split::PaneId;
use gpui::{Context, Window};

use crate::workspace::Desktop;

/// How often the clocks and the addresses are looked at.
const LOOK_EVERY: Duration = Duration::from_secs(3);

/// How long after a link first does not answer it is asked again: one
/// whose network is still settling gets the time to.
const ASK_AGAIN: Duration = Duration::from_secs(5);

/// A live terminal's link, as it was when asked about.
struct Asked {
    id: PaneId,
    host: String,
    session: Arc<TerminalSession>,
    link: Connection,
}

impl Desktop {
    pub(crate) fn watch_links_on_a_timer(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let background = cx.background_executor().clone();
            let mut watch = Watch::new(
                Instant::now(),
                SystemTime::now(),
                background.spawn(async { links::addresses() }).await,
            );
            loop {
                background.timer(LOOK_EVERY).await;
                let addresses = background.spawn(async { links::addresses() }).await;
                if !watch.look(Instant::now(), SystemTime::now(), addresses) {
                    continue;
                }
                if this.update(cx, |this, cx| this.ask_links(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Every live terminal on another machine: its link asked, twice if it
    /// must be, and ended when neither is answered.
    fn ask_links(&mut self, cx: &mut Context<Self>) {
        for asked in self.links_to_ask() {
            let runtime = self.runtime.clone();
            let link = asked.link.clone();
            let answered = runtime.spawn(async move {
                if link.answers().await {
                    return true;
                }
                tokio::time::sleep(ASK_AGAIN).await;
                link.answers().await
            });
            cx.spawn(async move |this, cx| {
                if answered.await.unwrap_or(true) {
                    return;
                }
                let _ = this.update(cx, |this, _| this.link_died(asked));
            })
            .detach();
        }
    }

    fn links_to_ask(&self) -> Vec<Asked> {
        self.terminals
            .lives()
            .filter(|(id, _)| self.is_live(*id))
            .filter_map(|(id, pane)| {
                let host = self.terminals.host(id).filter(|host| *host != LOCAL_ID)?;
                Some(Asked {
                    id,
                    host: host.to_owned(),
                    session: pane.session.clone(),
                    link: pane.session.connection()?,
                })
            })
            .collect()
    }

    /// Its terminals end as lost; noted first, so that when they do their
    /// host reconnects rather than asks (`stopped`).
    fn link_died(&mut self, asked: Asked) {
        let still = self
            .terminals
            .live(asked.id)
            .is_some_and(|pane| Arc::ptr_eq(&pane.session, &asked.session));
        if !still || !self.is_live(asked.id) {
            return;
        }
        self.lost_away.insert(asked.host);
        self.runtime.spawn(async move { asked.link.sever().await });
    }
}
