//! What the root service does in every round for the public port and for whoever serves it.

use super::{
    connections::Reception, descriptors::Question, service_child::ServiceChild,
    systemd::{ServiceNotification, StoredPorts},
};
use crate::{
    direct_service::door::{self, Door},
    platform::restarts::Silence,
};
use hbb_common::{
    config::{self, Config},
    log,
};
use std::{
    io,
    net::TcpListener,
    time::{Duration, Instant},
};

const LOOK_EVERY: Duration = Duration::from_secs(10);
/// How often the service looks for a password if it has none that can be read.
const SEARCH_EVERY: Duration = Duration::from_secs(60);

/// Whether systemd keeps the ports that are open, or still others or none.
#[derive(PartialEq)]
enum Kept {
    Yes,
    NotYet,
    /// It took no message, and gets it again in the next round.
    Refused,
}

pub(super) struct PublicPort {
    pub(super) door: Door,
    reception: Reception,
    kept: Kept,
    /// The child that is looked after, and what it was asked last.
    watched: Option<u32>,
    question: Option<Question>,
    has_answered: bool,
    silence: Silence,
    next_look: Instant,
    next_search: Instant,
}

/// Only the child knows whether its account has a password of an older version.
fn is_wanted() -> bool {
    door::is_wanted() || Config::has_former_passwords() && !config::is_outgoing_only()
}

impl PublicPort {
    /// `stored` are the ports that systemd has kept while the service started again. Those that are not
    /// wanted any more are closed in the first round.
    pub(super) fn new(stored: StoredPorts) -> io::Result<Self> {
        let now = Instant::now();
        let door = Door::with(stored.usable);
        let reception = Reception::new()?;
        reception.open(door.listeners().cloned().collect())?;
        Ok(Self {
            door,
            reception,
            // The first round then tells systemd which ones it should keep.
            kept: if stored.has_others { Kept::NotYet } else { Kept::Yes },
            watched: None,
            question: None,
            has_answered: false,
            silence: Silence::default(),
            next_look: now,
            next_search: now + SEARCH_EVERY,
        })
    }

    pub(super) fn serve_with(&self, child: &ServiceChild) {
        self.reception.serve_with(&child.connections);
    }

    /// Returns whether `child` has to be replaced, because it has taken no connection for a minute.
    pub(super) fn look_after(
        &mut self,
        child: Option<&ServiceChild>,
        systemd: &mut ServiceNotification,
    ) -> bool {
        let now = Instant::now();
        if now >= self.next_search {
            self.next_search = now + SEARCH_EVERY;
            Config::find_missing_password();
            self.close_wrong(now, systemd);
        }
        let state = self.door.state();
        let ports = Config::public_ports();
        if self.door.keep(is_wanted(), &ports, now, door::open_public_port) {
            self.pass_on();
        }
        if self.kept != Kept::Yes {
            self.keep_with(systemd);
        }
        let Some(child) = child else {
            self.watched = None;
            return false;
        };
        if self.watched != Some(child.id()) {
            self.watched = Some(child.id());
            self.question = None;
            self.has_answered = false;
            self.silence.begin_anew();
            self.next_look = now + LOOK_EVERY;
        }
        if self.door.state() != state {
            let told = child.bring_in_line(
                Some(self.door.state()),
                crate::ipc::read_linux_service_child_state,
            );
            if let Err(err) = told {
                log::error!("{err}");
            }
        }
        if now < self.next_look {
            return false;
        }
        self.next_look = now + LOOK_EVERY;
        self.hangs(child, now)
    }

    /// Whether the child that is looked after has ever taken a connection.
    pub(super) fn has_answered(&self) -> bool {
        self.has_answered
    }

    /// Closes a port that serves only one family although the system has both, here and in the store of
    /// systemd.
    fn close_wrong(&mut self, now: Instant, systemd: &mut ServiceNotification) {
        if self.door.close_wrong(now) {
            self.pass_on();
            self.keep_with(systemd);
        }
    }

    /// Before the programs of other accounts start, which could take the port.
    pub(super) fn open_first(&mut self, systemd: &mut ServiceNotification) {
        self.close_wrong(Instant::now(), systemd);
        loop {
            self.look_after(None, systemd);
            if !self.door.is_reopening(Instant::now()) {
                break;
            }
            // systemd and the reception still have a copy of the former one.
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn pass_on(&mut self) {
        if let Err(err) = self.reception.open(self.door.listeners().cloned().collect()) {
            log::error!("No connection can be accepted: {err}");
        }
        self.kept = Kept::NotYet;
    }

    /// systemd keeps the ports while the service starts again.
    fn keep_with(&mut self, systemd: &mut ServiceNotification) {
        // It keeps every socket that it gets under this name, also one that is closed here. The chosen
        // port comes first: a unit of the administrator may allow only one.
        let told = systemd
            .drop_ports()
            .and_then(|()| self.door.listeners().try_for_each(|port| systemd.keep_port(port)));
        let former = std::mem::replace(&mut self.kept, Kept::Yes);
        if let Err(err) = told {
            if former == Kept::NotYet {
                log::warn!("systemd was not told about the public port yet: {err}");
            }
            self.kept = Kept::Refused;
        }
    }

    fn hangs(&mut self, child: &ServiceChild, now: Instant) -> bool {
        if self.door.listeners().next().is_none() {
            // Nobody takes connections now, so nobody answers.
            self.question = None;
            self.silence.begin_anew();
            return false;
        }
        let is_open = |question: &Question| !question.is_answered_within(Duration::ZERO);
        if !self.question.as_ref().is_some_and(is_open) {
            if self.question.take().is_some() {
                self.has_answered = true;
                self.silence.heard();
            }
            match child.connections.ask() {
                Ok(question) => {
                    self.question = Some(question);
                    return false;
                }
                Err(err) => log::debug!("The child cannot be asked: {err}"),
            }
        }
        let hangs = self.silence.missed(now, Silence::NETWORK);
        log::warn!(
            "Service child pid {} {}",
            child.id(),
            if hangs { "hangs" } else { "takes no connections" }
        );
        hangs
    }
}
