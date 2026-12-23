use super::*;
use crate::ipc;
use hbb_common::{
    cpace::{run_initiator, run_responder},
    libc,
    tokio::net::{TcpListener, TcpStream},
};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::MetadataExt,
};

type TestRemote = Remote<crate::viewer_pipeline_smoke_tests::ViewerPipelineUi>;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "viewer-resume-{}-{nonce}", std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn sparse(&self, name: &str, length: u64) -> std::fs::File {
        let file = std::fs::File::create(self.0.join(name)).unwrap();
        file.set_len(length).unwrap();
        assert!(file.metadata().unwrap().blocks() * 512 <= 128 * 1024);
        file
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

/// What a host of the present version says of itself.
fn present_features() -> Features {
    Features { file_list_pieces: true, files_ahead: true, ..Default::default() }
}

fn remote() -> TestRemote {
    let handler = Session::<crate::viewer_pipeline_smoke_tests::ViewerPipelineUi>::default();
    {
        let mut config = handler.lc.write().unwrap();
        config.conn_type = ConnType::FILE_TRANSFER;
        config.version = hbb_common::get_version_number("1.4.7");
        config.features = Some(present_features());
    }
    let (sender, receiver) = client::viewer_command_channel();
    let (_, refresh) = viewer_video_refresh_channel();
    let mut remote = Remote::new(handler, receiver, sender, refresh);
    remote.is_connected = true;
    static SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let session = SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    remote.transfer_list = TransferList::claim(format!("resume-test-{session}"), session);
    remote
}

async fn keyed_pair() -> (Stream, Stream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(address), listener.accept());
    let mut viewer = Stream::from(client.unwrap(), address);
    let (mut peer, _) = accepted.unwrap();
    let (initiator, responder) = tokio::join!(
        run_initiator(viewer.as_framed_tcp_mut().unwrap(), "viewer-resume-test"),
        run_responder(&mut peer, "viewer-resume-test")
    );
    viewer.set_session_keys(initiator.unwrap());
    (viewer, Stream::keyed(peer, address, responder.unwrap()))
}

async fn digest(remote: &mut TestRemote, viewer: &mut Stream, peer: &mut Stream,
                value: FileTransferDigest) -> bool {
    let mut response = FileResponse::new();
    response.set_digest(value);
    let mut message = Message::new();
    message.set_file_response(response);
    peer.send(&message).await.unwrap();
    peer.flush_writer().await.unwrap();
    let bytes = viewer.next_timeout(2000).await.unwrap().unwrap();
    remote.handle_msg_from_peer(&bytes, std::time::Instant::now(), viewer, None).await
}

fn assert_resume_confirmation(confirm: &FileTransferSendConfirmRequest, id: i32, expected: u64) {
    assert_eq!((confirm.id, confirm.file_num), (id, 0));
    let forwarded = ipc::CmFileConfirmation::try_from(confirm.union.as_ref().unwrap()).unwrap();
    let forwarded: ipc::CmFileConfirmation =
        serde_json::from_slice(&serde_json::to_vec(&forwarded).unwrap()).unwrap();
    assert_eq!(Some(forwarded.into()), confirm.union);
    let Some(file_transfer_send_confirm_request::Union::Resume(resume)) = &confirm.union else {
        panic!("missing content-bound resume action");
    };
    assert_eq!(u64::from(resume.offset), expected);
    assert_eq!(resume.prefix_sha256.len(), 32);
}

async fn no_confirmation(viewer: &mut Stream, peer: &mut Stream) {
    // A later message on the same ordered writer makes any preceding confirmation observable.
    let mut barrier = Message::new();
    barrier.set_test_delay(TestDelay { time: 371, ..Default::default() });
    viewer.send(&barrier).await.unwrap();
    viewer.flush_writer().await.unwrap();
    let bytes = peer.next_timeout(2000).await.unwrap().unwrap();
    assert_eq!(Message::parse_from_bytes(&bytes).unwrap(), barrier);
}

fn sender(fixture: &Fixture) -> fs::TransferJob {
    let mut job = fs::TransferJob::new_read(371, fs::JobType::Generic,
        "remote".to_owned(), fixture.0.join("source"), 0, false, false, true).unwrap();
    job.is_resume = true;
    job
}

fn receiver(fixture: &Fixture, size: u64) -> fs::TransferJob {
    let mut job = fs::TransferJob::new_write(371, fs::JobType::Generic,
        "remote".to_owned(), fixture.0.clone(), 0, false, true, true);
    let files = vec![FileEntry { name: "incoming".to_owned(), size, entry_type: FileType::File.into(), ..Default::default() }];
    let taken = job.take_list(files, Some(FileListPiece::default()));
    hbb_common::futures::executor::block_on(taken).unwrap();
    job.is_resume = true;
    job
}

/// What a killed receiver leaves: a part of `offset` zero bytes.
async fn stage_partial(fixture: &Fixture, offset: u64, size: u64) -> PathBuf {
    let mut job = receiver(fixture, size);
    job.inspect_receive_digest(&FileTransferDigest { id: 371, file_num: 0, file_size: size,
        last_modified: 19, ..Default::default() }, false).await.unwrap();
    job.confirm_with_offset(0, 0).await.unwrap();
    job.write(FileTransferBlock { id: 371, file_num: 0, data: vec![0].into(),
        ..Default::default() }).await.unwrap();
    drop(job);
    let path = crate::receive_test::part(&fixture.0, "incoming").unwrap();
    let part = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    part.set_len(offset).unwrap();
    assert!(part.metadata().unwrap().blocks() * 512 <= 128 * 1024);
    path
}

#[tokio::test]
async fn upload_refuses_unrepresentable_resume_before_wire_confirmation() {
    for offset in [1u64 << 32, (1u64 << 32) + 2, 1u64 << 33, u64::MAX] {
        let fixture = Fixture::new();
        std::fs::write(fixture.0.join("source"), b"partial").unwrap();
        let mut remote = remote();
        let mut job = sender(&fixture);
        job.init_data_stream_for_cm().await.unwrap();
        remote.read_jobs.push(job);
        let (mut viewer, mut peer) = keyed_pair().await;
        assert!(!digest(&mut remote, &mut viewer, &mut peer, FileTransferDigest {
            id: 371, file_num: 0, is_upload: true, is_identical: true,
            transferred_size: offset, ..Default::default()
        }).await);
        let (context, error) = remote.file_flow_failure.as_ref().unwrap();
        assert_eq!((context.job_id, context.file_num), (Some(371), 0));
        assert!(matches!(error, FileFlowFailure::Fault(error) if error.contains("exceeds the protocol limit")));
        assert_eq!(remote.read_jobs.len(), 1);
        assert!(!remote.file_confirmation_pending(371));
        let job = &remote.read_jobs[0];
        assert_eq!((job.id(), job.file_num(), job.transferred(), job.finished_size()), (371, 0, 0, 0));
        assert!(!job.file_confirmed());
        assert_eq!(remote.transfer_checkpoint().unwrap().unwrap().read_jobs,
            vec![serde_json::to_string(&job.gen_meta()).unwrap()]);
        assert!(remote.file_writes.is_empty());
        assert_eq!(std::fs::read(fixture.0.join("source")).unwrap(), b"partial");
        no_confirmation(&mut viewer, &mut peer).await;
        remote.audio_thread.stop().await;
    }
}

