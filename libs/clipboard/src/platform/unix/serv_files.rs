use super::local_file::LocalFile;
use crate::{
    copied_files::PATH_TOO_LONG,
    exchange::{write_long_paths, SAME_LIST_FOR},
    platform::unix::local_file::construct_file_list,
    ClipboardFile, CliprdrError, LeftOut,
};
use hbb_common::{
    bytes::{BufMut, BytesMut},
    give_back::GiveBack,
    log,
};
use parking_lot::Mutex;
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Instant};

/// One copy of local files. `CliprdrFileContentsRequest` names a file only by its index, so a list
/// never changes after it is built; copying again builds another, and so does a question after a while. The connections it was announced
/// to own it, and it is gone when the last of them lets go.
pub type SharedFileList = Arc<Mutex<ClipFiles>>;

/// The controlled clipboard service's latest copy, held only until its announcement takes it.
static SYNCED_FILES: Mutex<Option<SharedFileList>> = Mutex::new(None);

#[derive(Debug)]
enum FileContentsRequest {
    Size {
        stream_id: i32,
        file_idx: usize,
    },

    Range {
        stream_id: i32,
        file_idx: usize,
        offset: u64,
        length: u64,
    },
}

#[derive(Default)]
struct Reader {
    takes_long_paths: bool,
    /// Its user knows what he does not get.
    is_told: bool,
    /// When it has last asked for the list or for a piece of a file.
    asked: Option<Instant>,
}

pub struct ClipFiles {
    copied: Vec<String>,
    made: Instant,
    file_list: Vec<LocalFile>,
    files_pdu: Vec<u8>,
    /// How many files the usual list has. The paths of the others are too long for it.
    usual_count: usize,
    left_out: LeftOut,
    /// The connections that were sent a list of this copy.
    readers: HashMap<i32, Reader>,
    _give_back: GiveBack,
}

impl ClipFiles {
    fn new(clipboard_files: &[String]) -> Result<Self, CliprdrError> {
        let clipboard_paths = clipboard_files
            .iter()
            .map(|s| PathBuf::from(s))
            .collect::<Vec<_>>();
        let (file_list, left_out) = construct_file_list(&clipboard_paths)?;
        let _give_back = GiveBack::after(file_list.len());
        let usual_count = file_list.iter().take_while(|file| !file.has_long_path()).count();
        let mut files = Self {
            copied: clipboard_files.to_vec(),
            made: Instant::now(),
            file_list,
            files_pdu: Vec::new(),
            usual_count,
            left_out,
            readers: HashMap::new(),
            _give_back,
        };
        files.build_file_list_pdu()?;
        Ok(files)
    }

    /// What was copied, as the clipboard has it.
    pub(crate) fn copied(&self) -> &[String] { &self.copied }

    /// Whether this connection has not asked for anything for so long that the copied folders can be looked into anew.
    pub(crate) fn is_old(&self, conn_id: i32, now: Instant) -> bool {
        let asked = self.readers.get(&conn_id).and_then(|reader| reader.asked);
        now.saturating_duration_since(asked.map_or(self.made, |asked| asked.max(self.made))) > SAME_LIST_FOR
    }

    /// The list as the computer behind this connection can take it.
    pub fn file_list_pdu(&mut self, conn_id: i32, takes_long_paths: bool) -> Vec<u8> {
        let reader = self.readers.entry(conn_id).or_default();
        reader.takes_long_paths = takes_long_paths;
        reader.asked = Some(Instant::now());
        if takes_long_paths || self.usual_count == self.file_list.len() { return self.files_pdu.clone(); }
        let mut list = self.files_pdu[..4 + 592 * self.usual_count].to_vec();
        list[..4].copy_from_slice(&(self.usual_count as u32).to_le_bytes());
        list
    }

    /// What the user behind this connection has to know when he pastes this, once. Some computers ask for the list
    /// after each copy, so only a request for the content of a file means a paste, unless there are only folders.
    pub fn take_left_out(&mut self, conn_id: i32, is_list_request: bool) -> Option<LeftOut> {
        let reader = self.readers.get_mut(&conn_id).filter(|reader| !reader.is_told)?;
        if is_list_request && self.file_list.iter().any(|file| !file.is_dir) { return None; }
        reader.is_told = true;
        let mut left_out = self.left_out.clone();
        if !reader.takes_long_paths {
            for file in &self.file_list[self.usual_count..] { left_out.add(&file.pasted_path(), PATH_TOO_LONG); }
        }
        (!left_out.is_empty()).then_some(left_out)
    }

