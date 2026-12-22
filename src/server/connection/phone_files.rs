//! Where on a controlled phone a peer may write.
//!
//! The app can write to two places: the shared storage, which file transfer is about, and its own
//! private directory. The second holds the configuration and the envelope of the key that encrypts
//! it. Somebody else who has the password could delete or replace them, and the owner could not log
//! in to an unattended phone again. While no capture runs, for example after a reboot, input is
//! withheld, and file transfer would be the only way to do that. Reading is not limited: the
//! passwords there are encrypted.

use hbb_common::{
    fs,
    message_proto::{file_action, FileAction, Message},
};
use std::path::{Component, Path};

const REFUSAL: &str = "RustDesk can write only to the shared storage of the phone.";

/// Whether `path` names something in the shared storage.
///
/// The name decides it: `..` is refused, and no symbolic link leads out of there. Android's FUSE
/// layer behind `/storage` cannot make one, and the drives below `/mnt/media_rw`, which an app with
/// access to all files reads directly, are FAT or exFAT, which have none. `/sdcard` and
/// `/mnt/sdcard` are links of the system to the storage of the current user.
fn is_shared(path: &str) -> bool {
    let names: Option<Vec<&str>> = Path::new(path)
        .components()
        .skip(1)
        .map(|part| match part {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    path.starts_with('/')
        && matches!(
            names.as_deref(),
            Some(["storage" | "sdcard", ..] | ["mnt", "media_rw" | "sdcard", ..])
        )
}

/// The answer to an action that would write outside the shared storage, or `None` if it may go on.
pub(super) fn refuse(action: &FileAction) -> Option<Message> {
    use file_action::Union::*;
    let (path, id, file_num) = match action.union.as_ref()? {
        ReadDir(_) | ReadEmptyDirs(_) | AllFiles(_) | Send(_) => return None,
        // These name a job whose path was checked when it began.
        Cancel(_) | SendConfirm(_) => return None,
        Receive(receive) => (receive.path.as_str(), receive.id, receive.file_num),
        Create(create) => (create.path.as_str(), create.id, 0),
        RemoveDir(remove) => (remove.path.as_str(), remove.id, 0),
        RemoveFile(remove) => (remove.path.as_str(), remove.id, remove.file_num),
        Rename(rename) => (rename.path.as_str(), rename.id, 0),
        // An action that this list does not know is refused.
        _ => ("", 0, 0),
    };
    (!is_shared(path)).then(|| fs::new_error(id, REFUSAL, file_num))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::message_proto::*;

    const ELSEWHERE: [&str; 20] = [
        "",
        "/",
        ".",
        "storage/emulated/0",
        "/data/data",
        "/data/data/com.carriez.flutter_hbb/app_flutter/RustDesk.toml",
        "/data/user/0/com.carriez.flutter_hbb",
        "/data/user_de/0/com.carriez.flutter_hbb",
        "/data_mirror/data_ce/null/0/com.carriez.flutter_hbb",
        "/proc/self/root/data/data/com.carriez.flutter_hbb",
        "/storage/../data/data/com.carriez.flutter_hbb",
        "/storage/emulated/0/../../../data/data/com.carriez.flutter_hbb",
        "/sdcard/../data",
        "/storage2/file",
        "/mnt",
        "/mnt/user/0/primary",
        "/mnt/pass_through/0/emulated/0",
        "/mnt/expand/11111111-2222-3333-4444-555555555555/user/0/com.carriez.flutter_hbb",
        "/mnt/media_rw/../user/0",
        "/mnt/media_rw/12AB-34CD/../../../data/data/com.carriez.flutter_hbb",
    ];

    fn action(union: file_action::Union) -> FileAction {
        FileAction {
            union: Some(union),
            ..Default::default()
        }
    }

    fn reads(path: &str) -> Vec<FileAction> {
        let path = path.to_owned();
        vec![
            action(file_action::Union::ReadDir(ReadDir {
                path: path.clone(),
                ..Default::default()
            })),
            action(file_action::Union::ReadEmptyDirs(ReadEmptyDirs {
                path: path.clone(),
                ..Default::default()
            })),
            action(file_action::Union::AllFiles(ReadAllFiles {
                path: path.clone(),
                ..Default::default()
            })),
            action(file_action::Union::Send(FileTransferSendRequest {
                path,
                ..Default::default()
            })),
        ]
    }

    fn writes(path: &str) -> Vec<FileAction> {
        let path = path.to_owned();
        vec![
            action(file_action::Union::Receive(FileTransferReceiveRequest {
                path: path.clone(),
                ..Default::default()
            })),
            action(file_action::Union::Create(FileDirCreate {
                path: path.clone(),
                ..Default::default()
            })),
            action(file_action::Union::RemoveDir(FileRemoveDir {
                path: path.clone(),
                ..Default::default()
            })),
            action(file_action::Union::RemoveFile(FileRemoveFile {
                path: path.clone(),
                ..Default::default()
            })),
            action(file_action::Union::Rename(FileRename {
                path,
                ..Default::default()
            })),
        ]
    }

    #[test]
    fn a_peer_writes_to_the_shared_storage_only_and_reads_everywhere() {
        for path in [
            "/storage/emulated/0",
            "/storage/emulated/0/",
            "/storage/emulated/0/./Download/a file",
            "/storage/12AB-34CD/DCIM/..hidden",
            "/storage/self/primary/Music",
            "/sdcard/Documents",
            "/mnt/sdcard/Documents",
            "/mnt/media_rw",
            "/mnt/media_rw/12AB-34CD/a file",
        ] {
            assert!(is_shared(path), "{path}");
            for action in reads(path).into_iter().chain(writes(path)) {
                assert!(refuse(&action).is_none(), "{action:?}");
            }
        }
        for path in ELSEWHERE {
            assert!(!is_shared(path), "{path}");
            for action in reads(path) {
                assert!(refuse(&action).is_none(), "{action:?}");
            }
            for action in writes(path) {
                assert!(refuse(&action).is_some(), "{action:?}");
            }
        }
    }

    #[test]
    fn a_refusal_names_the_job_and_admitted_jobs_go_on() {
        let refusal = refuse(&action(file_action::Union::Receive(
            FileTransferReceiveRequest {
                id: 7,
                path: "/data/data".to_owned(),
                file_num: 3,
                ..Default::default()
            },
        )))
        .unwrap();
        let Some(message::Union::FileResponse(response)) = refusal.union else {
            panic!("not a file response");
        };
        let Some(file_response::Union::Error(error)) = response.union else {
            panic!("not an error");
        };
        assert_eq!((error.id, error.file_num), (7, 3));
        assert_eq!(error.error, REFUSAL);

        for union in [
            file_action::Union::Cancel(FileTransferCancel::default()),
            file_action::Union::SendConfirm(FileTransferSendConfirmRequest::default()),
        ] {
            assert!(refuse(&action(union)).is_none());
        }
        assert!(refuse(&FileAction::default()).is_none());
    }
}
