//! What the root service does in every round for the public port and for whoever serves it.

use super::service_child::ServiceChild;
use crate::{
    direct_service::door::{self, Door},
    platform::restarts::Silence,
};
use hbb_common::{config::Config, log};
use std::time::{Duration, Instant};

const LOOK_EVERY: Duration = Duration::from_secs(10);
/// How often the service looks for a password if it has none that can be read.
const SEARCH_EVERY: Duration = Duration::from_secs(60);

pub(super) struct PublicPort {
    pub(super) door: Door,
    /// The child that the signs of life come from.
    watched: Option<u32>,
    silence: Silence,
    next_look: Instant,
    next_search: Instant,
}

impl PublicPort {
    pub(super) fn new() -> Self {
        let now = Instant::now();
        Self {
            door: Door::default(),
            watched: None,
            silence: Silence::default(),
            next_look: now,
            next_search: now + SEARCH_EVERY,
        }
    }

    /// Returns whether `child` has to be replaced: it must not keep the port that it has, or it has
    /// not served it for a minute.
    pub(super) fn look_after(&mut self, child: Option<&ServiceChild>) -> bool {
        let now = Instant::now();
        if now >= self.next_search {
            self.next_search = now + SEARCH_EVERY;
            Config::find_missing_password();
        }
        let had_port = self.door.listener().is_some();
        let has_changed = self
            .door
            .follow(door::is_wanted(), now, door::open_public_port);
        let Some(child) = child else {
            self.watched = None;
            return false;
        };
        if self.watched != Some(child.id()) {
            self.watched = Some(child.id());
            self.silence.begin_anew();
            self.next_look = now + LOOK_EVERY;
        }
        if !has_changed {
            return self.hangs(child, now);
        }
        had_port
            || child
                .bring_in_line(Some(&self.door), crate::ipc::read_linux_service_child_state)
                .map_err(|err| log::error!("{err}"))
                .is_err()
    }

    fn hangs(&mut self, child: &ServiceChild, now: Instant) -> bool {
        if now < self.next_look {
            return false;
        }
        self.next_look = now + LOOK_EVERY;
        if child.has_shown_life() {
            self.silence.heard();
            return false;
        }
        let hangs = self.silence.missed(now, Silence::NETWORK);
        log::warn!(
            "Service child pid {} {} the public port",
            child.id(),
            if hangs { "hangs and does not serve" } else { "does not serve" }
        );
        hangs
    }
}