    /// As if nobody had asked for a while.
    #[cfg(test)]
    pub(crate) fn make_older(&mut self) {
        let earlier = |time: Instant| time.checked_sub(SAME_LIST_FOR + std::time::Duration::from_secs(1)).unwrap();
        self.made = earlier(self.made);
        for reader in self.readers.values_mut() { reader.asked = reader.asked.map(earlier); }
    }

    #[cfg(test)]
    pub(super) fn place_of(&self, index: usize) -> PathBuf { self.file_list[index].path.clone() }

    fn build_file_list_pdu(&mut self) -> Result<(), CliprdrError> {
        let mut data = BytesMut::with_capacity(4 + 592 * self.file_list.len());
        data.put_u32_le(self.file_list.len() as u32);
        for file in self.file_list.iter() {
            data.put(file.as_bin()?.as_slice());
        }
        let mut list = data.to_vec();
        let long: Vec<(usize, Vec<u16>)> = self.file_list.iter().enumerate().skip(self.usual_count)
            .map(|(index, file)| (index, file.pasted_path().encode_utf16().collect())).collect();
        write_long_paths(&mut list, long.iter().map(|(index, path)| (*index, path.as_slice())));
        self.files_pdu = list;
        Ok(())
    }

    fn serve_file_contents(
        &mut self,
        conn_id: i32,
        request: FileContentsRequest,
    ) -> Result<ClipboardFile, CliprdrError> {
        self.readers.entry(conn_id).or_default().asked = Some(Instant::now());
        let (file_idx, file_contents_resp) = match request {
            FileContentsRequest::Size {
                stream_id,
                file_idx,
            } => {
                log::debug!("file contents (size) requested from conn: {}", conn_id);
                let Some(file) = self.file_list.get(file_idx) else {
                    log::error!(
                        "invalid file index {} requested from conn: {}",
                        file_idx,
                        conn_id
                    );
                    return Err(CliprdrError::InvalidRequest {
                        description: format!(
                            "invalid file index {} requested from conn: {}",
                            file_idx, conn_id
                        ),
                    });
                };

                log::debug!(
                    "conn {} requested file-{}: {}",
                    conn_id,
                    file_idx,
                    file.name
                );

                let size = file.size;
                (
                    file_idx,
                    ClipboardFile::FileContentsResponse {
                        msg_flags: 0x1,
                        stream_id,
                        requested_data: size.to_le_bytes().to_vec(),
                    },
                )
            }
            FileContentsRequest::Range {
                stream_id,
                file_idx,
                offset,
                length,
            } => {
                log::debug!(
                    "file contents (range from {} length {}) request from conn: {}",
                    offset,
                    length,
                    conn_id
                );
                let Some(file) = self.file_list.get_mut(file_idx) else {
                    log::error!(
                        "invalid file index {} requested from conn: {}",
                        file_idx,
                        conn_id
                    );
                    return Err(CliprdrError::InvalidRequest {
                        description: format!(
                            "invalid file index {} requested from conn: {}",
                            file_idx, conn_id
                        ),
                    });
                };
                log::debug!(
                    "conn {} requested file-{}: {}",
                    conn_id,
                    file_idx,
                    file.name
                );

                if offset > file.size {
                    log::error!("invalid reading offset requested from conn: {}", conn_id);
                    return Err(CliprdrError::InvalidRequest {
                        description: format!(
                            "invalid reading offset requested from conn: {}",
                            conn_id
                        ),
                    });
                }
                // §20 integer-overflow guard: a peer cb_requested=-1 makes length=u64::MAX; the old
                // `offset + length > file.size` WRAPPED, selected `length`, and `vec![0u8; length]`
                // below OOMs/panics. clamp_file_read_size() reads at most `length`, capped at the
                // remaining file bytes, overflow-safe (unit-tested at the bottom of this file).
                let read_size = clamp_file_read_size(offset, length, file.size);

                let mut buf = vec![0u8; read_size as usize];

                file.read_exact_at(&mut buf, offset)?;

                (
                    file_idx,
                    ClipboardFile::FileContentsResponse {
                        msg_flags: 0x1,
                        stream_id,
                        requested_data: buf,
                    },
                )
            }
        };

        log::debug!("file contents sent to conn: {}", conn_id);
        Ok(file_contents_resp)
    }
}