#[tokio::test]
async fn a_lost_connection_is_no_fault_and_only_file_sessions_save_transfers() {
    let fixture = Fixture::new();
    std::fs::write(fixture.0.join("source"), b"partial").unwrap();
    let mut remote = remote();
    remote.read_jobs.push(sender(&fixture));
    // The connection takes nothing for longer than it may, or its writer ends.
    for silent in [true, false] {
        let mut writes = ViewerFileWriteTracker::with_limits(ViewerFileWriteLimits {
            timeout: Duration::from_millis(20), ..VIEWER_FILE_WRITE_LIMITS });
        let (sent, receipt) = tokio::sync::oneshot::channel();
        let sent = silent.then_some(sent);
        let reservation = writes.reserve(ViewerFileWriteContext::control(Some(371), 0, "test"), 1).unwrap();
        writes.attach(reservation, receipt).unwrap();
        let lost = writes.next().await.unwrap().result.unwrap_err();
        assert!(matches!(lost, FileFlowFailure::ConnectionLost(_)), "{lost:?}");
        drop(sent);
        assert!(!remote.record_file_flow_failure(ViewerFileWriteContext::control(None, -1, "test"), lost));
    }
    remote.finish_file_flow();
    assert_eq!(remote.transfer_checkpoint().unwrap().unwrap().read_jobs.len(), 1);
    assert!(remote.handler.ui_handler.connects_again());
    // The end of a desktop session to the same computer must not replace them.
    remote.transfer_list = None;
    assert!(remote.transfer_checkpoint().unwrap().is_none());
    remote.audio_thread.stop().await;
}

#[test]
fn one_window_has_the_list_of_the_transfers() {
    let claim = |session| TransferList::claim("owned".to_owned(), session);
    let first = claim(1).unwrap();
    assert!(claim(2).is_none() && first.is_current());
    // The same window has connected again, and its last connection ends only now.
    let again = claim(1).unwrap();
    assert!(!first.is_current());
    drop(first);
    assert!(again.is_current() && claim(2).is_none());
    drop(again);
    assert!(claim(2).is_some());
}

#[tokio::test]
async fn a_cancelled_transfer_does_not_come_back() {
    let fixture = Fixture::new();
    for name in ["source", "other"] { std::fs::write(fixture.0.join(name), b"partial").unwrap(); }
    let peer = format!("cancel-test-{}", fixture.0.file_name().unwrap().to_str().unwrap());
    let mut remote = remote();
    remote.handler.lc.write().unwrap().id = peer.clone();
    let saved = || {
        let transfer = hbb_common::config::PeerConfig::load(&peer).unwrap().transfer;
        (transfer.read_jobs.len(), transfer.write_jobs.len())
    };
    let mut other = fs::TransferJob::new_read(372, fs::JobType::Generic, "remote".to_owned(), fixture.0.join("other"), 0,
        false, false, true).unwrap();
    other.is_resume = true;
    remote.read_jobs.extend([sender(&fixture), other]);
    remote.write_jobs.push(receiver(&fixture, 7));
    remote.write_jobs[0].id = 373;
    // The list is there as long as the jobs run, not only at the end.
    remote.save_transfers();
    assert_eq!(saved(), (2, 1));
    let (mut viewer, mut wire) = keyed_pair().await;
    assert!(remote.handle_msg_from_ui(Data::CancelJob(371), &mut viewer).await);
    assert_eq!((saved(), actions_before_barrier(&mut viewer, &mut wire).await.len()), ((1, 1), 1));
    // Without a connection, too.
    client::FileManager::cancel_job(&remote.handler, 373).unwrap();
    assert_eq!(saved(), (1, 0));
    // And if a connection takes the message that is about to end. It saves its jobs once more then.
    *remote.handler.sender.write().unwrap() = Some(remote.sender.clone());
    client::FileManager::cancel_job(&remote.handler, 372).unwrap();
    assert_eq!(saved(), (0, 0));
    assert_eq!(remote.read_jobs.len(), 1);
    remote.save_transfers();
    assert_eq!(saved(), (0, 0));
    remote.audio_thread.stop().await;
    hbb_common::config::PeerConfig::remove(&peer).unwrap();
}

#[tokio::test]
async fn the_end_of_one_of_many_transfers_is_saved_soon() {
    let fixture = Fixture::new();
    std::fs::write(fixture.0.join("source"), b"partial").unwrap();
    let host = format!("many-test-{}", fixture.0.file_name().unwrap().to_str().unwrap());
    let mut remote = remote();
    remote.handler.lc.write().unwrap().id = host.clone();
    let saved = || hbb_common::config::PeerConfig::load(&host).unwrap().transfer.read_jobs.len();
    for id in 371..374 {
        remote.read_jobs.push(sender(&fixture));
        remote.read_jobs.last_mut().unwrap().id = id;
    }
    remote.save_transfers();
    // Others go on and the list has just been saved, so the status tick does it.
    remote.read_jobs.remove(0);
    remote.handle_job_status(371, 1, None);
    assert_eq!((saved(), remote.transfers_unsaved), (3, true));
    time::sleep(SAVE_ENDED_TRANSFERS_INTERVAL).await;
    remote.read_jobs.remove(0);
    remote.handle_job_status(372, 1, None);
    assert_eq!((saved(), remote.transfers_unsaved), (1, false));
    // After the last one there may be no other tick.
    remote.read_jobs.remove(0);
    remote.handle_job_status(373, 1, None);
    assert_eq!((saved(), remote.transfers_unsaved), (0, false));
    remote.audio_thread.stop().await;
    hbb_common::config::PeerConfig::remove(&host).unwrap();
}

