//! The Unix file-clipboard dispatcher shared by the viewer and the controlled side, driven with the
//! messages a hostile peer can send.

use super::ClipboardSide;
use crate::clipboard_file::{clip_2_msg, unix_file_clip};
use clipboard::{
    announce_files_to_viewers,
    platform::unix::{
        serv_files::{list_local_files, sync_files},
        FILECONTENTS_FORMAT_ID, FILEDESCRIPTOR_FORMAT_ID,
    },
    register_cliprdr_controlled, register_cliprdr_viewer, retire_file_exchange, ClipboardFile,
};
use hbb_common::{futures::FutureExt, message_proto::Message, rand};
use std::sync::Mutex;

// Announcements reach every route of a role in the process, so tests that own one take turns.
pub(crate) static ROUTES: Mutex<()> = Mutex::new(());

const CONTENT: &[u8] = b"only for the connection it was announced to";

struct Fixture(std::path::PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "file-exchange-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::write(&path, CONTENT).unwrap();
        Self(path)
    }

    fn urls(&self) -> Vec<String> {
        vec![self.0.to_string_lossy().into_owned()]
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).unwrap();
    }
}

fn list_request(requested_format_id: i32) -> ClipboardFile {
    ClipboardFile::FormatDataRequest {
        requested_format_id,
    }
}

fn read_request() -> ClipboardFile {
    ClipboardFile::FileContentsRequest {
        stream_id: 7,
        list_index: 0,
        dw_flags: 2,
        n_position_low: 0,
        n_position_high: 0,
        cb_requested: CONTENT.len() as i32,
        have_clip_data_id: false,
        clip_data_id: 0,
    }
}

fn refused_list() -> Vec<Message> {
    vec![clip_2_msg(ClipboardFile::FormatDataResponse {
        msg_flags: 2,
        format_data: vec![],
    })]
}

fn refused_read() -> Vec<Message> {
    vec![clip_2_msg(ClipboardFile::FileContentsResponse {
        msg_flags: 2,
        stream_id: 7,
        requested_data: vec![],
    })]
}

fn served_read() -> Vec<Message> {
    vec![clip_2_msg(ClipboardFile::FileContentsResponse {
        msg_flags: 1,
        stream_id: 7,
        requested_data: CONTENT.to_vec(),
    })]
}

#[test]
fn a_host_reads_only_files_announced_to_its_session() {
    let _turn = ROUTES.lock().unwrap();
    let file = Fixture::new();
    let send =
        |conn_id, clip| unix_file_clip::serve_clip_messages(ClipboardSide::Client, clip, conn_id);
    let (told, _told_receiver, _told_route) = register_cliprdr_viewer("file-exchange-told");
    assert_eq!(
        send(told, list_request(FILEDESCRIPTOR_FORMAT_ID)),
        refused_list()
    );

    announce_files_to_viewers(
        list_local_files(&file.urls()).unwrap(),
        unix_file_clip::get_format_list(),
    );
    let (later, _later_receiver, _later_route) = register_cliprdr_viewer("file-exchange-later");

    // Zero is every session that has no route of its own: file transfer, camera and terminal.
    for conn_id in [later, 0] {
        assert_eq!(
            send(conn_id, list_request(FILEDESCRIPTOR_FORMAT_ID)),
            refused_list()
        );
        assert_eq!(send(conn_id, read_request()), refused_read());
    }

    // Reading by index means nothing before the list was sent, and no other format is offered.
    assert_eq!(send(told, read_request()), refused_read());
    for format in [1, 13, FILECONTENTS_FORMAT_ID] {
        assert_eq!(send(told, list_request(format)), refused_list());
    }
    assert_ne!(
        send(told, list_request(FILEDESCRIPTOR_FORMAT_ID)),
        refused_list()
    );
    assert_eq!(send(told, read_request()), served_read());

    // The files stay announced, but the host has to ask for the list again.
    retire_file_exchange(told);
    assert_eq!(send(told, read_request()), refused_read());
    assert_ne!(
        send(told, list_request(FILEDESCRIPTOR_FORMAT_ID)),
        refused_list()
    );
    assert_eq!(send(told, read_request()), served_read());
}

