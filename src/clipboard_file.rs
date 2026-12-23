use clipboard::{ClipboardFile, RESPONSE_FAIL};
use hbb_common::{log, message_proto::*};

pub(crate) const MAX_NATIVE_CLIPRDR_FORMATS: usize = 32;
pub(crate) const MAX_NATIVE_CLIPRDR_FORMAT_NAME_BYTES: usize = 256;
#[cfg(target_os = "windows")]
const MAX_FILE_LIST_BYTES: usize = clipboard::MAX_NATIVE_FILE_LIST_BYTES;
/// All that a peer can send.
#[cfg(not(target_os = "windows"))]
const MAX_FILE_LIST_BYTES: usize = usize::MAX;
pub(crate) const MAX_NATIVE_CLIPRDR_FILE_CONTENTS_BYTES: usize = clipboard::MAX_FILE_CONTENTS_BYTES;

pub(crate) fn cliprdr_format_list_within_native_limit(formats: &[CliprdrFormat]) -> bool {
    formats.len() <= MAX_NATIVE_CLIPRDR_FORMATS
        && formats
            .iter()
            .all(|f| f.format.len() <= MAX_NATIVE_CLIPRDR_FORMAT_NAME_BYTES)
}

#[inline]
fn cliprdr_payload_within_native_limit(label: &str, len: usize, max: usize) -> bool {
    if len > max {
        log::warn!("dropping oversized CLIPRDR {label} before native handoff: {len} > {max}");
        return false;
    }
    true
}

#[inline]
pub(crate) fn cliprdr_file_request_within_native_limit(cb_requested: i32) -> bool {
    cb_requested >= 0 && (cb_requested as usize) <= MAX_NATIVE_CLIPRDR_FILE_CONTENTS_BYTES
}

/// Ends the wait of a peer whose request this computer will not serve.
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
pub(crate) fn refusal_msg(clip: &ClipboardFile) -> Option<Message> {
    clip.refusal().map(clip_2_msg)
}