#[tokio::test]
async fn an_upload_is_saved_until_the_host_has_answered() {
    for refused in [false, true] {
        let fixture = Fixture::new();
        std::fs::write(fixture.0.join("source"), b"partial").unwrap();
        let mut remote = remote();
        let host = format!("answer-test-{}", fixture.0.file_name().unwrap().to_str().unwrap());
        remote.handler.lc.write().unwrap().id = host.clone();
        let mut job = sender(&fixture);
        job.keeps_until_answer = true;
        // What an earlier attempt could not transfer.
        let failures = serde_json::json!({"failures": [["lost", "it is damaged"]], "more": 0, "renamed": ""});
        job.restore(&fs::TransferJobMeta { failures: serde_json::from_value(failures).unwrap(), ..Default::default() });
        job.init_data_stream_for_cm().await.unwrap();
        job.confirm_with_offset(0, 0).await.unwrap();
        remote.read_jobs.push(job);
        let (mut viewer, mut peer) = keyed_pair().await;
        let is_saved = |remote: &TestRemote| remote.transfer_checkpoint().unwrap().unwrap().read_jobs.len();
        for _ in 0..8 {
            TestRemote::enqueue_file_transfer_step(&mut remote.file_writes, &mut remote.read_jobs, &mut viewer,
                ViewerFileWriteContext::control(Some(371), 0, "test")).await.unwrap();
            while !remote.file_writes.is_empty() { remote.file_writes.next().await.unwrap().result.unwrap(); }
        }
        // Everything is sent. If the network goes now, the host may miss the last files.
        assert!(remote.read_jobs[0].awaits_answer() && is_saved(&remote) == 1);
        remote.save_transfers();
        viewer.flush_writer().await.unwrap();
        let answer = if refused { fs::new_error(371, "the drive is full", 1) } else { fs::new_done(371, 1) };
        peer.send(&answer).await.unwrap();
        let bytes = loop {
            let bytes = viewer.next_timeout(2000).await.unwrap().unwrap();
            if matches!(Message::parse_from_bytes(&bytes).unwrap().union, Some(message::Union::FileResponse(_))) { break bytes; }
        };
        #[cfg(not(target_os = "ios"))]
        assert!(remote.handle_msg_from_peer(&bytes, std::time::Instant::now(), &mut viewer, None).await);
        assert!(remote.read_jobs.is_empty() && is_saved(&remote) == 0);
        // If this program is killed now, the next one does not start it again.
        assert!(hbb_common::config::PeerConfig::load(&host).unwrap().transfer.read_jobs.is_empty());
        hbb_common::config::PeerConfig::remove(&host).unwrap();
        remote.audio_thread.stop().await;
    }
}

#[tokio::test]
async fn a_download_waits_for_a_part_without_stopping_the_others() {
    let fixture = Fixture::new();
    let announced = |file_size| FileTransferDigest { id: 371, file_num: 0, file_size, last_modified: 19, ..Default::default() };
    // The connection of this one was lost without a notice.
    let mut dead = receiver(&fixture, 6);
    dead.inspect_receive_digest(&announced(6), true).await.unwrap();
    dead.confirm_with_offset(0, 0).await.unwrap();
    dead.write(FileTransferBlock { id: 371, file_num: 0, data: b"abc".to_vec().into(), ..Default::default() }).await.unwrap();
    let mut remote = remote();
    let mut job = receiver(&fixture, 6);
    job.conn_id = remote.file_connection;
    assert!(job.conn_id < 0);
    remote.write_jobs.push(job);
    let (mut viewer, mut peer) = keyed_pair().await;
    let started = std::time::Instant::now();
    assert!(digest(&mut remote, &mut viewer, &mut peer, announced(6)).await);
    assert!(started.elapsed() < Duration::from_secs(1));
    no_confirmation(&mut viewer, &mut peer).await;
    time::sleep(Duration::from_millis(2100)).await;
    // What the status timer does.
    let waiting = remote.write_jobs[0].waiting_digest().unwrap();
    assert!(remote.take_download_digest(waiting.clone(), &mut viewer).await);
    assert!(dead.tick().await.is_err());
    assert!(remote.take_download_digest(waiting, &mut viewer).await);
    // It goes on after three bytes.
    let completion = remote.write_confirmations.next().await;
    assert!(remote.complete_file_confirmation(completion, true, &mut viewer).await);
    let actions = actions_before_barrier(&mut viewer, &mut peer).await;
    let [FileAction { union: Some(file_action::Union::SendConfirm(confirm)), .. }] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    assert_resume_confirmation(confirm, 371, 3);
    remote.audio_thread.stop().await;
}

/// Versions up to hardened.5 do not know the message about a later part of a file. They would begin the file with it.
#[tokio::test]
async fn an_upload_to_an_older_host_begins_anew() {
    for is_present in [true, false] {
        let fixture = Fixture::new();
        std::fs::write(fixture.0.join("source"), b"partial").unwrap();
        let mut remote = remote();
        if !is_present { remote.handler.lc.write().unwrap().features = None; }
        let mut job = sender(&fixture);
        job.init_data_stream_for_cm().await.unwrap();
        remote.read_jobs.push(job);
        let (mut viewer, mut peer) = keyed_pair().await;
        assert!(digest(&mut remote, &mut viewer, &mut peer, FileTransferDigest { id: 371, file_num: 0, is_upload: true,
            is_identical: true, transferred_size: 3, ..Default::default() }).await);
        let completion = remote.read_confirmations.next().await;
        assert!(remote.complete_file_confirmation(completion, false, &mut viewer).await);
        let actions = actions_before_barrier(&mut viewer, &mut peer).await;
        let [FileAction { union: Some(file_action::Union::SendConfirm(confirm)), .. }] = actions.as_slice() else {
            panic!("{actions:?}");
        };
        if is_present {
            assert_resume_confirmation(confirm, 371, 3);
        } else {
            assert_eq!(confirm.union, Some(file_transfer_send_confirm_request::Union::OffsetBlk(0)));
        }
        remote.audio_thread.stop().await;
    }
}

#[test]
fn a_new_job_goes_on_where_an_earlier_one_was() {
    let fixture = Fixture::new();
    std::fs::write(fixture.0.join("source"), b"partial").unwrap();
    let mut job = sender(&fixture);
    for (is_resume, transferred_size, exists, expected) in [
        (false, 3, false, Some(true)),
        // The user has not said that the other file may be replaced.
        (false, 3, true, None),
        (true, 3, true, Some(true)),
        // The same file is here completely.
        (true, 0, true, Some(false)),
        (false, 0, true, None),
    ] {
        job.is_resume = is_resume;
        let mut digest = FileTransferDigest { is_identical: true, transferred_size, exists, ..Default::default() };
        assert_eq!(job.continues(&digest, true), expected);
        // An older host does not tell that there is another file.
        assert_eq!(job.continues(&digest, false), expected.filter(|_| is_resume));
        digest.is_identical = false;
        assert_eq!(job.continues(&digest, true), None);
    }
}

