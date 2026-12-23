use hbb_common::{fs, message_proto::*};
use std::path::{Path, PathBuf};

/// The part of a file that is still arriving in `directory`.
pub(crate) fn part(directory: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().path()).find(|path| {
        let part = path.file_name().unwrap().to_str().unwrap();
        part.starts_with(&format!("{name}.")) && part.ends_with(".rustdesk.part")
    })
}

/// The other computer of a transfer: a real job that receives, without a connection of its own.
pub(crate) struct Receiver {
    job: fs::TransferJob,
    /// How many files were announced at their turn, so that the sender had to wait for each of them.
    pub digests: usize,
    pub bundles: usize,
    /// What the user is told at the end.
    pub end: Option<Result<(), String>>,
}

impl Receiver {
    pub fn new(id: i32, to: &Path) -> Self {
        let job = fs::TransferJob::new_write(id, fs::JobType::Generic, String::new(), to.to_owned(), 0, true, false, true);
        Self { job, digests: 0, bundles: 0, end: None }
    }

    /// The list of an upload comes with its beginning.
    pub async fn begin(&mut self, request: FileTransferReceiveRequest) {
        self.job.take_list(request.files, request.piece.into_option()).await.unwrap();
    }

    /// Does what a computer does with the message, and returns its answer.
    pub async fn take(&mut self, response: FileResponse) -> Option<Message> {
        let mut action = FileAction::new();
        match response.union.unwrap() {
            file_response::Union::Dir(list) =>
                self.job.take_list(list.entries, list.piece.into_option()).await.unwrap(),
            file_response::Union::Ahead(ahead) => {
                action.set_ahead_answers(self.job.look_ahead(&ahead, ahead.overwrite, ahead.resumes).await.unwrap());
            }
            file_response::Union::Bundle(bundle) => {
                self.bundles += 1;
                self.job.write_bundle(bundle).await.unwrap();
            }
            file_response::Union::Digest(digest) => {
                self.digests += 1;
                let found = self.job.inspect_receive_digest(&digest, true).await.unwrap().0;
                assert!(matches!(found, fs::DigestCheckResult::NoSuchFile));
                action.set_send_confirm(self.job.confirm_with_offset(digest.file_num, 0).await.unwrap());
            }
            file_response::Union::Block(block) => self.job.write(block).await.unwrap(),
            file_response::Union::Done(done) =>
                self.end = Some(self.job.finalize_write(done.file_num).await.map_err(|error| error.to_string())),
            other => panic!("{other:?}"),
        }
        let mut answer = Message::new();
        action.union.is_some().then(|| {
            answer.set_file_action(action);
            answer
        })
    }
}

/// A folder with files of all sizes, and what is in it.
pub(crate) fn folder_of_all_sizes(files: usize) -> (PathBuf, Vec<(String, Vec<u8>)>) {
    let folder = std::env::temp_dir().join(format!("rustdesk-sizes-{}", hbb_common::uuid::Uuid::new_v4()));
    std::fs::create_dir(&folder).unwrap();
    let contents = (0..files).map(|index| {
        let size = if index % 10 == 9 { index * 10_000 } else { index * 30 };
        let (name, content) = (format!("{index:04}.zip"), vec![index as u8; size]);
        std::fs::write(folder.join(&name), &content).unwrap();
        (name, content)
    }).collect();
    (folder, contents)
}

pub(crate) fn assert_folder(folder: &Path, contents: &[(String, Vec<u8>)]) {
    for (name, content) in contents { assert!(std::fs::read(folder.join(name)).unwrap() == *content, "{name}"); }
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), contents.len());
}
