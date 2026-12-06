//! The cache's sweep (`crate::cache`), run by the app on a timer rather
//! than checked as anything is written: soon after launch, then every few
//! hours, here and once on each other machine a terminal is connected to.

use std::collections::HashSet;

use chrono::Local;
use gpui::{Context, Window};

use super::Desktop;
use crate::cache;
use crate::files_shelf::FileConnection;

impl Desktop {
    /// Kept logins are let go once their time is up (`hosting::kept`).
    pub(super) fn expire_kept_on_a_timer(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(crate::hosting::kept::CHECK_EVERY).await;
                if this.update(cx, |this, _| this.expire_kept()).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    pub(super) fn sweep_cache_on_a_timer(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let mut wait = cache::FIRST_SWEEP;
            loop {
                cx.background_executor().timer(wait).await;
                wait = cache::SWEEP_EVERY;
                let Ok((runtime, far)) =
                    this.update(cx, |this, _| (this.runtime.clone(), this.far_sides()))
                else {
                    return;
                };
                let now = Local::now();
                cx.background_executor().spawn(async move { cache::sweep_here(now) }).detach();
                for connection in far {
                    runtime.spawn(async move {
                        if let Ok(files) = connection.files().await {
                            cache::sweep_there(&files, now).await;
                        }
                    });
                }
            }
        })
        .detach();
    }

    /// One connected files session for each other machine a terminal is on.
    fn far_sides(&self) -> Vec<FileConnection> {
        let mut seen = HashSet::new();
        self.terminals
            .lives()
            .filter_map(|(id, _)| {
                let host = self.terminals.host(id)?;
                (host != cordis_desktop_core::hosts::LOCAL_ID && seen.insert(host.to_owned()))
                    .then(|| self.plugins.file_connection(id))
                    .flatten()
                    .filter(FileConnection::connected)
            })
            .collect()
    }
}
