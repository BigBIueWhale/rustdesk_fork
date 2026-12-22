use super::session_type_tests::{connection, next_message};
use hbb_common::tcp::FramedStream;
use super::*;
use crate::server::{audio_service, EmptyExtraFieldService, ServerPtr};

/// A server whose only service is the system sound. Nothing records.
fn server() -> ServerPtr {
    let system_sound = EmptyExtraFieldService::new(audio_service::NAME.to_owned(), true).sp;
    let mut server = Server {
        connections: HashMap::new(),
        services: HashMap::new(),
        camera_pool: Default::default(),
        camera_connections: HashMap::new(),
        retiring_camera_services: Vec::new(),
    };
    server.add_service(Box::new(system_sound));
    Arc::new(RwLock::new(server))
}

fn hears_system_sound(server: &ServerPtr, id: i32) -> bool {
    server.read().unwrap().services[audio_service::NAME].is_subed(id)
}

fn hears_the_microphone(id: i32) -> bool {
    audio_service::microphone_listeners().contains(&id)
}

async fn session(server: &ServerPtr, id: i32, conn_type: AuthConnType) -> Connection {
    session_and_peer(server, id, conn_type).await.0
}

async fn session_and_peer(
    server: &ServerPtr,
    id: i32,
    conn_type: AuthConnType,
) -> (Connection, FramedStream) {
    let (mut conn, mailboxes, peer) = connection(id).await;
    // The connection manager and the peer are not part of this test.
    drop(mailboxes);
    conn.authorized = true;
    conn.server = Arc::downgrade(server);
    conn.enter_registry(raii::AuthedConnID::published_for_test(id, conn_type));
    conn.confine_capabilities_to_conn_type(conn_type);
    conn.update_audio_subscriptions();
    (conn, peer)
}

async fn answer_call(conn: &mut Connection, accepted: bool) {
    conn.voice_call_request_timestamp = NonZeroI64::new(1);
    conn.voice_call_id = 1;
    conn.handle_voice_call(accepted).await;
}

#[tokio::test]
async fn only_the_peer_of_an_accepted_call_hears_the_microphone() {
    let server = server();
    let mut caller = session(&server, 6_100_001, AuthConnType::Remote).await;
    let mut other = session(&server, 6_100_002, AuthConnType::Remote).await;
    let mut camera = session(&server, 6_100_003, AuthConnType::ViewCamera).await;
    let _files = session(&server, 6_100_004, AuthConnType::FileTransfer).await;
    let ids = [6_100_001, 6_100_002, 6_100_003, 6_100_004];
    let system_sound = || ids.map(|id| hears_system_sound(&server, id));
    let microphone = || ids.map(hears_the_microphone);
    let nobody = [false; 4];
    assert_eq!(system_sound(), [true, true, false, false]);

    answer_call(&mut other, false).await;
    assert_eq!(
        (system_sound(), microphone()),
        ([true, true, false, false], nobody)
    );

    answer_call(&mut caller, true).await;
    assert_eq!(system_sound(), [false, true, false, false]);
    assert_eq!(microphone(), [true, false, false, false]);

    // The peer may mute and unmute its call, but that does not bring back the system sound.
    let mut option = OptionMessage::new();
    for (disabled, heard) in [(BoolOption::Yes, false), (BoolOption::No, true)] {
        option.disable_audio = disabled.into();
        caller.update_options(&option).await.unwrap();
        assert_eq!(system_sound(), [false, true, false, false]);
        assert_eq!(microphone(), [heard, false, false, false]);
    }

    answer_call(&mut camera, true).await;
    assert_eq!(microphone(), [true, false, true, false]);

    assert!(caller.close_voice_call().await);
    assert_eq!(system_sound(), [true, true, false, false]);
    assert_eq!(microphone(), [false, false, true, false]);

    // The end of the connection ends its call, whatever ended it.
    drop(camera);
    assert_eq!(microphone(), nobody);
}

