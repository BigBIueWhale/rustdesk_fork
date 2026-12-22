//! The places of the keyed sessions, and how a reconnect takes over the place of its dead session.

use super::*;

// Everybody here has proved the password, so these limits stop no attacker. They stop a program
// that opens connections without end, before it uses up the memory and the descriptors.

/// Remote control, files, cameras and terminals.
pub(super) const MAX_SESSIONS: usize = 16;

/// The sessions among them that are not Remote leave some places to it, so that forgotten ones
/// do not keep the owner from controlling the computer.
pub(super) const MAX_SESSIONS_BESIDE_REMOTE: usize = 12;

/// A tunnel has a connection for each one that a program opens through it, and a browser opens
/// many. This is what two viewers can open (`port_forward::MAX_PORT_FORWARD_CONNECTIONS_PROCESS`).
pub(super) const MAX_TUNNEL_CONNECTIONS: usize = 256;

/// Connections that have not logged in, or wait for a place. The login says which kind of place
/// they need, and whose they could take over.
pub(super) const MAX_WAITING: usize = 128;

/// How long a login waits for the session that it replaces to stop.
const TAKE_OVER_TIMEOUT: Duration = Duration::from_secs(5);

/// The viewer tries again by itself (`client::host_reason_passes`).
pub(super) const NO_PLACE: &str = "Too many sessions are open on the remote computer.";

/// So it does if a session that is ending still holds what the login needs.
pub(super) const EARLIER_SESSION: &str = "An earlier session has not ended yet.";

struct Place {
    id: i32,
    /// What the connection has a place for, or `None` as long as it waits for one.
    held_for: Option<AuthConnType>,
    /// What its login asks for.
    wants: Option<AuthConnType>,
    /// The connection that gets this place next, and how it learns of that.
    heir: Option<(i32, oneshot::Sender<()>)>,
}

static PLACES: StdMutex<Vec<Place>> = StdMutex::new(Vec::new());

/// Whether there is a place, if the connection `without` has none.
fn is_free(places: &[Place], conn_type: AuthConnType, without: Option<i32>) -> bool {
    let (mut tunnels, mut remotes, mut others) = (0, 0, 0);
    let counted = places.iter().filter(|place| Some(place.id) != without);
    for held_for in counted.filter_map(|place| place.held_for) {
        match held_for {
            AuthConnType::PortForward => tunnels += 1,
            AuthConnType::Remote => remotes += 1,
            _ => others += 1,
        }
    }
    match conn_type {
        AuthConnType::PortForward => tunnels < MAX_TUNNEL_CONNECTIONS,
        AuthConnType::Remote => remotes + others < MAX_SESSIONS,
        _ => remotes + others < MAX_SESSIONS && others < MAX_SESSIONS_BESIDE_REMOTE,
    }
}

/// The number of connections that a peer has keyed, whether or not it has logged in.
pub(super) fn keyed_connections() -> usize {
    PLACES.lock().unwrap().len()
}

/// Whether privacy mode, which connection `holder` has turned on, can soon end for a login of
/// `viewer`: the session is over, or it is an earlier one of this viewer and may be dead.
pub(super) fn may_make_way(holder: i32, viewer: &SessionKey) -> bool {
    let sessions = AUTHED_CONNS.lock().unwrap();
    sessions
        .iter()
        .find(|session| session.conn_id == holder && session.is_live())
        .map_or(true, |session| {
            session.belongs_to(AuthConnType::Remote, viewer)
        })
}

/// Whether `viewer` controls the computer in a session besides `id`. After an outage its new session
/// can begin before the former one ends.
pub(super) fn has_another_session(id: i32, viewer: &SessionKey) -> bool {
    let sessions = AUTHED_CONNS.lock().unwrap();
    sessions
        .iter()
        .any(|session| session.conn_id != id && session.belongs_to(AuthConnType::Remote, viewer))
}

/// What a peer holds from its keying until its connection has ended.
pub(super) struct SessionPlace(i32);