#[tokio::test]
async fn decision_about_an_existing_file_reaches_the_host() {
    for (overwrite, remember) in [(true, false), (false, false), (true, true), (false, true)] {
        let fixture = Fixture::new();
        std::fs::create_dir(fixture.0.join("source")).unwrap();
        for name in ["first", "second"] {
            std::fs::write(fixture.0.join("source").join(name), name).unwrap();
        }
        let mut remote = remote();
        let mut job = sender(&fixture);
        job.init_data_stream_for_cm().await.unwrap();
        remote.read_jobs.push(job);
        let (mut viewer, mut peer) = keyed_pair().await;
        assert!(digest(&mut remote, &mut viewer, &mut peer, FileTransferDigest {
            id: 371, file_num: 0, is_upload: true, ..Default::default()
        }).await);
        // Nothing is decided before the owner has answered.
        no_confirmation(&mut viewer, &mut peer).await;
        assert!(remote.handle_msg_from_ui(
            Data::SetConfirmOverrideFile((371, 0, overwrite, remember, true)), &mut viewer).await);
        viewer.flush_writer().await.unwrap();
        let bytes = peer.next_timeout(2000).await.expect("the host was not told").unwrap();
        let Some(message::Union::FileAction(action)) = Message::parse_from_bytes(&bytes).unwrap().union else {
            panic!("the host was told something else");
        };
        assert_eq!(action.union, Some(file_action::Union::SendConfirm(FileTransferSendConfirmRequest {
            id: 371,
            file_num: 0,
            union: Some(if overwrite {
                file_transfer_send_confirm_request::Union::OffsetBlk(0)
            } else {
                file_transfer_send_confirm_request::Union::Skip(true)
            }),
            ..Default::default()
        })));
        let job = &remote.read_jobs[0];
        assert_eq!((job.file_confirmed(), job.file_num()), (overwrite, i32::from(!overwrite)));
        assert_eq!(job.default_overwrite_strategy(), remember.then_some(overwrite));
        remote.audio_thread.stop().await;
    }
}

#[tokio::test]
#[cfg_attr(not(feature = "flutter"), ignore = "reads 4 GiB; the viewer-resume profile runs it")]
async fn valid_resume_offsets_reach_the_wire_and_exact_file_tail() {
    // The test UI observes completion for this exact smoke job.
    const ID: i32 = 18001;
    for offset in [2, u64::from(u32::MAX)] {
        for (upload, again) in [(true, false), (true, true), (false, false), (false, true)] {
            // The host finds that the part is something else, and the whole file is sent.
            if again && offset > 2 { continue; }
            let whole = b"\0\0tail".as_ref();
            let expected = if again { whole } else { b"tail" };
            let fixture = Fixture::new();
            let size = offset + 4;
            let mut source = fixture.sparse("source", size);
            source.seek(SeekFrom::Start(offset)).unwrap();
            source.write_all(b"tail").unwrap();
            let part = if upload { None } else {
                Some(stage_partial(&fixture, offset, size).await)
            };
            let observed = part.clone().unwrap_or_else(|| fixture.0.join("source"));
            let watch = DirectoryOpenWatch::with_mask(&observed, libc::IN_ACCESS);
            let (live, mut peer, started) = start_live_resume(&fixture, ID, upload, offset, size).await;
            let deadline = started + Duration::from_secs(120);
            let mut timer = time::interval(Duration::from_secs(1));
            timer.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
            let mut pending_ping: Option<(i64, Instant)> = None;
            let mut keepalives = 0;
            let mut worst_ping = Duration::ZERO;
            let mut confirmation_elapsed = None;
            let mut last_read_elapsed = Duration::ZERO;
            let mut tail = Vec::new();
            let mut complete = false;
            while !complete || pending_ping.is_some() {
                if watch.take_opened() { last_read_elapsed = started.elapsed(); }
                let response_deadline = pending_ping.as_ref()
                    .map(|(_, sent)| *sent + Duration::from_secs(1)).unwrap_or(deadline).min(deadline);
                let bytes = tokio::select! {
                    _ = time::sleep_until(response_deadline) => panic!("live resume or keepalive deadline expired"),
                    _ = timer.tick(), if !complete => {
                        assert!(pending_ping.is_none(), "keepalive reply missed its interval");
                        let sequence = i64::from(keepalives) + 100;
                        let mut message = Message::new();
                        message.set_test_delay(TestDelay { time: sequence, ..Default::default() });
                        pending_ping = Some((sequence, Instant::now()));
                        peer.send(&message).await.unwrap();
                        peer.flush_writer().await.unwrap();
                        continue;
                    }
                    result = peer.next() => result.expect("viewer closed before completion").unwrap(),
                };
                let message = Message::parse_from_bytes(&bytes).unwrap();
                match message.union {
                    Some(message::Union::TestDelay(reply)) => {
                        let (sequence, sent) = pending_ping.take().expect("unsolicited keepalive reply");
                        assert_eq!(reply.time, sequence);
                        assert!(!reply.from_client);
                        worst_ping = worst_ping.max(sent.elapsed());
                        keepalives += 1;
                    }
                    Some(message::Union::FileAction(action)) => {
                        let Some(file_action::Union::SendConfirm(confirm)) = action.union else {
                            panic!("unexpected resume action: {action:?}");
                        };
                        assert!(confirmation_elapsed.is_none(), "duplicate confirmation");
                        assert_resume_confirmation(&confirm, ID, offset);
                        confirmation_elapsed = Some(started.elapsed());
                        if upload || again {
                            let start = if again { 0 } else { offset as u32 };
                            let start = FileTransferStart { id: ID, file_num: 0, offset: start, ..Default::default() };
                            peer.send(&fs::new_start(start)).await.unwrap();
                            peer.flush_writer().await.unwrap();
                        }
                        if !upload {
                            let mut response = FileResponse::new();
                            response.set_block(FileTransferBlock { id: ID, file_num: 0,
                                data: expected.to_vec().into(), ..Default::default() });
                            let mut message = Message::new();
                            message.set_file_response(response);
                            peer.send(&message).await.unwrap();
                            let mut response = FileResponse::new();
                            response.set_done(FileTransferDone { id: ID, file_num: 1, ..Default::default() });
                            let mut message = Message::new();
                            message.set_file_response(response);
                            peer.send(&message).await.unwrap();
                            peer.flush_writer().await.unwrap();
                            complete = true;
                        }
                    }
                    Some(message::Union::FileResponse(response)) if upload => match response.union {
                        Some(file_response::Union::Digest(digest)) => {
                            assert_eq!((digest.id, digest.file_num, digest.file_size), (ID, 0, size));
                        }
                        Some(file_response::Union::Block(block)) => {
                            assert!(confirmation_elapsed.is_some(), "data preceded confirmation");
                            assert_eq!((block.id, block.file_num, block.compressed), (ID, 0, false));
                            tail.extend_from_slice(&block.data);
                            assert!(tail.len() <= expected.len(), "resumed transfer sent prefix bytes");
                        }
                        Some(file_response::Union::Done(done)) => {
                            assert!(confirmation_elapsed.is_some());
                            assert_eq!((done.id, done.file_num), (ID, 1));
                            assert_eq!(tail, expected);
                            // The host has saved it. Until it says so, the viewer keeps the upload in its list.
                            let mut response = FileResponse::new();
                            response.set_done(FileTransferDone { id: ID, file_num: 1, ..Default::default() });
                            let mut message = Message::new();
                            message.set_file_response(response);
                            peer.send(&message).await.unwrap();
                            peer.flush_writer().await.unwrap();
                            complete = true;
                        }
                        _ => panic!("unexpected resume response: {response:?}"),
                    },
                    _ => panic!("unexpected message during live resume: {message:?}"),
                }
            }
            // The ordered reply follows downloaded data/Done through the real viewer. The drive works beside that.
            live_keepalive(&mut peer, 99999).await;
            if !upload {
                time::timeout(Duration::from_secs(30), async {
                    while live.0.ui_handler.file_completion_count() == 0 { time::sleep(Duration::from_millis(5)).await; }
                }).await.expect("the download is not reported as finished");
            }
            assert!(live.0.ui_handler.take_errors().is_empty());
            let session = live.0.clone();
            assert!(tokio::task::spawn_blocking(move || session.close_and_join()).await.unwrap());
            assert!(live.0.thread.lock().unwrap().is_none());
            let saved = live.0.lc.read().unwrap();
            let left = [&saved.config.transfer.read_jobs, &saved.config.transfer.write_jobs];
            assert!(left.iter().all(|jobs| jobs.is_empty()), "upload {upload} from {offset} is still listed: {left:?}");
            drop(saved);
            if !upload {
                assert_eq!(live.0.ui_handler.file_completion_count(), 1);
                let mut published = std::fs::File::open(fixture.0.join("incoming")).unwrap();
                assert_eq!(published.metadata().unwrap().len(), size);
                published.seek(SeekFrom::Start(offset)).unwrap();
                let mut tail = Vec::new();
                published.read_to_end(&mut tail).unwrap();
                assert_eq!(tail, b"tail");
                assert!(!part.unwrap().exists());
            }
            let confirmation_elapsed = confirmation_elapsed.unwrap();
            println!("VIEWER_RESUME_COMPLETE=pass upload={upload} offset={offset} preparation_ms={} last_read_ms={} crossed_inactivity_window={} keepalives={keepalives} worst_ping_us={} tail=exact checkpoint=empty worker=joined",
                confirmation_elapsed.as_millis(), last_read_elapsed.as_millis(),
                confirmation_elapsed >= SEC30 && last_read_elapsed >= SEC30, worst_ping.as_micros());
            drop(live);
        }
    }
}

