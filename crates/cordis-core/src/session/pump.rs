//! The task that owns the producer.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::Ending;
use super::shared::{Command, Shared};
use crate::producer::{Output, Producer};

/// How long a program may keep its frame from being shown (DECSET 2026), as
/// in Ghostty. A program that dies part way through a redraw never ends it.
const HOLD: Duration = Duration::from_secs(1);

/// Returns at `deadline`, and never when there is none.
async fn expired(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Carries bytes between the producer and the terminal until one of them
/// stops.
pub(super) async fn pump<P: Producer>(
    shared: Arc<Shared>,
    mut producer: P,
    mut inbox: tokio::sync::mpsc::UnboundedReceiver<Command>,
    master: Option<crate::SshClient>,
) {
    let mut paused = false;
    let mut hold: Option<Instant> = None;
    let mut checkpoint = tokio::time::interval(Duration::from_millis(250));
    checkpoint.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            // Biased so a queued keystroke is sent before we park on output
            // again. Unbiased, a busy screen would starve typing.
            biased;

            command = inbox.recv() => {
                match command {
                    Some(Command::Write(bytes)) => {
                        if let Err(error) = producer.write(bytes).await {
                            shared.finish(Ending::Lost(error.to_string()));
                            return;
                        }
                    }
                    Some(Command::Resize(size, cell)) => {
                        // The engine already resized, in `resize`. This arm
                        // is only the half the producer has to carry.
                        if let Err(error) = producer.resize(size, cell).await {
                            shared.finish(Ending::Lost(error.to_string()));
                            return;
                        }
                    }
                    Some(Command::Pause) => paused = true,
                    Some(Command::Resume) => paused = false,
                    Some(Command::Close) | None => {
                        producer.close().await;
                        shared.finish(Ending::Closed);
                        return;
                    }
                }
            }

            _ = checkpoint.tick(), if shared.history.is_some() => {
                let shared = Arc::clone(&shared);
                let _ = tokio::task::spawn_blocking(move || shared.capture_history()).await;
            }

            () = expired(hold), if hold.is_some() => {
                hold = None;
                shared.end_hold();
            }

            output = producer.next_output(), if !paused => {
                match output {
                    Some(Output::Bytes(bytes)) => {
                        let fed = if shared.history.is_some() {
                            // Waits here when the disk falls behind.
                            let worker = Arc::clone(&shared);
                            match tokio::task::spawn_blocking(move || {
                                let fed = worker.feed(&bytes);
                                worker.hold_back();
                                fed
                            }).await {
                                Ok(fed) => fed,
                                Err(error) => { shared.finish(Ending::Lost(error.to_string())); return; }
                            }
                        } else {
                            shared.feed(&bytes)
                        };
                        hold = match fed.holding {
                            true if fed.frame || hold.is_none() => Some(Instant::now() + HOLD),
                            true => hold,
                            false => None,
                        };
                        // Nothing to draw while a program holds its frame,
                        // unless it finished one first.
                        if fed.frame || !fed.holding {
                            shared.announce();
                        }
                        let replies = fed.replies;

                        // The terminal answers some sequences itself — cursor
                        // position reports, device attributes. A program that
                        // asked and got no answer waits forever, so these go
                        // back out before anything else is read.
                        if !replies.is_empty()
                            && let Err(error) = producer.write(replies).await
                        {
                            shared.finish(Ending::Lost(error.to_string()));
                            return;
                        }
                    }
                    Some(Output::Exited(status)) => {
                        // Recorded, not acted on. Output can still arrive
                        // after the status, so ending the session here would
                        // drop a program's last line.
                        *shared.exit_status.lock().expect("exit status lock poisoned") =
                            Some(status);
                    }
                    None => {
                        // The stream is the authority on when it is over. An
                        // exit status we saw earlier says the shell ended on
                        // its own terms; without one, the channel went away
                        // underneath us.
                        let status = *shared.exit_status.lock().expect("exit status lock poisoned");
                        let ending = match (status, &master) {
                            // A remote shell can itself exit 255. Ask the same control
                            // socket before treating ssh's reserved status as a lost link.
                            (Some(255), Some(client))
                                if !client.master_running().await =>
                            {
                                Ending::Lost(format!("The SSH connection to {} closed.", client.target()))
                            }
                            (Some(status), _) => Ending::Exited(status),
                            (None, _) => Ending::Lost("the shell closed".to_owned()),
                        };
                        shared.finish(ending);
                        return;
                    }
                }
            }
        }
    }
}