pub fn read_file_contents(
    files: &SharedFileList,
    conn_id: i32,
    stream_id: i32,
    list_index: i32,
    dw_flags: i32,
    n_position_low: i32,
    n_position_high: i32,
    cb_requested: i32,
) -> Result<ClipboardFile, CliprdrError> {
    let fcr = if dw_flags == 0x1 {
        FileContentsRequest::Size {
            stream_id,
            file_idx: list_index as usize,
        }
    } else if dw_flags == 0x2 {
        let offset = (u64::from(n_position_high as u32) << 32)
            | u64::from(n_position_low as u32);
        let length = cb_requested as u64;

        FileContentsRequest::Range {
            stream_id,
            file_idx: list_index as usize,
            offset,
            length,
        }
    } else {
        return Err(CliprdrError::InvalidRequest {
            description: format!("got invalid FileContentsRequest, dw_flats: {dw_flags}"),
        });
    };

    files.lock().serve_file_contents(conn_id, fcr)
}

/// Lists the files the local user just copied.
pub fn list_local_files(files: &[String]) -> Result<SharedFileList, CliprdrError> {
    Ok(Arc::new(Mutex::new(ClipFiles::new(files)?)))
}

pub fn sync_files(files: &[String]) -> Result<(), CliprdrError> {
    // A copy that cannot be listed must not leave the previous one to be announced in its place.
    let mut synced = SYNCED_FILES.lock();
    *synced = None;
    *synced = Some(list_local_files(files)?);
    Ok(())
}

pub(crate) fn take_synced_files() -> Option<SharedFileList> {
    SYNCED_FILES.lock().take()
}

/// Clamp a peer-requested read `length` to the bytes remaining after `offset`, overflow-safe.
/// The CLIPRDR file-contents serve path computes `length = cb_requested as u64` from a peer i32, so a
/// negative cb_requested yields u64::MAX and `offset + length` would WRAP; `saturating_sub` keeps this
/// correct even if `offset` exceeds `file_size` (the caller validates offset <= file_size first).
fn clamp_file_read_size(offset: u64, length: u64, file_size: u64) -> u64 {
    std::cmp::min(length, file_size.saturating_sub(offset))
}

#[cfg(test)]
mod tests {
    use super::clamp_file_read_size;

