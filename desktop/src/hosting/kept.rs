//! A host's login, kept a while after its last terminal closes, so the
//! next one opens without logging in again — no second one-time code. On a
//! Mac the OpenSSH master does this itself (`ControlPersist`); this is the
//! same for a login russh holds. A kept login is dropped when its time is
//! up, when the host changes, or when it turns out to have gone.

use std::time::{Duration, Instant};

use cordis_core::Connection;
use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::split::PaneId;

use crate::workspace::Desktop;

/// How long a login outlives its last terminal.
pub(crate) const KEPT_FOR: Duration = Duration::from_secs(10 * 60);
/// How often expired logins are let go.
pub(crate) const CHECK_EVERY: Duration = Duration::from_secs(60);

/// One host's login, with nothing open on it.
pub(crate) struct Kept {
    /// The host as it was dialled: a changed host is not lent this login.
    dialled: Host,
    connection: Connection,
    route: Option<String>,
    until: Instant,
}

impl Desktop {
    /// Before `id` goes: when it is the last terminal holding its host's
    /// login, the login is kept rather than closed with it.
    pub(crate) fn keep_login(&mut self, id: PaneId) {
        let Some(host) = self.terminals.host(id).map(str::to_owned) else { return };
        let Some(terminal) = self.terminals.get(id) else { return };
        let Some(dialled) = terminal.reach.dialled.clone() else { return };
        let route = terminal.reach.route.clone();
        let Some(connection) = self.terminals.live(id).and_then(|pane| pane.session.connection())
        else {
            return;
        };
        let others = self.terminals.on_host(&host).any(|other| other != id && self.is_live(other));
        if !others {
            self.keep_connection(dialled, connection, route);
        }
    }

    /// Keeps `connection`, a login to `dialled` nothing holds now, for
    /// whatever opens on that host next. One OpenSSH keeps itself.
    pub(crate) fn keep_connection(
        &mut self,
        dialled: Host,
        connection: Connection,
        route: Option<String>,
    ) {
        if !matches!(connection, Connection::Remote(_)) || !dialled.allows_reuse() {
            return;
        }
        let until = Instant::now() + KEPT_FOR;
        self.kept.insert(dialled.id.clone(), Kept { dialled, connection, route, until });
    }

    /// A kept login `host` may be lent, taken out of keeping: the terminal
    /// it opens holds it from then on.
    pub(crate) fn take_kept(&mut self, host: &Host) -> Option<(Connection, Option<String>)> {
        let kept = self.kept.remove(&host.id)?;
        (kept.until > Instant::now() && kept.dialled == *host && host.allows_reuse())
            .then_some((kept.connection, kept.route))
    }

    /// Lets go of logins whose time is up.
    pub(crate) fn expire_kept(&mut self) {
        let now = Instant::now();
        self.kept.retain(|_, kept| kept.until > now);
    }
}
