//! Which paths of a controlled phone a peer may use.
//!
//! The app can write to the shared storage, for which the person at the phone gave it access, and to
//! its own private directory. File transfer is about the first. The second holds the configuration
//! and the envelope of the key that encrypts it: a peer that deleted or replaced them would change
//! or lose the password of the phone past every check of the settings.

use hbb_common::{
    fs,
    message_proto::{file_action, FileAction, Message},
};
use std::path::{Component, Path};

const REFUSAL: &str = "This path is not in the shared storage of the phone.";

/// Whether `path` names something in the shared storage.
///
/// The name decides it: `..` is refused, and no symbolic link leads out of there. Android's FUSE
/// layer behind `/storage` cannot make one, and the drives below `/mnt/media_rw`, which an app with
/// access to all files reads directly, are FAT or exFAT, which have none. `/sdcard` is a link of the
/// system to the storage of the current user.
pub(super) fn is_shared(path: &str) -> bool {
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
            Some(["storage" | "sdcard", ..] | ["mnt", "media_rw", ..])
        )
}

/// The answer to an action outside the shared storage, or `None` if it may go on.
pub(super) fn refuse(action: &FileAction) -> Option<Message> {
    use file_action::Union::*;
    let (path, id, file_num) = match action.union.as_ref()? {
        // These name a job whose path was checked when it began.
        Cancel(_) | SendConfirm(_) => return None,
        // No path means the start directory, but only here: elsewhere it would mean "/".
        ReadDir(read) if read.path.is_empty() => return None,
        ReadDir(read) => (read.path.as_str(), 0, 0),
        ReadEmptyDirs(read) => (read.path.as_str(), 0, 0),
        AllFiles(read) => (read.path.as_str(), read.id, -1),
        Send(send) => (send.path.as_str(), send.id, send.file_num),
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

    const PRIVATE: [&str; 19] = [
        "",
        "/",
        ".",
        "storage/emulated/0",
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

    /// Every action that names a path.
    fn actions_on(path: &str) -> Vec<FileAction> {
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
                path: path.clone(),
                ..Default::default()
            })),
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
    fn a_peer_reaches_the_shared_storage_and_nothing_else_of_a_phone() {
        for path in [
            "/storage/emulated/0",
            "/storage/emulated/0/",
            "/storage/emulated/0/./Download/a file",
            "/storage/12AB-34CD/DCIM/..hidden",
            "/storage/self/primary/Music",
            "/sdcard/Documents",
            "/mnt/media_rw",
            "/mnt/media_rw/12AB-34CD/a file",
        ] {
            assert!(is_shared(path), "{path}");
            for action in actions_on(path) {
                assert!(refuse(&action).is_none(), "{action:?}");
            }
        }
        for path in PRIVATE {
            assert!(!is_shared(path), "{path}");
            for action in actions_on(path) {
                let start = matches!(&action.union, Some(file_action::Union::ReadDir(_)));
                assert_eq!(
                    refuse(&action).is_none(),
                    start && path.is_empty(),
                    "{action:?}"
                );
            }
        }
    }

    #[test]
    fn a_refusal_names_the_job_and_admitted_jobs_go_on() {
        let refusal = refuse(&action(file_action::Union::Send(FileTransferSendRequest {
            id: 7,
            path: "/data/data".to_owned(),
            file_num: 3,
            ..Default::default()
        })))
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
