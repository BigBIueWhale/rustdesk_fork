//! The transfers a user started. The host takes a limited number of them at a time in each direction
//! and refuses the others, so those wait here until it has room.

use hbb_common::fs::{
    JobType, TransferJobMeta, MAX_ACTIVE_FILE_TRANSFER_READ_JOBS_PER_CONN,
    MAX_ACTIVE_FILE_TRANSFER_WRITE_JOBS_PER_CONN,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

/// The host does not say when it has removed a cancelled upload, so it gets this long.
const CANCELLED_UPLOAD: Duration = Duration::from_secs(2);

pub(super) struct NewTransfer {
    pub id: i32,
    pub r#type: JobType,
    pub path: String,
    pub to: String,
    pub file_num: i32,
    pub include_hidden: bool,
    pub is_download: bool,
}

impl NewTransfer {
    fn meta(&self) -> TransferJobMeta {
        let (remote, to) = if self.is_download {
            (&self.path, &self.to)
        } else {
            (&self.to, &self.path)
        };
        TransferJobMeta {
            id: self.id,
            remote: remote.clone(),
            to: to.clone(),
            show_hidden: self.include_hidden,
            file_num: self.file_num,
            is_remote: self.is_download,
        }
    }
}

pub(super) enum QueuedTransfer {
    New(NewTransfer),
    /// A paused one, which is already among the jobs.
    Resume {
        id: i32,
        is_download: bool,
    },
}

impl QueuedTransfer {
    pub fn id(&self) -> i32 {
        match self {
            Self::New(transfer) => transfer.id,
            Self::Resume { id, .. } => *id,
        }
    }

    fn is_download(&self) -> bool {
        match self {
            Self::New(transfer) => transfer.is_download,
            Self::Resume { is_download, .. } => *is_download,
        }
    }
}

struct Direction {
    limit: usize,
    waiting: VecDeque<QueuedTransfer>,
    /// The transfers the host has, and until when it may still have a cancelled one.
    at_host: HashMap<i32, Option<Instant>>,
}

impl Direction {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            waiting: VecDeque::new(),
            at_host: HashMap::new(),
        }
    }

    fn has_next(&mut self, retiring: usize) -> bool {
        if self.waiting.is_empty() {
            return false;
        }
        let now = Instant::now();
        self.at_host
            .retain(|_, until| until.map_or(true, |until| now < until));
        self.at_host.len() + retiring < self.limit
    }
}

pub(super) struct TransferQueue {
    uploads: Direction,
    downloads: Direction,
    started_downloads: HashSet<i32>,
}

impl Default for TransferQueue {
    fn default() -> Self {
        Self {
            // The host writes what is uploaded and reads what is downloaded.
            uploads: Direction::new(MAX_ACTIVE_FILE_TRANSFER_WRITE_JOBS_PER_CONN),
            downloads: Direction::new(MAX_ACTIVE_FILE_TRANSFER_READ_JOBS_PER_CONN),
            started_downloads: HashSet::new(),
        }
    }
}

impl TransferQueue {
    fn direction(&mut self, is_download: bool) -> &mut Direction {
        if is_download {
            &mut self.downloads
        } else {
            &mut self.uploads
        }
    }

    pub fn push(&mut self, transfer: QueuedTransfer) {
        self.direction(transfer.is_download())
            .waiting
            .push_back(transfer);
    }

    pub fn contains(&self, id: i32) -> bool {
        [&self.uploads, &self.downloads].iter().any(|direction| {
            direction.at_host.contains_key(&id)
                || direction.waiting.iter().any(|transfer| transfer.id() == id)
        })
    }

    /// Whether `next` has a transfer. `retiring` counts, for uploads and downloads, the cancelled
    /// ones that this computer still works on.
    pub fn has_next(&mut self, retiring: (usize, usize)) -> bool {
        self.uploads.has_next(retiring.0) || self.downloads.has_next(retiring.1)
    }

    /// Takes the next transfer that the host has room for. It keeps that room until `ended`.
    pub fn next(&mut self, retiring: (usize, usize)) -> Option<QueuedTransfer> {
        let direction = if self.uploads.has_next(retiring.0) {
            &mut self.uploads
        } else if self.downloads.has_next(retiring.1) {
            &mut self.downloads
        } else {
            return None;
        };
        let transfer = direction.waiting.pop_front()?;
        direction.at_host.insert(transfer.id(), None);
        if transfer.is_download() {
            self.started_downloads.insert(transfer.id());
        }
        Some(transfer)
    }

    pub fn ended(&mut self, id: i32) {
        self.uploads.at_host.remove(&id);
        self.downloads.at_host.remove(&id);
    }

    pub fn cancelled(&mut self, id: i32) {
        for direction in [&mut self.uploads, &mut self.downloads] {
            direction.waiting.retain(|transfer| transfer.id() != id);
        }
        // The host ends a cancelled download before it reads the next request.
        self.downloads.at_host.remove(&id);
        if let Some(until) = self.uploads.at_host.get_mut(&id) {
            until.get_or_insert_with(|| Instant::now() + CANCELLED_UPLOAD);
        }
    }

    pub fn was_download(&self, id: i32) -> bool {
        self.started_downloads.contains(&id)
    }

    /// The uploads or downloads that have not started, as they are saved for the next connection.
    pub fn metas(&self, is_download: bool) -> impl Iterator<Item = TransferJobMeta> + '_ {
        let direction = if is_download {
            &self.downloads
        } else {
            &self.uploads
        };
        direction
            .waiting
            .iter()
            .filter_map(|transfer| match transfer {
                QueuedTransfer::New(transfer) => Some(transfer.meta()),
                QueuedTransfer::Resume { .. } => None,
            })
    }
}
