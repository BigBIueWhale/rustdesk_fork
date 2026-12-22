//! What the root service does in every round for the public port and for whoever serves it.

use super::{
    connections::Reception, descriptors::Question, service_child::ServiceChild,
    systemd::ServiceNotification,
};
use crate::{
    direct_service::{
        door::{self, Door},
        get_direct_port,
    },
    platform::{linux::former_password_for, restarts::Silence},
};
use hbb_common::{
    config::{self, Config},
    log,
    public_port::is_right,
};
use std::{
    io,
    net::TcpListener,
    sync::Arc,
    time::{Duration, Instant},
};

const LOOK_EVERY: Duration = Duration::from_secs(10);
/// How often the service looks for a password if it has none that can be read.
const SEARCH_EVERY: Duration = Duration::from_secs(60);

pub(super) struct PublicPort {
    pub(super) door: Door,
    reception: Reception,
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
        reception.open(door.listener())?;
        Ok(Self {
            door,
            reception,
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
            self.replace_wrong_port(now, systemd);
        }
        let state = self.door.state();
        if self
            .door
            .follow(is_wanted(child), now, door::open_public_port)
        {
            self.port_changed(systemd);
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

    /// Closes a port that is not the right one any more, here and in the store of systemd.
    fn replace_wrong_port(&mut self, now: Instant, systemd: &mut ServiceNotification) {
        let is_wrong = |listener: &Arc<TcpListener>| {
            let address = listener.local_addr();
            address.map_or(true, |address| !is_right(address, get_direct_port()))
        };
        if self.door.listener().is_some_and(is_wrong) {
            log::info!("The public port is opened anew, for IPv4 and IPv6");
            self.door.reopen(now);
            self.port_changed(systemd);
        }
    }

    /// Before the programs of other accounts start, which could take the port.
    pub(super) fn open_first(&mut self, systemd: &mut ServiceNotification) {
        self.replace_wrong_port(Instant::now(), systemd);
        loop {
            self.look_after(None, systemd);
            if !self.door.is_reopening(Instant::now()) {
                break;
            }
            // systemd and the reception still have a copy of the former one.
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn port_changed(&self, systemd: &mut ServiceNotification) {
        let listener = self.door.listener();
        if let Err(err) = self.reception.open(listener) {
            log::error!("No connection can be accepted: {err}");
        }
        let told = match listener {
            Some(listener) => systemd.keep_port(listener),
            None => systemd.drop_port(),
        };
        if let Err(err) = told {
            log::warn!("systemd was not told about the public port: {err}");
        }
    }

    fn hangs(&mut self, child: &ServiceChild, now: Instant) -> bool {
        if self.door.listener().is_none() {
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