struct DirectoryOpenWatch(std::fs::File);

impl DirectoryOpenWatch {
    fn with_mask(path: &std::path::Path, mask: u32) -> Self {
        use std::os::{fd::FromRawFd, unix::ffi::OsStrExt};
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        assert!(fd >= 0, "{}", std::io::Error::last_os_error());
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        assert!(unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) } >= 0,
            "{}", std::io::Error::last_os_error());
        Self(file)
    }

    fn take_opened(&self) -> bool {
        let mut buffer = [0u8; 4096];
        match (&self.0).read(&mut buffer) {
            Ok(count) => { assert!(count > 0); true }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
            Err(error) => panic!("inotify observation failed: {error}"),
        }
    }
}

struct LiveResumeViewer(Session<crate::viewer_pipeline_smoke_tests::ViewerPipelineUi>);

impl Drop for LiveResumeViewer {
    fn drop(&mut self) {
        // On an assertion failure the viewer still owns its runtime and must join.
        // The normal path below performs this blocking join off the test executor.
        self.0.close_and_join();
    }
}

async fn live_message(peer: &mut Stream) -> Message {
    let bytes = peer.next_timeout(2000).await.expect("viewer response deadline")
        .expect("viewer transport");
    Message::parse_from_bytes(&bytes).unwrap()
}

async fn live_keepalive(peer: &mut Stream, sequence: i64) {
    let mut barrier = Message::new();
    barrier.set_test_delay(TestDelay { time: sequence, ..Default::default() });
    peer.send(&barrier).await.unwrap();
    peer.flush_writer().await.unwrap();
    time::timeout(Duration::from_secs(1), async {
        loop {
            let message = live_message(peer).await;
            if message == barrier { break; }
            // The sender may publish its initial source digest before our reply.
            // Confirmation or transfer data while hashing is still pending fails.
            assert!(matches!(message.union,
                Some(message::Union::FileResponse(FileResponse {
                    union: Some(file_response::Union::Digest(FileTransferDigest {
                        id: 371, file_num: 0, ..
                    })), ..
                }))), "unexpected message before keepalive: {message:?}");
        }
    }).await.expect("live viewer keepalive stalled during resume hashing");
}

async fn start_live_resume(
    fixture: &Fixture, id: i32, upload: bool, offset: u64, size: u64,
) -> (LiveResumeViewer, Stream, Instant) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let ui = crate::viewer_pipeline_smoke_tests::ViewerPipelineUi::file_transfer_with_size(size);
    let session = Session { ui_handler: ui.clone(), ..Default::default() };
    {
        let mut login = session.lc.write().unwrap();
        login.initialize(address.to_string(), ConnType::FILE_TRANSFER, None);
        login.password_prs = b"viewer-resume-test".to_vec();
    }
    let live = LiveResumeViewer(session.clone());
    assert!(session.start_io_thread().unwrap());
    let (socket, remote_address) = time::timeout(Duration::from_secs(5), listener.accept())
        .await.unwrap().unwrap();
    drop(listener);
    let mut socket = socket;
    let keys = run_responder(&mut socket, "viewer-resume-test").await.unwrap();
    let mut peer = Stream::keyed(socket, remote_address, keys);
    assert!(matches!(live_message(&mut peer).await.union,
        Some(message::Union::LoginRequest(LoginRequest {
            union: Some(login_request::Union::FileTransfer(_)), ..
        }))));
    let mut login = LoginResponse::new();
    login.set_peer_info(PeerInfo { version: "1.4.7".to_owned(), features: Some(present_features()).into(),
        platform: "Linux".to_owned(), ..Default::default() });
    let mut message = Message::new();
    message.set_login_response(login);
    peer.send(&message).await.unwrap();
    live_keepalive(&mut peer, 1).await;
    assert!(ui.take_errors().is_empty());

    session.send(Data::AddJob((id, fs::JobType::Generic,
        if upload { fixture.0.join("source").to_str().unwrap().to_owned() }
            else { "remote".to_owned() },
        if upload { "remote".to_owned() } else { fixture.0.to_str().unwrap().to_owned() },
        0, false, !upload)));
    session.send(Data::ResumeJob((id, !upload)));
    let request = live_message(&mut peer).await;
    assert!(matches!(&request.union,
        Some(message::Union::FileAction(action)) if matches!(&action.union,
            Some(file_action::Union::Receive(value)) if upload && value.id == id)
            || matches!(&action.union,
            Some(file_action::Union::Send(value)) if !upload && value.id == id)),
        "unexpected resume request: {request:?}");
    if !upload {
        let mut response = FileResponse::new();
        response.set_dir(FileDirectory { id,
            entries: vec![FileEntry { name: "incoming".to_owned(), size,
                entry_type: FileType::File.into(), ..Default::default() }],
            piece: Some(FileListPiece::default()).into(),
            ..Default::default() });
        let mut message = Message::new();
        message.set_file_response(response);
        peer.send(&message).await.unwrap();
    }
    let mut response = FileResponse::new();
    response.set_digest(FileTransferDigest { id, file_num: 0,
        file_size: size, last_modified: 19, is_upload: upload,
        is_identical: upload, transferred_size: offset, ..Default::default() });
    let mut message = Message::new();
    message.set_file_response(response);
    let started = Instant::now();
    peer.send(&message).await.unwrap();
    peer.flush_writer().await.unwrap();
    (live, peer, started)
}

