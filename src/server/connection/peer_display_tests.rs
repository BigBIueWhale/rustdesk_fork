use super::session_type_tests::connection;
use super::*;
use crate::server::{GenericService, ServerPtr, Service};
use video_service::{OPTION_REFRESH, SHARED_VIDEO_TEST};

/// More displays than any computer that runs this test has. So the last ones have vanished, and in
/// the verifier VM none can be listed at all.
const ANNOUNCED: i32 = 40;

fn refresh(display: i32) -> Misc {
    let mut misc = Misc::new();
    misc.set_refresh_video_display(display);
    misc
}

fn switch(display: i32) -> Misc {
    let mut misc = Misc::new();
    misc.set_switch_display(SwitchDisplay {
        display,
        ..Default::default()
    });
    misc
}

fn capture(display: i32) -> Misc {
    let mut misc = Misc::new();
    misc.set_capture_displays(CaptureDisplays {
        set: vec![display],
        ..Default::default()
    });
    misc
}

async fn stays_after(conn: &mut Connection, request: Misc) -> bool {
    let mut message = Message::new();
    message.set_misc(request);
    conn.on_message(message).await
}

/// A server with services for the two last announced displays. Nothing captures.
fn server() -> (ServerPtr, GenericService, GenericService) {
    let service = |display: i32| {
        let name = video_service::get_service_name(VideoSource::Monitor, display as usize);
        GenericService::new(name, true)
    };
    let (first, second) = (service(ANNOUNCED - 2), service(ANNOUNCED - 1));
    let mut server = Server {
        connections: HashMap::new(),
        services: HashMap::new(),
        #[cfg(target_os = "linux")]
        camera_pool: Default::default(),
        #[cfg(target_os = "linux")]
        camera_connections: HashMap::new(),
        #[cfg(target_os = "linux")]
        retiring_camera_services: Vec::new(),
    };
    server.add_service(Box::new(first.clone()));
    server.add_service(Box::new(second.clone()));
    (Arc::new(RwLock::new(server)), first, second)
}

#[tokio::test]
async fn a_request_for_a_vanished_display_takes_effect_and_an_unknown_one_ends_the_session() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let id = 5_400_001;
    let (server, first, second) = server();
    let (mut conn, _mailboxes, _peer) = connection(id).await;
    let mut remote = raii::AuthedConnID::published_for_test(id, AuthConnType::Remote);
    remote.open_video_peer(None);
    conn.server = Arc::downgrade(&server);
    conn.authorized = true;
    conn.enter_registry(remote);
    conn.note_announced_displays(ANNOUNCED as usize);
    // A later, shorter list does not turn an earlier display into an unknown one.
    conn.note_announced_displays(1);

    assert!(stays_after(&mut conn, capture(ANNOUNCED - 1)).await);
    assert!(second.is_subed(id) && !first.is_subed(id));
    // The viewer shows nothing until this has made a key frame, and it does not ask again.
    second.set_option_bool(OPTION_REFRESH, false);
    assert!(stays_after(&mut conn, refresh(ANNOUNCED - 1)).await);
    assert!(second.is_option_true(OPTION_REFRESH));
    assert!(stays_after(&mut conn, refresh(ANNOUNCED - 2)).await);
    assert!(!first.is_option_true(OPTION_REFRESH), "nobody watches it");

    assert!(stays_after(&mut conn, switch(ANNOUNCED - 2)).await);
    assert!(first.is_subed(id));
    assert_eq!(conn.display_idx, ANNOUNCED as usize - 2);

    for request in [refresh, switch, capture] {
        for display in [ANNOUNCED, -1] {
            assert!(!stays_after(&mut conn, request(display)).await, "{display}");
        }
    }
}
