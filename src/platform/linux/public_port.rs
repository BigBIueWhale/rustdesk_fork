//! What the root service does in every round for the public port and for whoever serves it.

use super::{
    connections::Reception, descriptors::Question, service_child::ServiceChild,
    systemd::ServiceNotification,
};
use crate::{
    direct_service::door::{self, Door},
    platform::{linux::former_password_for, restarts::Silence},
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

/// Whether systemd keeps the chosen port, or still another one or none.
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
    silence: Silence,
    next_look: Instant,
    next_search: Instant,
}

/// With the passwords of an older version, it depends on whose desktop it is.
fn is_wanted(child: Option<&ServiceChild>) -> bool {
    match child.and_then(|child| former_password_for(child.account)) {
        Some(prs) => !prs.is_empty() && !config::is_outgoing_only(),
        // Between two children, connections wait for the next one.
        None => door::is_wanted() || Config::has_former_passwords() && !config::is_outgoing_only(),
    }
}

impl PublicPort {
    /// `stored` is the port that systemd has kept while the service started again. After an update it
    /// can be another one than is wanted now.
    pub(super) fn new(stored: Option<TcpListener>) -> io::Result<Self> {
        let now = Instant::now();
        let door = Door::with(stored);
        let reception = Reception::new()?;
        reception.open(door.listeners().cloned().collect())?;
        Ok(Self {
            door,
            reception,
            kept: Kept::Yes,
            watched: None,
            question: None,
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
        if self.door.keep(is_wanted(child), &ports, now, door::open_public_port) {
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

    /// systemd keeps the chosen port while the service starts again. The former one is opened anew then.
    fn keep_with(&mut self, systemd: &mut ServiceNotification) {
        // It keeps every socket that it gets under this name, also one that is closed here.
        let told = systemd.drop_port().and_then(|()| match self.door.listeners().next() {
            Some(listener) => systemd.keep_port(listener),
            None => Ok(()),
        });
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