#[tokio::test]
#[cfg_attr(not(feature = "flutter"), ignore = "needs an inotify watch, which an account has few of; the viewer-resume profile runs it")]
async fn live_resume_round_keeps_control_and_joins_pending_hashes() {
    for upload in [true, false] {
        let fixture = Fixture::new();
        let offset = u64::from(u32::MAX);
        let size = offset + 4;
        let part = if upload {
            fixture.sparse("source", size);
            None
        } else {
            Some(stage_partial(&fixture, offset, size).await)
        };
        let observed = part.clone().unwrap_or_else(|| fixture.0.join("source"));
        let mut saved_bytes = std::fs::OpenOptions::new().write(true).open(&observed).unwrap();
        saved_bytes.seek(SeekFrom::Start(offset - 8)).unwrap();
        saved_bytes.write_all(b"retained").unwrap();
        drop(saved_bytes);
        let before = std::fs::metadata(&observed).unwrap();
        let watch = DirectoryOpenWatch::with_mask(&observed, libc::IN_ACCESS);
        let (live, mut peer, _) = start_live_resume(&fixture, 371, upload, offset, size).await;
        let session = &live.0;
        time::timeout(Duration::from_secs(2), async {
            while !watch.take_opened() { time::sleep(Duration::from_millis(10)).await; }
        }).await.expect("resume hashing never read its actual file");
        let started = Instant::now();
        let mut worst_ping = Duration::ZERO;
        // Half as long as the hashing takes at least.
        for sequence in 2..12 {
            let ping = Instant::now();
            live_keepalive(&mut peer, sequence).await;
            worst_ping = worst_ping.max(ping.elapsed());
            time::sleep(Duration::from_millis(100)).await;
        }
        assert!(watch.take_opened(), "hashing stopped before the observed keepalive interval");
        live_keepalive(&mut peer, 12).await;
        let join_started = Instant::now();
        let joined_session = session.clone();
        let mut join = tokio::task::spawn_blocking(move || joined_session.close_and_join());
        // Retain and collect the exact join even on a missed deadline.
        let prompt = time::timeout(Duration::from_secs(3), &mut join).await;
        let (within_deadline, joined) = match prompt {
            Ok(result) => (true, result.unwrap()),
            Err(_) => (false, join.await.unwrap()),
        };
        let join_elapsed = join_started.elapsed();
        assert!(joined && within_deadline, "viewer did not join promptly: {:?}", join_started.elapsed());
        assert!(session.thread.lock().unwrap().is_none());
        assert!(session.ui_handler.take_errors().is_empty());
        let config = session.lc.read().unwrap();
        let checkpoint = &config.config.transfer;
        assert_eq!((checkpoint.read_jobs.len(), checkpoint.write_jobs.len()),
            if upload { (1, 0) } else { (0, 1) });
        let jobs = if upload { &checkpoint.read_jobs } else { &checkpoint.write_jobs };
        let saved: fs::TransferJobMeta = serde_json::from_str(&jobs[0]).unwrap();
        assert_eq!((saved.id, saved.file_num, saved.is_remote), (371, 0, !upload));
        drop(config);
        let after = std::fs::metadata(&observed).unwrap();
        assert_eq!((before.dev(), before.ino(), before.len()),
            (after.dev(), after.ino(), after.len()));
        let mut saved_bytes = std::fs::File::open(&observed).unwrap();
        saved_bytes.seek(SeekFrom::Start(offset - 8)).unwrap();
        let mut retained = [0; 8];
        saved_bytes.read_exact(&mut retained).unwrap();
        assert_eq!(&retained, b"retained");
        if part.is_some() {
            assert!(!fixture.0.join("incoming").exists());
            let mut recovered = receiver(&fixture, size);
            let inspected = recovered.inspect_receive_digest(&FileTransferDigest { id: 371, file_num: 0,
                file_size: size, last_modified: 19, ..Default::default() }, true).await.unwrap().0;
            assert!(matches!(inspected, fs::DigestCheckResult::NeedConfirm(saved) if saved.transferred_size == offset));
        }
        println!("VIEWER_RESUME_LIVE=pass upload={upload} observed_ms={} keepalives=11 worst_ping_us={} join_ms={} checkpoint=retained",
            started.elapsed().as_millis(), worst_ping.as_micros(), join_elapsed.as_millis());
        drop(live);
    }
}

async fn actions_before_barrier(viewer: &mut Stream, peer: &mut Stream) -> Vec<FileAction> {
    let mut barrier = Message::new();
    barrier.set_test_delay(TestDelay { time: 90421, ..Default::default() });
    viewer.send(&barrier).await.unwrap();
    viewer.flush_writer().await.unwrap();
    let mut actions = Vec::new();
    loop {
        let bytes = peer.next_timeout(2000).await.unwrap().unwrap();
        let message = Message::parse_from_bytes(&bytes).unwrap();
        if message == barrier { return actions; }
        let Some(message::Union::FileAction(action)) = message.union else {
            panic!("unexpected message before viewer admission barrier");
        };
        actions.push(action);
        assert!(actions.len() <= 40, "more requests than the host takes");
    }
}

fn action_id(action: &FileAction) -> i32 {
    match &action.union {
        Some(file_action::Union::Receive(value)) => value.id,
        Some(file_action::Union::Send(value)) => value.id,
        Some(file_action::Union::Cancel(value)) => -value.id,
        _ => panic!("unexpected file action"),
    }
}