    #[test]
    fn filetime_failed_descriptor_keeps_previous_pdu() {
        use std::{fs::OpenOptions, time::{Duration, SystemTime}};

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                std::fs::remove_file(&self.0).expect("remove timestamp fixture");
            }
        }
        let root = std::env::temp_dir();
        let path = root.join(format!("clipboard-filetime-{}-{:016x}",
            std::process::id(), rand::random::<u64>()));
        let handle = OpenOptions::new().write(true).create_new(true).open(&path)
            .expect("create timestamp fixture");
        let fixture = Fixture(path);
        drop(handle);
        let metadata = std::fs::metadata(&fixture.0).unwrap();
        let good = super::LocalFile::new(&root, &fixture.0, &metadata).unwrap();
        let mut bad = super::LocalFile::new(&root, &fixture.0, &metadata).unwrap();
        bad.last_write_time = SystemTime::UNIX_EPOCH - Duration::new(11_644_473_600, 1);
        let mut files = super::ClipFiles {
            copied: Vec::new(),
            made: std::time::Instant::now(),
            file_list: vec![good, bad],
            files_pdu: b"previous complete PDU".to_vec(),
            usual_count: 2,
            left_out: Default::default(),
            readers: Default::default(),
            _give_back: Default::default(),
        };
        assert!(files.build_file_list_pdu().is_err());
        assert_eq!(files.files_pdu, b"previous complete PDU");
    }

    #[test]
    fn no_file_stays_open_and_none_spoils_another() {
        let root = std::env::temp_dir().join(format!("clipboard-open-{:016x}", rand::random::<u64>()));
        std::fs::create_dir(&root).unwrap();
        let names = ["1 text", "2 empty", "3 gone", "4 shorter", "5 text"];
        for name in names {
            std::fs::write(root.join(name), if name == "2 empty" { "" } else { "content" }).unwrap();
        }
        let paths = names.map(|name| root.join(name).to_string_lossy().into_owned());
        let mut files = super::ClipFiles::new(&paths).unwrap();
        std::fs::remove_file(root.join("3 gone")).unwrap();
        std::fs::write(root.join("4 shorter"), "con").unwrap();
        let mut read = |file_idx| {
            let request = super::FileContentsRequest::Range { stream_id: 1, file_idx, offset: 0, length: 100 };
            files.serve_file_contents(1, request).is_ok()
        };
        // Nobody asks for the content of an empty file.
        assert_eq!([0, 2, 3, 4].map(&mut read), [true, false, false, true]);
        assert!(files.file_list.iter().all(|file| file.handle.is_none()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn file_contents_reads_unsigned_offset_words_from_sparse_file() {
        use std::{fs::File, io::{Seek, SeekFrom, Write}, os::unix::fs::MetadataExt};

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                std::fs::remove_file(self.0.join("sparse.bin")).expect("remove sparse file");
                std::fs::remove_dir(&self.0).expect("remove clipboard fixture directory");
            }
        }

        let directory = std::env::temp_dir().join(format!(
            "rustdesk-clipboard-offset-{}-{:016x}", std::process::id(), rand::random::<u64>()
        ));
        std::fs::create_dir(&directory).expect("create private clipboard fixture");
        let fixture = Fixture(directory);
        let path = fixture.0.join("sparse.bin");
        let offsets = [0, (1u64 << 31) - 8, 1u64 << 31, (1u64 << 32) - 8,
            1u64 << 32, (1u64 << 32) + (1u64 << 31), (1u64 << 33) + 17];
        let mut file = File::create(&path).expect("create sparse clipboard file");
        for (index, offset) in offsets.iter().enumerate() {
            file.seek(SeekFrom::Start(*offset)).expect("seek sparse fixture");
            file.write_all(&[index as u8, 0x52, 0x44, 0xff]).expect("write sparse marker");
        }
        file.sync_all().expect("synchronize sparse fixture");
        let metadata = file.metadata().expect("inspect sparse file");
        assert!(metadata.blocks() * 512 <= 128 * 1024, "fixture must remain sparse");
        drop(file);
        let files = super::list_local_files(&[path.to_string_lossy().into_owned()])
            .expect("admit clipboard file");

        for (index, offset) in offsets.iter().enumerate() {
            let response = super::read_file_contents(&files, 71, index as i32, 0, 2,
                *offset as u32 as i32, (*offset >> 32) as u32 as i32, 4)
                .expect("unsigned offset read failed");
            assert!(matches!(response, crate::ClipboardFile::FileContentsResponse {
                msg_flags: 1, stream_id, requested_data
            } if stream_id == index as i32
                && requested_data.as_slice() == [index as u8, 0x52, 0x44, 0xff]));
        }
        for (index, low, high) in [(-1, 0, 0), (0, -1, -1),
            (0, metadata.len() as u32 as i32 + 1, (metadata.len() >> 32) as i32)] {
            assert!(super::read_file_contents(&files, 71, 90, index, 2, low, high, 4).is_err());
        }
        let response = super::read_file_contents(&files, 71, 91, 0, 2,
            metadata.len() as u32 as i32, (metadata.len() >> 32) as i32, 4);
        assert!(matches!(response, Ok(crate::ClipboardFile::FileContentsResponse {
            msg_flags: 1, stream_id: 91, requested_data
        }) if requested_data.is_empty()));
        let response = super::read_file_contents(&files, 71, 92, 0, 2, i32::MIN, 0, 4);
        assert!(matches!(response, Ok(crate::ClipboardFile::FileContentsResponse {
            msg_flags: 1, stream_id: 92, requested_data
        }) if requested_data.as_slice() == [2, 0x52, 0x44, 0xff]));
    }

    // §20: a peer FileContentsRequest with cb_requested=-1 makes length=u64::MAX; the old
    // `offset + length > file.size` wrapped, selected `length`, and over-allocated vec![0u8; length].
    #[test]
    fn clamp_file_read_size_is_overflow_safe() {
        assert_eq!(clamp_file_read_size(5, u64::MAX, 100), 95); // capped at remaining (95), NOT u64::MAX
        assert_eq!(clamp_file_read_size(0, 10, 100), 10); // normal read
        assert_eq!(clamp_file_read_size(90, 50, 100), 10); // length exceeds remaining -> clamp
        assert_eq!(clamp_file_read_size(100, 10, 100), 0); // at EOF -> 0
        assert_eq!(clamp_file_read_size(200, 10, 100), 0); // offset past EOF (saturating) -> 0
    }
}
