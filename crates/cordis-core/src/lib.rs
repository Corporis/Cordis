//! Cordis's public API: the component a consuming application imports.
//!
//! It binds a remote byte stream to a terminal engine and owns their shared
//! lifecycle. Everything below it — `russh`, `libghostty-vt`, the async
//! runtime — is an implementation detail a consumer never names (spec §3, §16).
//!
//! The shape a consumer uses:
//!
//! ```no_run
//! # use std::sync::Arc;
//! # use cordis_core::{Credential, Dial};
//! # use cordis_core::ssh::Endpoint;
//! # use cordis_core::terminal::{Input, Key, ScreenSize};
//! # async fn example(
//! #     verifier: Arc<dyn cordis_core::ssh::HostVerifier>,
//! # ) -> Result<(), Box<dyn std::error::Error>> {
//! let session = Dial::new(Endpoint::new("example.org", 22), "scientist")
//!     .verifier(verifier)
//!     .size(ScreenSize::new(120, 40))
//!     .connect(vec![Credential::Password("…".into())])
//!     .await?;
//!
//! session.send(&Input::key(Key::Enter))?;
//!
//! while session.changed().await {
//!     render(&session.frame());
//! }
//! # Ok(()) }
//! # fn render(_: &cordis_core::ScreenFrame) {}
//! ```

mod connection;
mod dial;
mod error;
mod forward;
mod frame;
pub mod history;
mod local;
mod producer;
mod remote_files;
mod session;
mod ssh_client;
mod ssh_master;

pub use connection::{Capture, Channel, Connection, ConnectionError};
pub use dial::{Credential, Dial, DialError, Jump, Route, SkippedKey};
pub use error::CordisError;
pub use forward::{ForwardedPort, Forwards, Listener};
pub use frame::{Cells, FrameUpdate, MouseTracking, ScreenFrame, ScreenRow, StyledRun, UpdatedRow};
pub use local::Local;
pub use producer::{Output, Producer, ProducerError};
pub use remote_files::RemoteFiles;
pub use session::{Ending, SessionError, Share, TerminalSession};
pub use ssh_client::{OpenSshConfig, SshClient};
/// What a long call takes so a consumer can stop it from elsewhere; a file
/// transfer checks it between chunks and undoes what it started.
pub use tokio_util::sync::CancellationToken;

pub use cordis_files as files;
pub use cordis_local as local_shell;
pub use cordis_ssh as ssh;
pub use cordis_terminal as terminal;
pub use cordis_tunnel as tunnel;

/// What this build is composed of, for diagnostics and about screens.
pub fn composition() -> Vec<String> {
    vec![
        cordis_ssh::backend_description(),
        cordis_local::backend_description(),
        cordis_terminal::engine_description().to_owned(),
    ]
}