/// Whatever still has to be told or joined, the microphone is off first.
#[tokio::test]
async fn a_call_gives_up_the_microphone_before_anything_that_can_wait() {
    let server = server();
    for (id, conn_type) in [
        (6_200_001, AuthConnType::Remote),
        (6_200_002, AuthConnType::ViewCamera),
    ] {
        let mut caller = session(&server, id, conn_type).await;
        answer_call(&mut caller, true).await;
        assert!(hears_the_microphone(id) && !hears_system_sound(&server, id));

        // The queue holds the start of the call and now one more message, so the end has to wait.
        caller.tx_to_cm.try_send(ipc::Data::Close).unwrap();
        let waiting = time::timeout(Duration::from_millis(50), caller.close_voice_call()).await;
        assert!(waiting.is_err());
        assert!(!hears_the_microphone(id) && caller.voice_call_input.is_none());

        caller.on_close("test", false).await;
        assert!(!hears_the_microphone(id) && !hears_system_sound(&server, id));
    }

    let id = 6_200_003;
    let mut caller = session(&server, id, AuthConnType::Remote).await;
    answer_call(&mut caller, true).await;
    assert!(hears_the_microphone(id));
    caller.on_close("test", false).await;
    assert!(!hears_the_microphone(id));
}

/// The window in which a person could hang up is gone.
#[tokio::test]
async fn a_call_ends_with_the_connection_manager() {
    let server = server();
    let id = 6_200_004;
    let (mut caller, mut peer) = session_and_peer(&server, id, AuthConnType::Remote).await;

    caller.on_cm_lost().await;
    assert!(next_message(&mut peer).await.is_none(), "there was no call");

    answer_call(&mut caller, true).await;
    assert!(next_message(&mut peer).await.unwrap().voice_call_response().accepted);
    assert!(hears_the_microphone(id));
    caller.on_cm_lost().await;
    assert!(!hears_the_microphone(id) && hears_system_sound(&server, id));
    let end = next_message(&mut peer).await.unwrap();
    assert!(end.has_voice_call_request() && !end.voice_call_request().is_connect);

    // It rings, and nobody can answer it.
    caller.voice_call_request_timestamp = NonZeroI64::new(2);
    caller.voice_call_id = 2;
    caller.on_cm_lost().await;
    let answer = next_message(&mut peer).await.unwrap();
    assert!(answer.has_voice_call_response() && !answer.voice_call_response().accepted);
    assert!(caller.voice_call_request_timestamp.is_none() && !hears_the_microphone(id));
}

fn call_request(id: i64) -> Message {
    let mut message = Message::new();
    message.set_voice_call_request(VoiceCallRequest {
        is_connect: true,
        req_timestamp: id,
        ..Default::default()
    });
    message
}

/// What the owner is told: the number of each call that comes in.
fn incoming_calls(notices: &mut mpsc::Receiver<ipc::Data>) -> Vec<i64> {
    let mut calls = Vec::new();
    while let Ok(notice) = notices.try_recv() {
        if let ipc::Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Incoming { call_id }) = notice {
            calls.push(call_id);
        }
    }
    calls
}

fn call(conn: &Connection) -> (i64, Option<i64>, bool) {
    (
        conn.voice_call_id,
        conn.voice_call_request_timestamp.map(NonZeroI64::get),
        conn.voice_call_input.is_some(),
    )
}