/// Runs the user's pending commands and starts every transfer that may start. Returns the ids the
/// host is told, negative ones for cancellations.
async fn run_commands(remote: &mut TestRemote, viewer: &mut Stream, peer: &mut Stream) -> Vec<i32> {
    while let Some(command) = remote.receiver.recv().now_or_never() {
        assert!(remote.handle_msg_from_ui(command.unwrap().unwrap(), viewer).await);
        // A task that never yields is told that its channels are empty.
        tokio::task::yield_now().await;
    }
    while remote.transfers.has_next(remote.retiring_transfers()) {
        assert!(remote.start_next_transfer(viewer).await);
    }
    actions_before_barrier(viewer, peer).await.iter().map(action_id).collect()
}

async fn from_host(remote: &mut TestRemote, viewer: &mut Stream, peer: &mut Stream,
                   response: FileResponse) {
    let mut message = Message::new();
    message.set_file_response(response);
    peer.send(&message).await.unwrap();
    peer.flush_writer().await.unwrap();
    let bytes = viewer.next_timeout(2000).await.unwrap().unwrap();
    assert!(remote.handle_msg_from_peer(&bytes, std::time::Instant::now(), viewer, None).await);
}

fn ended(id: i32, file_num: i32, error: Option<&str>) -> FileResponse {
    let mut response = FileResponse::new();
    match error {
        None => response.set_done(FileTransferDone { id, file_num, ..Default::default() }),
        Some(error) => response.set_error(FileTransferError {
            id, file_num, error: error.to_owned(), ..Default::default() }),
    }
    response
}

fn saved_transfers(remote: &TestRemote, is_download: bool) -> Vec<String> {
    let saved = remote.transfer_checkpoint().unwrap().unwrap();
    let jobs = if is_download { saved.write_jobs } else { saved.read_jobs };
    // One that waits has not begun yet.
    jobs.iter().map(|job| {
        let job: fs::TransferJobMeta = serde_json::from_str(job).unwrap();
        serde_json::to_string(&fs::TransferJobMeta { began: 0, ..job }).unwrap()
    }).collect()
}

#[tokio::test]
async fn viewer_job_limit_precedes_scan_dispatch_and_recovers() {
    for is_download in [false, true] {
        let fixture = Fixture::new();
        std::fs::write(fixture.0.join("source"), b"uploaded").unwrap();
        let mut remote = remote();
        let (mut viewer, mut peer) = keyed_pair().await;
        let source = fixture.0.join("source").to_str().unwrap().to_owned();
        let transfer = |id: i32| if is_download {
            (id, fs::JobType::Generic, format!("remote-{id}"),
                fixture.0.join(id.to_string()).to_str().unwrap().to_owned(), 0, false, true)
        } else {
            (id, fs::JobType::Generic, source.clone(), format!("remote-{id}"), 0, false, false)
        };

        // More than the command queue holds, and one that the user cancels at once.
        for id in 1..=400 {
            remote.sender.send(Data::SendFiles(transfer(id))).unwrap();
        }
        remote.sender.send(Data::CancelJob(33)).unwrap();
        let requests = run_commands(&mut remote, &mut viewer, &mut peer).await;
        assert_eq!(requests, std::iter::once(-33).chain(1..=32).collect::<Vec<_>>());
        assert!(remote.handler.take_errors().is_empty());
        let saved = saved_transfers(&remote, is_download);
        assert_eq!(saved.len(), 399, "the waiting ones survive a reconnect");

        // The next one starts when the host is done with one.
        if is_download {
            from_host(&mut remote, &mut viewer, &mut peer, ended(1, 0, Some("gone"))).await;
            assert_eq!(remote.handler.take_errors(), ["unexpected file job error 1/0: gone"]);
            from_host(&mut remote, &mut viewer, &mut peer, ended(1, 0, None)).await;
            assert!(remote.handler.take_errors().is_empty(), "it failed, so it cannot finish");
        } else {
            remote.read_jobs.retain(|job| job.id() != 1);
            assert!(run_commands(&mut remote, &mut viewer, &mut peer).await.is_empty(),
                "the host still writes it");
            from_host(&mut remote, &mut viewer, &mut peer, ended(1, 1, None)).await;
            assert_eq!(remote.handler.take_errors(), ["unexpected file job completion 1/1"]);
        }
        assert_eq!(run_commands(&mut remote, &mut viewer, &mut peer).await, [34]);
        if !is_download {
            // Only this computer knows when it has sent everything.
            from_host(&mut remote, &mut viewer, &mut peer, ended(2, 0, None)).await;
            assert!(remote.handler.take_errors().is_empty());
            assert!(remote.read_jobs.iter().any(|job| job.id() == 2));
            assert!(run_commands(&mut remote, &mut viewer, &mut peer).await.is_empty());
        }
        assert_eq!(saved_transfers(&remote, is_download), saved[1..]);

        // Deleting, renaming and creating on the host end in the same way as an upload.
        from_host(&mut remote, &mut viewer, &mut peer, ended(9000, 0, None)).await;
        assert_eq!(remote.handler.take_errors(), ["unexpected file job completion 9000/0"]);

        // The host does not say when it has removed a cancelled upload.
        let next = 35;
        remote.sender.send(Data::CancelJob(3)).unwrap();
        let requests = run_commands(&mut remote, &mut viewer, &mut peer).await;
        if is_download {
            assert_eq!(requests, [-3, next]);
        } else {
            assert_eq!(requests, [-3]);
            time::sleep(Duration::from_millis(2100)).await;
            assert_eq!(run_commands(&mut remote, &mut viewer, &mut peer).await, [next]);
        }

        // Paused transfers of an earlier connection take no room until they are resumed.
        let saved = saved_transfers(&remote, is_download).len();
        for id in 1001..=1040 {
            remote.sender.send(Data::AddJob(transfer(id))).unwrap();
        }
        remote.sender.send(Data::ResumeJob((1001, is_download))).unwrap();
        assert!(run_commands(&mut remote, &mut viewer, &mut peer).await.is_empty());
        assert_eq!(saved_transfers(&remote, is_download).len(), saved + 40);
        assert!(remote.handler.take_errors().is_empty());

        remote.sender.send(Data::SendFiles(transfer(1001))).unwrap();
        assert!(run_commands(&mut remote, &mut viewer, &mut peer).await.is_empty());
        assert_eq!(remote.handler.take_errors().len(), 1, "an id belongs to one transfer");
        assert!(remote.file_flow_failure.is_none());
        remote.audio_thread.stop().await;
    }
    cancelled_confirmations_keep_their_room().await;
}