impl SessionPlace {
    pub(super) fn reserve(id: i32) -> Option<Self> {
        let mut places = PLACES.lock().unwrap();
        let waiting = places.iter().filter(|place| place.held_for.is_none());
        if waiting.count() >= MAX_WAITING {
            return None;
        }
        places.push(Place {
            id,
            held_for: None,
            wants: None,
            heir: None,
        });
        Some(Self(id))
    }

    #[cfg(test)]
    pub(super) fn is_waiting(&self) -> bool {
        let places = PLACES.lock().unwrap();
        places
            .iter()
            .any(|place| place.id == self.0 && place.held_for.is_none())
    }

    /// Returns whether `viewer` may log in here. If it has a session of the same type that no longer
    /// answers, that one ends first and passes its place on.
    ///
    /// No peer can end the session of another one this way. The viewer draws the session ID at
    /// random and sends it only over its own keyed connections, so nobody else can name the session.
    /// And only this host finds that a session is silent, from what it receives on that connection.
    ///
    /// If all places are taken, the session that has been silent for the longest time gives way. Its
    /// viewer may still come back, but nobody knows that, and this one is here.
    pub(super) async fn admits(&self, conn_type: AuthConnType, viewer: &SessionKey) -> bool {
        let inherited = {
            let sessions = AUTHED_CONNS.lock().unwrap();
            let mut places = PLACES.lock().unwrap();
            if let Some(own) = places.iter_mut().find(|place| place.id == self.0) {
                own.wants = Some(conn_type);
            }
            let mut silent: Vec<_> = sessions
                .iter()
                .filter(|session| session.is_live() && session.silent.is_some())
                .filter(|session| {
                    let has_no_heir = |place: &Place| place.id == session.conn_id && place.heir.is_none();
                    places.iter().any(has_no_heir)
                })
                .collect();
            silent.sort_by_key(|session| session.silent);
            let own = silent.iter().find(|session| session.belongs_to(conn_type, viewer));
            let replaced = own.map(|session| (session, HostEnd::TakenOver)).or_else(|| {
                let helps = |session: &&&AuthedConn| is_free(&places, conn_type, Some(session.conn_id));
                let is_full = !is_free(&places, conn_type, None);
                let oldest = silent.iter().filter(|_| is_full).find(helps);
                oldest.map(|session| (session, HostEnd::GaveWay))
            });
            replaced.and_then(|(session, end)| {
                let place = places.iter_mut().find(|place| place.id == session.conn_id)?;
                let (heir, inherited) = oneshot::channel();
                place.heir = Some((self.0, heir));
                session.host_end.send_replace(Some(end));
                Some(inherited)
            })
        };
        if let Some(inherited) = inherited {
            let _ = time::timeout(TAKE_OVER_TIMEOUT, inherited).await;
        }
        let mut places = PLACES.lock().unwrap();
        let free = is_free(&places, conn_type, None);
        let Some(own) = places.iter_mut().find(|place| place.id == self.0) else {
            return false;
        };
        if own.held_for.is_none() && free {
            own.held_for = Some(conn_type);
        }
        own.held_for.is_some()
    }
}

impl Drop for SessionPlace {
    fn drop(&mut self) {
        let mut places = PLACES.lock().unwrap();
        let Some(index) = places.iter().position(|place| place.id == self.0) else {
            return;
        };
        let ended = places.swap_remove(index);
        if let Some((id, heir)) = ended.heir {
            // An heir that has given up is gone, or refuses its login.
            // It takes its own kind of place when it goes on, unless the ended one was of that kind.
            if let Some(place) = places.iter_mut().find(|place| place.id == id) {
                if heir.send(()).is_ok() && place.wants == ended.held_for {
                    place.held_for = ended.held_for;
                }
            }
        }
    }
}

impl AuthedConn {
    fn belongs_to(&self, conn_type: AuthConnType, viewer: &SessionKey) -> bool {
        self.is_live()
            && self.conn_type == conn_type
            && viewer.session_id != 0
            && self.session_key == *viewer
    }
}