/// The buttons of the owner act on the call that they were shown for, and on no other.
#[tokio::test]
async fn an_answer_counts_only_for_the_call_that_it_was_given_for() {
    let server = server();
    for (index, conn_type) in [AuthConnType::Remote, AuthConnType::ViewCamera].into_iter().enumerate() {
        for (phase, before) in [
            ("none", (0, None, false)),
            ("waiting", (2, Some(42), false)),
            ("open", (2, None, true)),
        ] {
            let mut conn = session(&server, 6_300_001 + index as i32, conn_type).await;
            for call_id in [0, -1, 1, 2, 3, i64::MAX] {
                for button in ["accept", "refuse", "stop"] {
                    if before.2 && conn.voice_call_input.is_none() {
                        answer_call(&mut conn, true).await;
                    }
                    if !before.2 {
                        drop(conn.voice_call_input.take());
                    }
                    conn.voice_call_id = before.0;
                    conn.voice_call_request_timestamp = before.1.and_then(NonZeroI64::new);
                    assert_eq!(call(&conn), before);
                    let (sender, _notices) = mpsc::channel(8);
                    conn.tx_to_cm = sender;
                    conn.handle_cm_voice_call(match button {
                        "stop" => ipc::CmVoiceCallCommand::Stop { call_id },
                        _ => ipc::CmVoiceCallCommand::Respond { call_id, accept: button == "accept" },
                    })
                    .await;
                    let expected = match (phase, button, call_id) {
                        ("waiting", "accept", 2) => (2, None, true),
                        ("waiting", "refuse", 2) | ("open", "stop", 2) => (0, None, false),
                        _ => before,
                    };
                    assert_eq!(call(&conn), expected, "{phase} {button} {call_id}");
                }
            }
        }
    }
}

#[tokio::test]
async fn each_call_of_a_peer_has_a_number_of_its_own() {
    let server = server();
    let mut conn = session(&server, 6_400_001, AuthConnType::Remote).await;
    let (sender, mut notices) = mpsc::channel(8);
    conn.tx_to_cm = sender;
    for number in [1, 2, 3] {
        // The peer may give the same number each time.
        assert!(conn.on_message(call_request(42)).await);
        assert_eq!(call(&conn), (number, Some(42), false));
        assert_eq!(incoming_calls(&mut notices), [number]);
        // A second request does not replace the one that waits.
        assert!(conn.on_message(call_request(43)).await);
        assert_eq!(call(&conn), (number, Some(42), false));
        assert!(incoming_calls(&mut notices).is_empty());
        assert!(conn.close_voice_call().await);
        let _ = incoming_calls(&mut notices);
    }
    for (last, next) in [(i64::MAX - 1, Some(i64::MAX)), (i64::MAX, None), (-1, None)] {
        conn.voice_call_generation = last;
        assert!(conn.on_message(call_request(42)).await);
        assert_eq!(call(&conn), (next.unwrap_or(0), next.map(|_| 42), false), "after {last}");
        assert_eq!(incoming_calls(&mut notices), Vec::from_iter(next));
        conn.close_voice_call().await;
        let _ = incoming_calls(&mut notices);
    }
}

#[tokio::test]
async fn a_call_is_offered_only_where_there_can_be_one() {
    let server = server();
    for (index, (conn_type, can_call)) in [
        (AuthConnType::Remote, true),
        (AuthConnType::ViewCamera, true),
        (AuthConnType::FileTransfer, false),
        (AuthConnType::PortForward, false),
        (AuthConnType::Terminal, false),
    ]
    .into_iter()
    .enumerate()
    {
        for id in [42, 1, i64::MAX, 0, -1, i64::MIN] {
            let mut conn = session(&server, 6_500_001 + index as i32, conn_type).await;
            let (sender, mut notices) = mpsc::channel(8);
            conn.tx_to_cm = sender;
            conn.authorized = false;
            assert!(conn.on_message(call_request(id)).await);
            assert_eq!(call(&conn), (0, None, false), "before the login");
            conn.authorized = true;
            assert!(conn.on_message(call_request(id)).await);
            let offered = can_call && id > 0;
            assert_eq!(call(&conn), if offered { (1, Some(id), false) } else { (0, None, false) }, "{conn_type:?} {id}");
            assert_eq!(incoming_calls(&mut notices).len(), usize::from(offered));
        }
    }
}

#[tokio::test]
async fn a_call_that_the_owner_cannot_be_told_of_ends_the_connection() {
    let server = server();
    let mut conn = session(&server, 6_600_001, AuthConnType::Remote).await;
    let (sender, notices) = mpsc::channel(1);
    conn.tx_to_cm = sender;
    drop(notices);
    assert!(!conn.on_message(call_request(42)).await);
    assert_eq!(call(&conn), (0, None, false));
}