/// The worker of a cancelled transfer still reads the file, and only so many may run.
async fn cancelled_confirmations_keep_their_room() {
    for is_download in [false, true] {
        let fixture = Fixture::new();
        std::fs::write(fixture.0.join("source"), b"uploaded").unwrap();
        let mut remote = remote();
        let (mut viewer, mut peer) = keyed_pair().await;
        let mut job = if is_download { receiver(&fixture, 16) } else { sender(&fixture) };
        if is_download {
            job.inspect_receive_digest(&FileTransferDigest {
                id: 371, file_num: 0, file_size: 16, last_modified: 19, ..Default::default()
            }, false).await.unwrap();
        }
        remote.add_transfer_job(job, is_download);
        for id in std::iter::once(371).chain(1..=31) {
            remote.transfers.push(QueuedTransfer::Resume { id, is_download });
            assert_eq!(remote.transfers.next((0, 0)).unwrap().id(), id);
        }
        assert!(remote.prepare_file_confirmation(371, is_download, 0, 0));
        remote.sender.send(Data::CancelJob(371)).unwrap();
        let waiting = fixture.0.join("source").to_str().unwrap().to_owned();
        remote.sender.send(Data::SendFiles((400, fs::JobType::Generic, waiting.clone(), waiting,
            0, false, is_download))).unwrap();
        assert_eq!(run_commands(&mut remote, &mut viewer, &mut peer).await, [-371]);

        let owner = if is_download { &mut remote.write_confirmations }
            else { &mut remote.read_confirmations };
        let completion = time::timeout(Duration::from_secs(3), owner.next()).await.unwrap();
        assert!(remote.complete_file_confirmation(completion, is_download, &mut viewer).await);
        if !is_download { time::sleep(Duration::from_millis(2100)).await; }
        assert_eq!(run_commands(&mut remote, &mut viewer, &mut peer).await, [400]);
        assert!(remote.handler.take_errors().is_empty());
        assert!(remote.file_flow_failure.is_none());
        remote.audio_thread.stop().await;
    }
}

/// Somebody has pulled out the stick with the files. An older host says nothing about them, and then that it is done.
#[tokio::test]
async fn files_that_disappear_at_the_host_are_told() {
    let (mut viewer, _host) = keyed_pair().await;
    let (fixture, mut remote) = (Fixture::new(), remote());
    let mut job = fs::TransferJob::new_write(371, fs::JobType::Generic, "/srv".to_owned(), fixture.0.join("to"), 0, false, true, true);
    let list = (0..3).map(|index| FileEntry { name: index.to_string(), size: 4, modified_time: 1,
        entry_type: FileType::File.into(), ..Default::default() }).collect();
    job.take_list(list, Some(FileListPiece::default())).await.unwrap();
    remote.write_jobs.push(job);
    let gone = |file_num| file_response::Union::Error(FileTransferError { id: 371, file_num, transfer_continues: true, ..Default::default() });
    for response in [gone(0), gone(1), gone(2), file_response::Union::Done(FileTransferDone { id: 371, file_num: 3, ..Default::default() })] {
        let mut message = Message::new();
        message.set_file_response(FileResponse { union: Some(response), ..Default::default() });
        assert!(remote.handle_msg_from_peer(&message.write_to_bytes().unwrap(), std::time::Instant::now(), &mut viewer, None).await);
    }
    assert!(remote.write_jobs.is_empty() && remote.disappeared.is_empty());
    assert_eq!(*remote.handler.ui_handler.job_notes.lock().unwrap(), [(371, "3 of them disappeared before they were sent".to_owned())]);
    remote.audio_thread.stop().await;
}

/// A drive needs seconds for what has come in a moment. Nothing else waits for it.
#[tokio::test]
async fn a_download_waits_for_its_drive_and_the_window_does_not() {
    const FILES: i32 = 64;
    let (mut viewer, _host) = keyed_pair().await;
    let digest = |file_num| AheadFile { file_num, size: 4, last_modified: 1, ..Default::default() };
    for cancels in [false, true] {
        let fixture = Fixture::new();
        let mut remote = remote();
        for (id, files) in [(371, FILES), (372, 2)] {
            let folder = fixture.0.join(id.to_string());
            let mut job = fs::TransferJob::new_write(id, fs::JobType::Generic, "/srv".to_owned(), folder, 0, false, true, true);
            let list = (0..files).map(|index| FileEntry { name: format!("{index:03}"), size: 4, modified_time: 1,
                entry_type: FileType::File.into(), ..Default::default() }).collect();
            job.take_list(list, Some(FileListPiece::default())).await.unwrap();
            remote.write_jobs.push(job);
        }
        let mut messages = Vec::new();
        let mut from_host = |response: file_response::Union| {
            let mut message = Message::new();
            message.set_file_response(FileResponse { union: Some(response), ..Default::default() });
            messages.push(message.write_to_bytes().unwrap());
        };
        let bundle = |id, files: std::ops::Range<i32>| file_response::Union::Bundle(FileTransferBundle { id,
            sizes: vec![4; files.len()], data: b"abcd".repeat(files.len()).into(), files: files.collect(), ..Default::default() });
        for (id, files) in [(371, 0..32), (371, 32..64), (372, 0..2)] {
            from_host(file_response::Union::Ahead(FileTransferAhead { id, files: files.map(digest).collect(), ..Default::default() }));
        }
        // The first one is so much that it is saved. The others come while the drive is at work.
        for (id, files) in [(371, 0..32), (371, 32..64), (372, 0..2)] { from_host(bundle(id, files)); }
        from_host(file_response::Union::Done(FileTransferDone { id: 371, file_num: FILES, ..Default::default() }));
        for message in &messages {
            assert!(remote.handle_msg_from_peer(message, std::time::Instant::now(), &mut viewer, None).await);
        }
        let is_busy = |remote: &TestRemote, id| {
            remote.write_jobs.iter().find(|job| job.id() == id).map(|job| (job.is_busy(), job.file_num()))
        };
        assert_eq!((is_busy(&remote, 371), is_busy(&remote, 372)), (Some((true, 32)), Some((false, 2))));
        if cancels {
            assert!(remote.cancel_transfer_job(371, &mut viewer).await);
            assert!(remote.files_in.next(|_, _| true).is_none());
        }
        let mut waits = 0;
        while remote.write_jobs.iter().any(|job| job.is_busy()) {
            let saved = next_saved(&mut remote.write_jobs).await;
            assert!(remote.files_are_saved(Some(saved), &mut viewer, None).await);
            waits += 1;
        }
        assert_eq!((waits, is_busy(&remote, 371), is_busy(&remote, 372)), (if cancels { 0 } else { 2 }, None, Some((false, 2))));
        if !cancels {
            for index in 0..FILES {
                assert_eq!(std::fs::read(fixture.0.join(format!("371/{index:03}"))).unwrap(), b"abcd");
            }
        }
        remote.write_jobs.clear();
        // What had arrived is saved, and nothing else has come.
        while std::fs::read_dir(fixture.0.join("371")).unwrap().any(|entry| {
            entry.unwrap().file_name().to_string_lossy().ends_with(".part")
        }) {
            time::sleep(Duration::from_millis(10)).await;
        }
        let arrived = std::fs::read_dir(fixture.0.join("371")).unwrap().count();
        assert_eq!(arrived, if cancels { 32 } else { FILES as usize });
    }
}
