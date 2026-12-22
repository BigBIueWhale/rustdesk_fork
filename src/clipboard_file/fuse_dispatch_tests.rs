//! Which of the two folders of pasted files an answer reaches: that of the viewer or that of the host.
use super::unix_file_clip::{get_format_list, serve_clip_messages};
use crate::clipboard::ClipboardSide;
use ::clipboard::{platform::unix::fuse, register_cliprdr_controlled, register_cliprdr_viewer, ClipboardFile};
use hbb_common::{config::APP_NAME, message_proto::{cliprdr, message}};
use std::{path::Path, process::Command};

const CASE: &str = "RUSTDESK_FUSE_DISPATCH_CASE";

#[test]
fn only_a_list_that_was_asked_for_opens_the_folder_of_its_own_side() {
    // The names of the folders hold for the whole process, so each case has one of its own.
    if let Ok(case) = std::env::var(CASE) {
        return observe(&case);
    }
    for kind in ["requested-list", "unrequested-list", "failed-list", "contents"] {
        for side in ["client", "host"] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "clipboard_file::fuse_dispatch_tests::only_a_list_that_was_asked_for_opens_the_folder_of_its_own_side"])
                .env(CASE, format!("{kind}-{side}"))
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && text.contains("1 passed"), "{kind} {side}: {text}");
        }
    }
}

fn observe(case: &str) {
    if Path::new("/dev/fuse").exists() {
        panic!("with this device the files would really be mounted");
    }
    let (kind, side) = case.rsplit_once('-').unwrap();
    let side = if side == "client" { ClipboardSide::Client } else { ClipboardSide::Host };
    *APP_NAME.write().unwrap() = format!("rustdesk-fuse-dispatch-{}", std::process::id());
    let place = fuse::get_exclude_paths(true);
    let root = Path::new(place.as_str()).parent().unwrap();
    assert!(!root.exists());

    let (conn_id, _receiver, _route) = if side == ClipboardSide::Client {
        register_cliprdr_viewer("fuse-dispatch")
    } else {
        let (receiver, route) = register_cliprdr_controlled(17).unwrap();
        (17, receiver, route)
    };
    if kind == "requested-list" || kind == "failed-list" {
        let replies = serve_clip_messages(side, get_format_list(), conn_id);
        assert!(matches!(replies.as_slice(), [reply] if matches!(reply.union.as_ref(),
            Some(message::Union::Cliprdr(clip)) if matches!(clip.union, Some(cliprdr::Union::FormatDataRequest(_))))));
    }
    let answer = match kind {
        "contents" => ClipboardFile::FileContentsResponse { msg_flags: 1, stream_id: 7, requested_data: vec![1] },
        "failed-list" => ClipboardFile::FormatDataResponse { msg_flags: 2, format_data: vec![] },
        _ => ClipboardFile::FormatDataResponse { msg_flags: 1, format_data: vec![0; 4] },
    };
    assert!(serve_clip_messages(side, answer, conn_id).is_empty());

    let folders = ["cliprdr-client", "cliprdr-server"].map(|name| root.join(name).is_dir());
    let _ = std::fs::remove_dir_all(root);
    let is_open = kind == "requested-list";
    assert_eq!(folders, [is_open && side == ClipboardSide::Client, is_open && side == ClipboardSide::Host]);
    assert!(!fuse::is_fuse_context_inited(true) && !fuse::is_fuse_context_inited(false));
}
