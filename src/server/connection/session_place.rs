//! The places of the keyed sessions, and how a reconnect takes over the place of its dead session.

use super::*;

/// A few peers may log in while every place is taken, because the login says whose place they could
/// take over.
const MAX_WAITING: usize = 4;

/// A viewer sends its login as soon as the connection is keyed.
pub(super) const WAITING_LOGIN_LIMIT: Duration = Duration::from_secs(10);

/// How long a login waits for the session that it replaces to stop.
const TAKE_OVER_TIMEOUT: Duration = Duration::from_secs(5);

/// The viewer tries again by itself (`client::check_if_retry`).
pub(super) const NO_PLACE: &str = "Too many sessions are open on the remote computer.";

/// So it does if a session that is ending still holds what the login needs.
pub(super) const EARLIER_SESSION: &str = "An earlier session has not ended yet.";

struct Place {
    id: i32,
    /// This connection has none of the `MAX_AUTHED_SESSIONS` places yet.
    waiting: bool,
    /// The connection that gets this place next, and how it learns of that.
    heir: Option<(i32, oneshot::Sender<()>)>,
}

static PLACES: StdMutex<Vec<Place>> = StdMutex::new(Vec::new());

fn all_taken(places: &[Place]) -> bool {
    places.iter().filter(|place| !place.waiting).count() >= MAX_AUTHED_SESSIONS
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

/// What a peer holds from its keying until its connection has ended.
pub(super) struct SessionPlace(i32);

impl SessionPlace {
    pub(super) fn reserve(id: i32) -> Option<Self> {
        let mut places = PLACES.lock().unwrap();
        let waiting = all_taken(&places);
        if waiting && places.iter().filter(|place| place.waiting).count() >= MAX_WAITING {
            return None;
        }
        places.push(Place {
            id,
            waiting,
            heir: None,
        });
        Some(Self(id))
    }

    pub(super) fn is_waiting(&self) -> bool {
        let places = PLACES.lock().unwrap();
        places
            .iter()
            .any(|place| place.id == self.0 && place.waiting)
    }

    /// Returns whether `viewer` may log in here. If it has a session of the same type that no longer
    /// answers, that one ends first and passes its place on.
    ///
    /// No peer can end the session of another one this way. The viewer draws the session ID at
    /// random and sends it only over its own keyed connections, so nobody else can name the session.
    /// And only this host finds that a session is silent, from what it receives on that connection.
    pub(super) async fn admits(&self, conn_type: AuthConnType, viewer: &SessionKey) -> bool {
        let inherited = {
            let sessions = AUTHED_CONNS.lock().unwrap();
            let mut places = PLACES.lock().unwrap();
            let replaced = places.iter_mut().find_map(|place| {
                let session = sessions.iter().find(|session| {
                    session.conn_id == place.id
                        && session.silent
                        && session.belongs_to(conn_type, viewer)
                })?;
                place.heir.is_none().then_some((place, session))
            });
            replaced.map(|(place, session)| {
                let (heir, inherited) = oneshot::channel();
                place.heir = Some((self.0, heir));
                session.host_end.send_replace(Some(HostEnd::TakenOver));
                inherited
            })
        };
        if let Some(inherited) = inherited {
            let _ = time::timeout(TAKE_OVER_TIMEOUT, inherited).await;
        }
        let mut places = PLACES.lock().unwrap();
        let full = all_taken(&places);
        let Some(own) = places.iter_mut().find(|place| place.id == self.0) else {
            return false;
        };
        own.waiting &= full;
        !own.waiting
    }
}

impl Drop for SessionPlace {
    fn drop(&mut self) {
        let mut places = PLACES.lock().unwrap();
        let Some(index) = places.iter().position(|place| place.id == self.0) else {
            return;
        };
        if let Some((id, heir)) = places.swap_remove(index).heir {
            // An heir that has given up is gone, or refuses its login.
            if let Some(place) = places.iter_mut().find(|place| place.id == id) {
                if heir.send(()).is_ok() {
                    place.waiting = false;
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
