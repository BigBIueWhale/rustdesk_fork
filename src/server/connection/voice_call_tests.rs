use super::session_type_tests::connection;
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
    let (mut conn, mailboxes, _peer) = connection(id).await;
    // The connection manager and the peer are not part of this test.
    drop(mailboxes);
    conn.server = Arc::downgrade(server);
    let host_end = conn.host_end.request();
    conn.authed_conn_id = Some(raii::AuthedConnID::published_for_test(id, conn_type, host_end));
    conn.confine_capabilities_to_conn_type(conn_type);
    conn.update_audio_subscriptions();
    conn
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
    assert_eq!((system_sound(), microphone()), ([true, true, false, false], nobody));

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
