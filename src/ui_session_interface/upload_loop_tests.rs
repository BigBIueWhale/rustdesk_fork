//! The real loop of a viewer sends files. The computer that receives them is here, too.

use super::*;
use crate::{
    client::file_trait::FileManager,
    receive_test::{assert_folder, folder_of_all_sizes, Receiver},
    viewer_pipeline_smoke_tests::ViewerPipelineUi,
};
use hbb_common::{
    cpace::run_responder,
    fs,
    protobuf::Message as _,
    tokio::{self, net::TcpListener, time::{timeout, Duration}},
};

const PASSWORD: &str = "upload-loop-test";
const PATIENCE: Duration = Duration::from_secs(20);

/// Lets a viewer in and takes everything that it sends.
async fn receive(listener: TcpListener, to: std::path::PathBuf, files_ahead: bool) -> Receiver {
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
        features: Some(Features { file_list_pieces: true, files_ahead, ..Default::default() }).into(),
        ..Default::default()
    });
    stream.send(&answer).await.unwrap();

    let mut receiver = Receiver::new(17, &to);
    while receiver.end.is_none() {
        let Ok(Some(Ok(message))) = timeout(PATIENCE, stream.next()).await else { break };
        match Message::parse_from_bytes(&message).unwrap().union {
            Some(message::Union::FileAction(FileAction { union: Some(file_action::Union::Receive(request)), .. })) =>
                receiver.begin(request).await,
            Some(message::Union::FileResponse(response)) => {
                if let Some(answer) = receiver.take(response).await { stream.send(&answer).await.unwrap(); }
            }
            _ => {}
        }
    }
    stream.send(&fs::new_done(17, 0)).await.unwrap();
    receiver
}

/// In a test the clock of the files stands still, so a loop that waits for it sends nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewer_sends_a_folder_without_waiting_for_a_clock() {
    const FILES: usize = 50;
    let (folder, contents) = folder_of_all_sizes(FILES);
    // An older host does not answer for files that are announced before their turn.
    for ahead in [true, false] {
        let to = folder.with_extension(if ahead { "ahead" } else { "to" });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let host = tokio::spawn(receive(listener, to.clone(), ahead));

        let session = Session::<ViewerPipelineUi>::default();
        session.lc.write().unwrap().initialize(address.to_string(), ConnType::FILE_TRANSFER, None);
        session.keep_entered_password(PASSWORD.to_owned(), false);
        let viewer = session.clone();
        assert!(tokio::task::spawn_blocking(move || viewer.start_io_thread()).await.unwrap().unwrap());
        // The window offers files only after the host has said what it can do.
        let connects = async {
            while !session.lc.read().unwrap().takes_file_lists_in_pieces() { tokio::time::sleep(Duration::from_millis(20)).await; }
        };
        timeout(PATIENCE, connects).await.expect("the viewer has not connected");
        let source = folder.to_string_lossy().into_owned();
        session.send_files(17, fs::JobType::Generic.into(), source, "/received".to_owned(), 0, true, false).unwrap();

        let receiver = timeout(PATIENCE * 2, host).await.unwrap().unwrap();
        tokio::task::spawn_blocking(move || session.close_and_join()).await.unwrap();
        assert_eq!(receiver.end, Some(Ok(())));
        assert_eq!((receiver.digests, receiver.bundles > 0), if ahead { (0, true) } else { (FILES, false) });
        assert_folder(&to, &contents);
        std::fs::remove_dir_all(&to).unwrap();
    }
    std::fs::remove_dir_all(&folder).unwrap();
}
