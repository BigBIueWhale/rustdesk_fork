use crate::{
    clipboard::ClipboardSide,
    clipboard_file::unix_file_clip::{get_format_list, serve_clip_messages},
};
use ::clipboard::{
    platform::unix::fuse, register_cliprdr_controlled, register_cliprdr_viewer, ClipboardFile,
};
use hbb_common::{
    config::APP_NAME,
    message_proto::{cliprdr, message},
};
use std::{fs::OpenOptions, io::Write, path::Path, process::Command};

// The mount-point names are fixed per process, so each case needs its own.
fn scenario(case: &str, test_name: &str) {
    if let Ok(child_case) = std::env::var("RD_FUSE_DISPATCH_CASE") {
        assert_eq!(child_case, case);
        observe(case);
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env("RD_FUSE_DISPATCH_CASE", case)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{case}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.matches("FUSE_DISPATCH_OBSERVATION=").count(), 1);
    for line in stdout
        .lines()
        .filter(|line| line.starts_with("FUSE_DISPATCH_OBSERVATION="))
    {
        let path = std::env::var_os("RD_FUSE_DISPATCH_OBSERVATIONS").unwrap();
        let mut record = OpenOptions::new().append(true).open(path).unwrap();
        writeln!(record, "{line}").unwrap();
    }
}

fn observe(case: &str) {
    assert!(
        !Path::new("/dev/fuse").exists(),
        "probe requires no FUSE device"
    );
    let (kind, side) = case.rsplit_once('-').unwrap();
    let side = match side {
        "client" => ClipboardSide::Client,
        "host" => ClipboardSide::Host,
        _ => panic!("unknown side"),
    };
    let app = format!("rustdesk-fuse-dispatch-{}", std::process::id());
    *APP_NAME.write().unwrap() = app.clone();
    let mount_point = fuse::get_exclude_paths(true);
    let root = Path::new(mount_point.as_str()).parent().unwrap();
    assert!(mount_point.contains(&app));
    assert!(!root.exists(), "probe namespace already exists");

    let (conn_id, _receiver, _route) = if side == ClipboardSide::Client {
        register_cliprdr_viewer("fuse-dispatch")
    } else {
        let (receiver, route) = register_cliprdr_controlled(17).unwrap();
        (17, receiver, route)
    };
    let requested = kind != "unrequested-list" && kind != "contents";
    if requested {
        let replies = serve_clip_messages(side, get_format_list(), conn_id);
        assert!(
            matches!(
                replies.as_slice(),
                [reply] if matches!(
                    reply.union.as_ref(),
                    Some(message::Union::Cliprdr(clip))
                        if matches!(clip.union, Some(cliprdr::Union::FormatDataRequest(_)))
                )
            ),
            "an announcement did not ask for its file list"
        );
    }
    assert!(!root.exists(), "nothing was answered yet");
    let answer = match kind {
        "contents" => ClipboardFile::FileContentsResponse {
            msg_flags: 1,
            stream_id: 7,
            requested_data: vec![1],
        },
        "requested-list" | "unrequested-list" => ClipboardFile::FormatDataResponse {
            msg_flags: 1,
            format_data: vec![0; 4],
        },
        "failed-list" => ClipboardFile::FormatDataResponse {
            msg_flags: 2,
            format_data: vec![],
        },
        _ => panic!("unknown case"),
    };
    assert!(serve_clip_messages(side, answer, conn_id).is_empty());

    let client = root.join("cliprdr-client").is_dir();
    let host = root.join("cliprdr-server").is_dir();
    if kind == "requested-list" {
        assert_eq!(
            (client, host),
            (side == ClipboardSide::Client, side == ClipboardSide::Host),
            "wrong side"
        );
    } else {
        assert!(!root.exists(), "{case} created a FUSE namespace");
    }
    assert!(!fuse::is_fuse_context_inited(true));
    assert!(!fuse::is_fuse_context_inited(false));
    for name in ["cliprdr-client", "cliprdr-server"] {
        let path = root.join(name);
        if path.exists() {
            std::fs::remove_dir(path).unwrap();
        }
    }
    if root.exists() {
        std::fs::remove_dir(root).unwrap();
    }
    println!("FUSE_DISPATCH_OBSERVATION=case={case} client_dir={client} host_dir={host} context=absent cleanup=removed");
}

fn scenarios(cases: [&str; 2], test_name: &str) {
    if let Ok(case) = std::env::var("RD_FUSE_DISPATCH_CASE") {
        assert!(cases.contains(&case.as_str()));
        observe(&case);
        return;
    }
    for case in cases {
        scenario(case, test_name);
    }
}

#[test]
fn content_reply_preserves_absent_contexts() {
    scenarios(
        ["contents-client", "contents-host"],
        "dispatch_tests::content_reply_preserves_absent_contexts",
    );
}

#[test]
fn host_format_reply_selects_host_context() {
    scenario(
        "requested-list-host",
        "dispatch_tests::host_format_reply_selects_host_context",
    );
}

#[test]
fn client_format_reply_selects_client_context() {
    scenario(
        "requested-list-client",
        "dispatch_tests::client_format_reply_selects_client_context",
    );
}

#[test]
fn failed_format_reply_preserves_absent_contexts() {
    scenarios(
        ["failed-list-client", "failed-list-host"],
        "dispatch_tests::failed_format_reply_preserves_absent_contexts",
    );
}

#[test]
fn unrequested_format_reply_preserves_absent_contexts() {
    scenarios(
        ["unrequested-list-client", "unrequested-list-host"],
        "dispatch_tests::unrequested_format_reply_preserves_absent_contexts",
    );
}