pub fn clip_2_msg(clip: ClipboardFile) -> Message {
    match clip {
        ClipboardFile::NotifyCallback {
            r#type,
            title,
            text,
        } => Message {
            union: Some(message::Union::MessageBox(MessageBox {
                msgtype: r#type,
                title,
                text,
                link: "".to_string(),
                ..Default::default()
            })),
            ..Default::default()
        },
        ClipboardFile::MonitorReady => Message {
            union: Some(message::Union::Cliprdr(Cliprdr {
                union: Some(cliprdr::Union::Ready(CliprdrMonitorReady {
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        },
        ClipboardFile::FormatList { format_list } => {
            let mut formats: Vec<CliprdrFormat> = Vec::new();
            for v in format_list.iter() {
                formats.push(CliprdrFormat {
                    id: v.0,
                    format: v.1.clone(),
                    ..Default::default()
                });
            }
            Message {
                union: Some(message::Union::Cliprdr(Cliprdr {
                    union: Some(cliprdr::Union::FormatList(CliprdrServerFormatList {
                        formats,
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            }
        }
        ClipboardFile::FormatListResponse { msg_flags } => Message {
            union: Some(message::Union::Cliprdr(Cliprdr {
                union: Some(cliprdr::Union::FormatListResponse(
                    CliprdrServerFormatListResponse {
                        msg_flags,
                        ..Default::default()
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        },
        ClipboardFile::FormatDataRequest {
            requested_format_id,
        } => Message {
            union: Some(message::Union::Cliprdr(Cliprdr {
                union: Some(cliprdr::Union::FormatDataRequest(
                    CliprdrServerFormatDataRequest {
                        requested_format_id,
                        ..Default::default()
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        },
        ClipboardFile::FormatDataResponse {
            msg_flags,
            format_data,
        } => Message {
            union: Some(message::Union::Cliprdr(Cliprdr {
                union: Some(cliprdr::Union::FormatDataResponse(
                    CliprdrServerFormatDataResponse {
                        msg_flags,
                        format_data: format_data.into(),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        },
        ClipboardFile::FileContentsRequest {
            stream_id,
            list_index,
            dw_flags,
            n_position_low,
            n_position_high,
            cb_requested,
            have_clip_data_id,
            clip_data_id,
        } => Message {
            union: Some(message::Union::Cliprdr(Cliprdr {
                union: Some(cliprdr::Union::FileContentsRequest(
                    CliprdrFileContentsRequest {
                        stream_id,
                        list_index,
                        dw_flags,
                        n_position_low,
                        n_position_high,
                        cb_requested,
                        have_clip_data_id,
                        clip_data_id,
                        ..Default::default()
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        },
        ClipboardFile::FileContentsResponse {
            msg_flags,
            stream_id,
            requested_data,
        } => Message {
            union: Some(message::Union::Cliprdr(Cliprdr {
                union: Some(cliprdr::Union::FileContentsResponse(
                    CliprdrFileContentsResponse {
                        msg_flags,
                        stream_id,
                        requested_data: requested_data.into(),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        },
        ClipboardFile::TryEmpty => Message {
            union: Some(message::Union::Cliprdr(Cliprdr {
                union: Some(cliprdr::Union::TryEmpty(CliprdrTryEmpty {
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        },
        ClipboardFile::Files { files } => {
            let files = files
                .iter()
                .filter_map(|(f, s)| {
                    if *s == 0 {
                        if let Ok(meta) = std::fs::metadata(f) {
                            Some(CliprdrFile {
                                name: f.to_owned(),
                                size: meta.len(),
                                ..Default::default()
                            })
                        } else {
                            None
                        }
                    } else {
                        Some(CliprdrFile {
                            name: f.to_owned(),
                            size: *s,
                            ..Default::default()
                        })
                    }
                })
                .collect::<Vec<_>>();
            Message {
                union: Some(message::Union::Cliprdr(Cliprdr {
                    union: Some(cliprdr::Union::Files(CliprdrFiles {
                        files,
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            }
        }
    }
}

/// What a peer sent about files. In place of a message that is not handled comes the answer to it, if the peer waits
/// for one.
pub fn msg_2_clip(msg: Cliprdr) -> Result<ClipboardFile, Option<Message>> {
    let clip = match msg.union {
        Some(cliprdr::Union::Ready(_)) => ClipboardFile::MonitorReady,
        Some(cliprdr::Union::FormatList(data)) => {
            if !cliprdr_format_list_within_native_limit(&data.formats) {
                log::warn!("dropping oversized CLIPRDR format list before native handoff");
                return Err(None);
            }
            let mut format_list: Vec<(i32, String)> = Vec::new();
            for v in data.formats.iter() {
                format_list.push((v.id, v.format.clone()));
            }
            ClipboardFile::FormatList { format_list }
        }
        Some(cliprdr::Union::FormatListResponse(data)) => ClipboardFile::FormatListResponse {
            msg_flags: data.msg_flags,
        },
        Some(cliprdr::Union::FormatDataRequest(data)) => ClipboardFile::FormatDataRequest {
            requested_format_id: data.requested_format_id,
        },
        Some(cliprdr::Union::FormatDataResponse(data)) => {
            if data.format_data.len() > MAX_FILE_LIST_BYTES {
                log::error!("too many files to paste: their list has {} bytes", data.format_data.len());
                // The paste waits for an answer.
                return Ok(ClipboardFile::FormatDataResponse {
                    msg_flags: RESPONSE_FAIL,
                    format_data: vec![],
                });
            }
            ClipboardFile::FormatDataResponse {
                msg_flags: data.msg_flags,
                format_data: data.format_data.into(),
            }
        }
        Some(cliprdr::Union::FileContentsRequest(data)) => {
            let request = ClipboardFile::FileContentsRequest {
                stream_id: data.stream_id,
                list_index: data.list_index,
                dw_flags: data.dw_flags,
                n_position_low: data.n_position_low,
                n_position_high: data.n_position_high,
                cb_requested: data.cb_requested,
                have_clip_data_id: data.have_clip_data_id,
                clip_data_id: data.clip_data_id,
            };
            if !cliprdr_file_request_within_native_limit(data.cb_requested) {
                log::warn!(
                    "refusing oversized CLIPRDR file-content request before local file read: {} > {}",
                    data.cb_requested,
                    MAX_NATIVE_CLIPRDR_FILE_CONTENTS_BYTES
                );
                return Err(request.refusal().map(clip_2_msg));
            }
            request
        }
        Some(cliprdr::Union::FileContentsResponse(data)) => {
            if !cliprdr_payload_within_native_limit(
                "file contents",
                data.requested_data.len(),
                MAX_NATIVE_CLIPRDR_FILE_CONTENTS_BYTES,
            ) {
                // The paste waits for an answer.
                return Ok(ClipboardFile::FileContentsResponse {
                    msg_flags: RESPONSE_FAIL,
                    stream_id: data.stream_id,
                    requested_data: vec![],
                });
            }
            ClipboardFile::FileContentsResponse {
                msg_flags: data.msg_flags,
                stream_id: data.stream_id,
                requested_data: data.requested_data.into(),
            }
        }
        Some(cliprdr::Union::TryEmpty(_)) => ClipboardFile::TryEmpty,
        _ => return Err(None),
    };
    Ok(clip)
}

#[cfg(test)]
mod tests {
    use super::{
        cliprdr_file_request_within_native_limit, cliprdr_format_list_within_native_limit,
        MAX_NATIVE_CLIPRDR_FILE_CONTENTS_BYTES, MAX_NATIVE_CLIPRDR_FORMATS,
        MAX_NATIVE_CLIPRDR_FORMAT_NAME_BYTES,
    };
    use super::*;

    #[test]
    fn cliprdr_format_list_limit_is_bounded() {
        let formats = (0..MAX_NATIVE_CLIPRDR_FORMATS)
            .map(|id| CliprdrFormat {
                id: id as i32,
                format: "fmt".to_string(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        assert!(cliprdr_format_list_within_native_limit(&formats));

        let mut too_many = formats;
        too_many.push(CliprdrFormat {
            id: 999,
            format: "fmt".to_string(),
            ..Default::default()
        });
        assert!(!cliprdr_format_list_within_native_limit(&too_many));
    }

    #[test]
    fn cliprdr_format_name_limit_is_bounded() {
        let ok = [CliprdrFormat {
            id: 1,
            format: "x".repeat(MAX_NATIVE_CLIPRDR_FORMAT_NAME_BYTES),
            ..Default::default()
        }];
        assert!(cliprdr_format_list_within_native_limit(&ok));

        let too_long = [CliprdrFormat {
            id: 1,
            format: "x".repeat(MAX_NATIVE_CLIPRDR_FORMAT_NAME_BYTES + 1),
            ..Default::default()
        }];
        assert!(!cliprdr_format_list_within_native_limit(&too_long));
    }

    #[test]
    fn a_paste_does_not_wait_for_what_is_too_large() {
        let sent = |clip| {
            let Some(message::Union::Cliprdr(clip)) = clip_2_msg(clip).union else { panic!() };
            msg_2_clip(clip)
        };
        let request = |cb_requested| ClipboardFile::FileContentsRequest {
            stream_id: 5, list_index: 0, dw_flags: 2, n_position_low: 0, n_position_high: 0, cb_requested,
            have_clip_data_id: false, clip_data_id: 0,
        };
        let refused = |stream_id| clip_2_msg(ClipboardFile::FileContentsResponse {
            msg_flags: RESPONSE_FAIL, stream_id, requested_data: vec![],
        });
        let limit = MAX_NATIVE_CLIPRDR_FILE_CONTENTS_BYTES;
        assert!(sent(request(limit as i32)).is_ok());
        for bytes in [limit as i32 + 1, i32::MAX, -1] {
            assert_eq!(sent(request(bytes)).err(), Some(Some(refused(5))), "{bytes}");
        }
        for (length, flags) in [(limit, 1), (limit + 1, RESPONSE_FAIL)] {
            let answer = ClipboardFile::FileContentsResponse {
                msg_flags: 1, stream_id: 5, requested_data: vec![7; length] };
            let Ok(ClipboardFile::FileContentsResponse { msg_flags, stream_id, requested_data }) = sent(answer)
                else { panic!() };
            assert_eq!((msg_flags, stream_id, requested_data.len()), (flags, 5, if flags == 1 { length } else { 0 }));
        }
        // Nobody waits for an answer to a list of formats.
        let formats = ClipboardFile::FormatList { format_list: vec![(1, "a".to_owned()); 100] };
        assert_eq!(sent(formats).err(), Some(None));
    }

    #[test]
    fn cliprdr_file_content_request_limit_is_bounded() {
        assert!(cliprdr_file_request_within_native_limit(
            MAX_NATIVE_CLIPRDR_FILE_CONTENTS_BYTES as i32
        ));
        assert!(!cliprdr_file_request_within_native_limit(-1));
        assert!(!cliprdr_file_request_within_native_limit(
            MAX_NATIVE_CLIPRDR_FILE_CONTENTS_BYTES as i32 + 1
        ));
    }
}

#[cfg(all(test, target_os = "linux", feature = "unix-file-copy-paste"))]
mod fuse_dispatch_tests;

#[cfg(feature = "unix-file-copy-paste")]
pub mod unix_file_clip {
    use super::*;
    #[cfg(target_os = "linux")]
    use crate::clipboard::update_clipboard_files;
    use crate::clipboard::{try_empty_clipboard_files, ClipboardSide};
    #[cfg(target_os = "linux")]
    use clipboard::platform::unix::fuse;
    use clipboard::platform::unix::{
        get_local_format, serv_files, FILECONTENTS_FORMAT_ID, FILECONTENTS_FORMAT_NAME,
        FILEDESCRIPTORW_FORMAT_NAME, FILEDESCRIPTOR_FORMAT_ID,
    };
    use hbb_common::log;
    #[cfg(target_os = "linux")]
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    lazy_static::lazy_static! {
        static ref CLIPBOARD_CTX: Arc<Mutex<Option<crate::clipboard::ClipboardContext>>> = Arc::new(Mutex::new(None));
    }

    pub fn get_format_list() -> ClipboardFile {
        let fd_format_name = get_local_format(FILEDESCRIPTOR_FORMAT_ID)
            .unwrap_or(FILEDESCRIPTORW_FORMAT_NAME.to_string());
        let fc_format_name = get_local_format(FILECONTENTS_FORMAT_ID)
            .unwrap_or(FILECONTENTS_FORMAT_NAME.to_string());
        ClipboardFile::FormatList {
            format_list: vec![
                (FILEDESCRIPTOR_FORMAT_ID, fd_format_name),
                (FILECONTENTS_FORMAT_ID, fc_format_name),
                clipboard::long_paths_format(),
            ],
        }
    }

    fn tell_left_out(conn_id: i32, files: &serv_files::SharedFileList, is_list_request: bool) {
        let left_out = files.lock().take_left_out(conn_id, is_list_request);
        if let Some(left_out) = left_out {
            log::warn!("{left_out}");
            hbb_common::allow_err!(clipboard::send_data(conn_id, left_out.notice()));
        }
    }

    fn list_of(conn_id: i32, files: &serv_files::SharedFileList, requested_format_id: i32) -> ClipboardFile {
        let takes_long_paths = requested_format_id == clipboard::long_paths_format().0;
        let format_data = files.lock().file_list_pdu(conn_id, takes_long_paths);
        tell_left_out(conn_id, files, true);
        ClipboardFile::FormatDataResponse { msg_flags: 1, format_data }
    }

    pub fn serve_clip_messages(
        side: ClipboardSide,
        clip: ClipboardFile,
        conn_id: i32,
    ) -> Vec<Message> {
        log::debug!("got clipfile from client peer");
        if let Err(error) = clipboard::admit_peer_message(conn_id, &clip) {
            log::debug!("refused a clipboard file message from conn {conn_id}: {error}");
            return refusal_msg(&clip).into_iter().collect();
        }
        match clip {
            ClipboardFile::MonitorReady => {
                log::debug!("client is ready for clipboard");
            }
            ClipboardFile::FormatList { format_list } => {
                if !format_list
                    .iter()
                    .find(|(_, name)| name == FILECONTENTS_FORMAT_NAME)
                    .map(|(id, _)| *id)
                    .is_some()
                {
                    log::error!("no file contents format found");
                    return vec![];
                };
                let Some(file_descriptor_id) = clipboard::best_list_format_id(&format_list) else {
                    log::error!("no file descriptor format found");
                    return vec![];
                };
                // sync file system from peer
                let data = ClipboardFile::FormatDataRequest {
                    requested_format_id: file_descriptor_id,
                };
                #[cfg(target_os = "linux")]
                if let Err(error) = clipboard::record_direct_request(conn_id, &data) {
                    log::debug!("clipboard route of conn {conn_id} retired: {error}");
                    return vec![];
                }
                return vec![clip_2_msg(data)];
            }
            ClipboardFile::FormatListResponse {
                msg_flags: _msg_flags,
            } => {}
            ClipboardFile::FormatDataRequest {
                requested_format_id,
            } => {
                log::debug!("requested format id: {}", requested_format_id);
                if clipboard::announced_files_are_old(conn_id) {
                    // The session goes on, however long a slow drive takes.
                    std::thread::spawn(move || {
                        let files = clipboard::renew_announced_files(conn_id);
                        let answer = files.map(|files| list_of(conn_id, &files, requested_format_id)).or_else(|| clip.refusal());
                        if let Some(answer) = answer { hbb_common::allow_err!(clipboard::send_data(conn_id, answer)); }
                    });
                    return vec![];
                }
                let Some(files) = clipboard::serve_announced_files(conn_id) else {
                    return refusal_msg(&clip).into_iter().collect();
                };
                return vec![clip_2_msg(list_of(conn_id, &files, requested_format_id))];
            }
            #[cfg(target_os = "linux")]
            ClipboardFile::FormatDataResponse {
                msg_flags,
                format_data,
            } => {
                log::debug!("format data response: msg_flags: {}", msg_flags);

                if msg_flags != 0x1 {
                    return vec![];
                }

                log::debug!("parsing file descriptors");
                let is_client = side == ClipboardSide::Client;
                let files = fuse::init_fuse_context(is_client).and_then(|()| {
                    fuse::format_data_response_to_urls(is_client, format_data, conn_id)
                });
                // Every copy asks for its list, pasted or not, so the user hears of a fault once.
                static TOLD: AtomicBool = AtomicBool::new(false);
                match files {
                    Ok(files) => {
                        TOLD.store(false, Ordering::Relaxed);
                        update_clipboard_files(files, side);
                    }
                    Err(error) => {
                        log::error!("the copied files cannot be pasted here: {error}");
                        if !TOLD.swap(true, Ordering::Relaxed) {
                            // The viewer shows it, whichever side this is.
                            let notice = ClipboardFile::NotifyCallback {
                                r#type: "nook-nocancel-hasclose".to_owned(),
                                title: "Clipboard".to_owned(),
                                text: format!("The copied files cannot be pasted: {error}"),
                            };
                            hbb_common::allow_err!(clipboard::send_data(conn_id, notice));
                        }
                    }
                }
            }
            ClipboardFile::FileContentsRequest {
                stream_id,
                list_index,
                dw_flags,
                n_position_low,
                n_position_high,
                cb_requested,
                ..
            } => {
                log::debug!("file contents request: stream_id: {}, list_index: {}, dw_flags: {}, n_position_low: {}, n_position_high: {}, cb_requested: {}", stream_id, list_index, dw_flags, n_position_low, n_position_high, cb_requested);
                let Some(files) = clipboard::served_files(conn_id) else {
                    return refusal_msg(&clip).into_iter().collect();
                };
                tell_left_out(conn_id, &files, false);
                return match serv_files::read_file_contents(
                    &files,
                    conn_id,
                    stream_id,
                    list_index,
                    dw_flags,
                    n_position_low,
                    n_position_high,
                    cb_requested,
                ) {
                    Ok(data) => vec![clip_2_msg(data)],
                    Err(e) => {
                        log::error!("failed to read file contents: {:?}", e);
                        refusal_msg(&clip).into_iter().collect()
                    }
                };
            }
            #[cfg(target_os = "linux")]
            ClipboardFile::FileContentsResponse {
                msg_flags,
                stream_id,
                ..
            } => {
                log::debug!(
                    "file contents response: msg_flags: {}, stream_id: {}",
                    msg_flags,
                    stream_id,
                );
                hbb_common::allow_err!(fuse::handle_file_content_response(
                    side == ClipboardSide::Client,
                    conn_id,
                    clip
                ));
            }
            ClipboardFile::NotifyCallback {
                r#type,
                title,
                text,
            } => {
                // unreachable, but still log it
                log::debug!(
                    "notify callback: type: {}, title: {}, text: {}",
                    r#type,
                    title,
                    text
                );
            }
            ClipboardFile::TryEmpty => {
                try_empty_clipboard_files(side, conn_id);
            }
            _ => {
                log::error!("unsupported clipboard file type");
            }
        }
        vec![]
    }
}
