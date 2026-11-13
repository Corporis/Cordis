//! Files from this machine sent to the far side: dropped on the browser, on
//! a folder row or on the terminal, chosen with Upload…, and asked about
//! when the name is taken.

use std::sync::Arc;

use tether_plugin::{TransferError, text};

#[cfg(any(test, feature = "gpui"))]
use crate::model::Ask;
use crate::model::{Inner, lock};
use crate::paths::{file_name, free_name, join, parent};
use crate::transfers::Direction;

impl Inner {
    /// Files dropped on the browser, sent into the directory it shows.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn receive(self: &Arc<Self>, sources: Vec<String>) {
        self.spawn(|this| Box::pin(async move { this.upload_all(sources).await }));
    }

    /// Files dropped on a folder row, sent into that folder.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn receive_into(self: &Arc<Self>, sources: Vec<String>, folder: String) {
        self.spawn(|this| Box::pin(async move { drop(this.upload_into(sources, folder).await) }));
    }

    #[cfg(any(test, feature = "gpui"))]
    pub(crate) async fn upload_all(self: &Arc<Self>, sources: Vec<String>) {
        let Some(directory) = lock(&self.state).directory.clone() else { return };
        self.upload_into(sources, directory).await;
    }

    /// Files dropped on the terminal (`receive(files:)`): sent where the
    /// browser is, or home before it has opened, and their paths there typed
    /// at the prompt. `false` when there is no file session to send them over.
    pub(crate) fn receive_files(self: &Arc<Self>, sources: Vec<String>) -> bool {
        if sources.is_empty() || !self.connected() {
            return false;
        }
        self.spawn(|this| Box::pin(async move { this.upload_for_shell(sources).await }));
        true
    }

    pub(crate) async fn upload_for_shell(self: &Arc<Self>, sources: Vec<String>) {
        let here = lock(&self.state).directory.clone();
        let directory = match here {
            Some(directory) => directory,
            None => {
                let Some(files) = self.shelf_or_fail() else { return };
                match files.home().await {
                    Ok(home) => home,
                    Err(error) => return self.fail(&error),
                }
            }
        };
        let arrived = self.upload_into(sources, directory).await;
        if !arrived.is_empty() {
            self.surface.paste(&text::shell_words(&arrived));
        }
    }

    /// The add button's menu (`MacHeader`): New Folder, Upload….
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn add_menu(self: &Arc<Self>) {
        use tether_plugin::MenuItem;
        let chosen = self.host.menu(vec![MenuItem::item("New Folder"), MenuItem::item("Upload…")]);
        self.spawn(|this| {
            Box::pin(async move {
                match chosen.await {
                    Some(0) => this.create_folder().await,
                    Some(1) => this.ask_upload(),
                    _ => {}
                }
            })
        });
    }

    /// Upload…: the view asks for the files.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn ask_upload(&self) {
        let Some(directory) = lock(&self.state).directory.clone() else { return };
        self.ask(Ask::Upload { directory });
    }

    /// Sends files from this machine into `directory`. A name already
    /// there is asked about (Replace, Keep Both), one at a time. The paths
    /// on the far side that arrived.
    pub(crate) async fn upload_into(
        self: &Arc<Self>,
        sources: Vec<String>,
        directory: String,
    ) -> Vec<String> {
        let (mut arrived, mut taken) = (Vec::new(), Vec::new());
        for source in sources {
            let target = join(&directory, &file_name(&source));
            // A failure stays on its row; a taken name is asked about below.
            match self.send(&source, &target, false).await {
                Ok(()) => arrived.push(target),
                Err(TransferError::Exists) => taken.push((source, target)),
                Err(_) => {}
            }
        }
        self.relist(&directory).await;
        for (source, target) in taken {
            arrived.extend(self.settle_conflict(&source, &target).await);
        }
        arrived
    }

    /// Lists `directory` again when it is the one on screen; another is
    /// not gone to.
    async fn relist(self: &Arc<Self>, directory: &str) {
        let here = lock(&self.state).directory.clone();
        if here.as_deref() == Some(directory) {
            self.list(directory.to_owned()).await;
        }
    }

    /// One copy up, its size read from this machine for the row.
    async fn send(
        self: &Arc<Self>,
        source: &str,
        target: &str,
        replace: bool,
    ) -> Result<(), TransferError> {
        let files = self.shelf_or_fail().ok_or(TransferError::Stopped)?;
        let total = std::fs::metadata(source).map_or(0, |metadata| metadata.len());
        let (local, remote) = (source.to_owned(), target.to_owned());
        let name = file_name(target);
        self.transfer(&name, Direction::Up, total, |transfer| {
            files.upload(local, remote, replace, transfer)
        })
        .await
    }

    /// Replace, Keep Both or Skip. Where the file arrived, when it did.
    async fn settle_conflict(self: &Arc<Self>, source: &str, target: &str) -> Option<String> {
        let title = format!("Replace “{}”?", text::display(&file_name(target)));
        let chosen = self.host.choose(&title, &["Keep Both", "Replace"], "Skip").await;
        let directory = parent(target);
        let landed = match chosen {
            Some(0) => {
                let files = self.shelf_or_fail()?;
                let listed = files.list(directory.clone()).await.unwrap_or_default();
                let taken: Vec<&str> = listed.iter().map(|entry| entry.name.as_str()).collect();
                let free = join(&directory, &free_name(&file_name(target), &taken));
                self.send(source, &free, false).await.map(|()| free)
            }
            Some(1) => self.send(source, target, true).await.map(|()| target.to_owned()),
            _ => return None,
        };
        self.relist(&directory).await;
        landed.ok()
    }
}
