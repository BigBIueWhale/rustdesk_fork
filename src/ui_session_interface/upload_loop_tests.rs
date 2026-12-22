//! The real loop of a viewer sends files. The computer that receives them is here, too.

use super::*;
use crate::{client::file_trait::FileManager, viewer_pipeline_smoke_tests::ViewerPipelineUi};
use hbb_common::{
    cpace::run_responder,
    fs,
    protobuf::Message as _,
    tokio::{self, net::TcpListener, time::{timeout, Duration}},
};

const PASSWORD: &str = "upload-loop-test";
const PATIENCE: Duration = Duration::from_secs(20);

struct Received {
    /// The sizes of the files, and how many of them were confirmed and arrived to their end.
    announced: Vec<u64>,
    bytes: u64,
    ended: usize,
    done: bool,
}

/// Lets a viewer in and takes everything that it sends.
async fn receive(listener: TcpListener) -> Received {
    let prs = hbb_common::config::derive_cpace_prs(PASSWORD).unwrap();
    let (mut connection, viewer) = listener.accept().await.unwrap();
    connection.set_nodelay(true).unwrap();
    let keys = run_responder(&mut connection, &prs).await.unwrap();
    let mut stream = Stream::keyed(connection, viewer, keys);
    let login = Message::parse_from_bytes(&stream.next().await.unwrap().unwrap()).unwrap();
    assert!(matches!(login.union, Some(message::Union::LoginRequest(_))));
    let mut answer = Message::new();
    answer.mut_login_response().set_peer_info(PeerInfo {
        platform: "Linux".to_owned(),
        version: "1.4.7".to_owned(),
        features: Some(Features { file_list_pieces: true, ..Default::default() }).into(),
        ..Default::default()
    });
    stream.send(&answer).await.unwrap();

    let mut received = Received { announced: Vec::new(), bytes: 0, ended: 0, done: false };
    while !received.done {
        let Ok(Some(Ok(message))) = timeout(PATIENCE, stream.next()).await else { break };
        let Some(message::Union::FileResponse(response)) = Message::parse_from_bytes(&message).unwrap().union else {
            continue;
        };
        match response.union {
            Some(file_response::Union::Digest(digest)) => {
                received.announced.push(digest.file_size);
                let confirmation = fs::new_send_confirm(FileTransferSendConfirmRequest {
                    id: digest.id,
                    file_num: digest.file_num,
                    union: Some(file_transfer_send_confirm_request::Union::OffsetBlk(0)),
                    ..Default::default()
                });
                stream.send(&confirmation).await.unwrap();
            }
            Some(file_response::Union::Block(block)) => {
                received.bytes += block.data.len() as u64;
                received.ended += usize::from(block.data.is_empty());
            }
            Some(file_response::Union::Done(done)) => {
                received.done = true;
                stream.send(&fs::new_done(done.id, done.file_num)).await.unwrap();
            }
            _ => {}
        }
    }
    received
}

/// In a test the clock of the files stands still, so a loop that waits for it sends nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewer_sends_a_folder_without_waiting_for_a_clock() {
    const FILES: u64 = 40;
    let folder = std::env::temp_dir().join(format!("rustdesk-upload-{}", hbb_common::uuid::Uuid::new_v4()));
    std::fs::create_dir(&folder).unwrap();
    for index in 0..FILES {
        std::fs::write(folder.join(format!("{index:02}.zip")), vec![7; index as usize * 10_000]).unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let host = tokio::spawn(receive(listener));

    let session = Session::<ViewerPipelineUi>::default();
    session.lc.write().unwrap().initialize(address.to_string(), ConnType::FILE_TRANSFER, None);
    session.keep_entered_password(PASSWORD.to_owned(), false);
    let viewer = session.clone();
    assert!(tokio::task::spawn_blocking(move || viewer.start_io_thread()).await.unwrap().unwrap());
    let source = folder.to_string_lossy().into_owned();
    // The window offers files only after the host has said what it can do.
    let connects = async {
        while !session.lc.read().unwrap().takes_file_lists_in_pieces() { tokio::time::sleep(Duration::from_millis(20)).await; }
    };
    timeout(PATIENCE, connects).await.expect("the viewer has not connected");
    session.send_files(17, fs::JobType::Generic.into(), source, "/received".to_owned(), 0, true, false).unwrap();

    let received = timeout(PATIENCE * 2, host).await.unwrap().unwrap();
    tokio::task::spawn_blocking(move || session.close_and_join()).await.unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let sizes: Vec<u64> = (0..FILES).map(|index| index * 10_000).collect();
    assert_eq!((received.done, received.ended), (true, FILES as usize), "{} bytes came", received.bytes);
    assert_eq!((received.bytes, received.announced), (sizes.iter().sum(), sizes));
}