/// A viewer shows it, and a host sends it to its viewer: both take it from their route.
#[test]
fn the_user_hears_once_what_a_paste_leaves_out() {
    use clipboard::ClipboardFileEgressItem;

    let _turn = ROUTES.lock().unwrap();
    let root = std::env::temp_dir().join(format!("file-exchange-left-out-{}", std::process::id()));
    std::fs::create_dir_all(root.join("folder/deeper")).unwrap();
    std::os::unix::fs::symlink("nowhere", root.join("folder/broken")).unwrap();
    let (viewer, mut receiver, _route) = register_cliprdr_viewer("file-exchange-left-out");
    let send = |clip| unix_file_clip::serve_clip_messages(ClipboardSide::Client, clip, viewer);
    let mut told = || match receiver.recv().now_or_never().flatten() {
        Some(ClipboardFileEgressItem::Message(ClipboardFile::NotifyCallback { text, .. })) => text,
        Some(ClipboardFileEgressItem::Message(ClipboardFile::FormatList { .. })) => "announced".to_owned(),
        Some(_) => panic!("something else was sent"),
        None => String::new(),
    };
    let sentence = "1 of the copied files and folders cannot be pasted: folder/broken (this link leads nowhere)";
    for has_file in [false, true] {
        if has_file { std::fs::write(root.join("folder/file"), CONTENT).unwrap(); }
        let copied = vec![root.join("folder").to_string_lossy().into_owned()];
        announce_files_to_viewers(list_local_files(&copied).unwrap(), unix_file_clip::get_format_list());
        assert_eq!(told(), "announced");
        // The other computer asks for the list after each copy. Only a paste needs the content of a file.
        send(list_request(FILEDESCRIPTOR_FORMAT_ID));
        assert_eq!(told(), if has_file { "" } else { sentence });
        send(read_request());
        assert_eq!(told(), if has_file { sentence } else { "" });
        send(read_request());
        assert_eq!(told(), "");
    }
    clipboard::tell_unreadable_copy(true, &list_local_files(&[root.join("gone").to_string_lossy().into_owned()]).err().unwrap());
    assert!(told().contains("gone"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn controlled_announcements_stay_on_the_controlled_side() {
    let _turn = ROUTES.lock().unwrap();
    let file = Fixture::new();
    let controlled = 2_000_300_001;
    let (_receiver, _route) = register_cliprdr_controlled(controlled).unwrap();
    let (viewer, _viewer_receiver, _viewer_route) = register_cliprdr_viewer("file-exchange-role");

    sync_files(&file.urls()).unwrap();
    clipboard::send_data(0, unix_file_clip::get_format_list()).unwrap();
    assert!(
        clipboard::send_data(0, unix_file_clip::get_format_list()).is_err(),
        "one copy is announced once"
    );

    let fetch = |side, conn_id| {
        unix_file_clip::serve_clip_messages(side, list_request(FILEDESCRIPTOR_FORMAT_ID), conn_id)
    };
    assert_ne!(fetch(ClipboardSide::Host, controlled), refused_list());
    assert_eq!(fetch(ClipboardSide::Client, viewer), refused_list());
}

/// Preparing the clipboard filesystem creates its mount point, with or without a FUSE device, so
/// the directory shows whether a file list got that far.
#[test]
fn only_a_requested_file_list_reaches_the_clipboard_filesystem() {
    use clipboard::platform::unix::{
        fuse::{get_exclude_paths, uninit_fuse_context},
        get_local_format,
    };

    let _turn = ROUTES.lock().unwrap();
    let mount_point = std::path::PathBuf::from(get_exclude_paths(true).as_str());
    assert!(!mount_point.exists(), "another test left {mount_point:?}");
    let (viewer, _receiver, _route) = register_cliprdr_viewer("file-exchange-requested");
    let send =
        |conn_id, clip| unix_file_clip::serve_clip_messages(ClipboardSide::Client, clip, conn_id);
    let list = ClipboardFile::FormatDataResponse {
        msg_flags: 1,
        format_data: vec![0; 4],
    };
    for conn_id in [viewer, 0] {
        assert!(send(conn_id, list.clone()).is_empty());
        assert!(!mount_point.exists());
    }

    let formats = [FILEDESCRIPTOR_FORMAT_ID, FILECONTENTS_FORMAT_ID]
        .map(|id| (id, get_local_format(id).unwrap()));
    let request = send(
        viewer,
        ClipboardFile::FormatList {
            format_list: formats.to_vec(),
        },
    );
    assert_eq!(
        request,
        vec![clip_2_msg(list_request(FILEDESCRIPTOR_FORMAT_ID))]
    );
    assert!(!mount_point.exists());
    assert!(send(viewer, list.clone()).is_empty());
    let reached = mount_point.exists();
    uninit_fuse_context(true);
    if reached {
        std::fs::remove_dir(&mount_point).unwrap();
    }
    assert!(reached, "the answer to a request is used");
    assert!(send(viewer, list).is_empty());
    assert!(!mount_point.exists(), "one request takes one answer");
}
