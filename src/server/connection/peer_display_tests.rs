use super::session_type_tests::connection;
use super::*;
use crate::server::{capture_health, GenericService, ServerPtr, Service};
use std::sync::atomic::AtomicBool;
use video_service::{OPTION_KEY_FRAME, OPTION_REFRESH, SHARED_VIDEO_TEST};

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

/// A server with services for a display and the next one. Nothing captures.
pub(super) fn server(display: i32) -> (ServerPtr, GenericService, GenericService) {
    let service = |display: i32| {
        let name = video_service::get_service_name(VideoSource::Monitor, display as usize);
        GenericService::new(name, true)
    };
    let (first, second) = (service(display), service(display + 1));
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
    let (server, first, second) = server(ANNOUNCED - 2);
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
    // If only this viewer has lost a frame, the capture goes on for the others.
    second.set_option_bool(OPTION_REFRESH, false);
    for display in [ANNOUNCED - 1, ANNOUNCED - 2] {
        assert!(conn.ask_for_key_frame(display as usize));
    }
    assert!(second.is_option_true(OPTION_KEY_FRAME) && !second.is_option_true(OPTION_REFRESH));
    assert!(!first.is_option_true(OPTION_KEY_FRAME));

    assert!(stays_after(&mut conn, switch(ANNOUNCED - 2)).await);
    assert!(first.is_subed(id));
    assert_eq!(conn.display_idx, ANNOUNCED as usize - 2);

    for request in [refresh, switch, capture] {
        for display in [ANNOUNCED, -1] {
            assert!(!stays_after(&mut conn, request(display)).await, "{display}");
        }
    }
}

/// A capture of `name` that works or fails, as `fails` says, until this is dropped.
pub(super) struct Capture {
    fails: Arc<AtomicBool>,
    ends: Arc<AtomicBool>,
    name: String,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Capture {
    pub(super) fn new(name: String) -> Self {
        let (fails, ends) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let thread = std::thread::spawn({
            let (fails, ends, name) = (fails.clone(), ends.clone(), name.clone());
            move || {
                capture_health::watch(&name, || {
                    while !ends.load(Ordering::SeqCst) {
                        if fails.load(Ordering::SeqCst) {
                            capture_health::cannot(&name, "RustDesk gets no picture".to_owned());
                        } else {
                            capture_health::works(&name);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Ok(())
                }).unwrap()
            }
        });
        Self { fails, ends, name, thread: Some(thread) }
    }

    pub(super) fn fails(&self, fails: bool) {
        self.fails.store(fails, Ordering::SeqCst);
        while capture_health::missing(&self.name).is_some() != fails {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.ends.store(true, Ordering::SeqCst);
        self.thread.take().map(std::thread::JoinHandle::join);
    }
}

/// Before, the host understood it the wrong way round: it left out all displays but these.
#[tokio::test]
async fn a_viewer_in_the_background_gets_no_pictures_and_what_it_leaves_goes_on_for_others() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let id = 5_400_006;
    let (server, first, second) = server(ANNOUNCED - 2);
    let (mut conn, _mailboxes, _peer) = connection(id).await;
    let mut remote = raii::AuthedConnID::published_for_test(id, AuthConnType::Remote);
    remote.open_video_peer(None);
    conn.server = Arc::downgrade(&server);
    conn.authorized = true;
    conn.enter_registry(remote);
    conn.note_announced_displays(ANNOUNCED as usize);
    let another = 5_400_007;
    first.on_subscribe(ConnInner::new(another, None, None));
    let (one, other) = (ANNOUNCED - 2, ANNOUNCED - 1);
    let rests = |displays: &[i32]| crate::client::DisplaySelectionCommand::no_capture_message(displays).take_misc();
    for (leaves, stays) in [(vec![one], [false, true]), (vec![other], [true, false]), (vec![one, other], [false, false])] {
        let both = CaptureDisplays { set: vec![one, other], ..Default::default() };
        let mut misc = Misc::new();
        misc.set_capture_displays(both);
        assert!(stays_after(&mut conn, misc).await);
        assert!(first.is_subed(id) && second.is_subed(id));
        // The second time it has left them already.
        for _ in 0..2 {
            assert!(stays_after(&mut conn, rests(&leaves)).await);
            assert_eq!([first.is_subed(id), second.is_subed(id)], stays, "{leaves:?}");
        }
        assert!(first.is_subed(another));
    }
}

/// Before, each question of a decoder began the capture anew for everybody who watched.
#[tokio::test]
async fn a_viewer_that_lacks_a_picture_costs_the_others_no_new_capture_while_it_works() {
    use super::session_type_tests::next_message;
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let id = 5_400_005;
    let (server, first, second) = server(ANNOUNCED - 2);
    let (mut conn, _mailboxes, mut peer) = connection(id).await;
    let mut remote = raii::AuthedConnID::published_for_test(id, AuthConnType::Remote);
    remote.open_video_peer(None);
    conn.server = Arc::downgrade(&server);
    conn.authorized = true;
    conn.enter_registry(remote);
    conn.note_announced_displays(ANNOUNCED as usize);
    let display = ANNOUNCED - 1;
    assert!(stays_after(&mut conn, capture(display)).await);
    while next_message(&mut peer).await.is_some() {}
    let needs = |display| {
        let mut misc = Misc::new();
        misc.set_needs_key_frame(display);
        misc
    };
    // Whether a key frame and whether a new capture is wanted since the last time.
    let wanted = || [OPTION_KEY_FRAME, OPTION_REFRESH].map(|option| {
        let is_wanted = second.is_option_true(option);
        second.set_option_bool(option, false);
        is_wanted
    });
    let works = Capture::new(second.name());
    works.fails(false);
    wanted();
    assert!(stays_after(&mut conn, needs(display)).await);
    assert_eq!(wanted(), [true, false]);
    // The wish of the user has its whole effect.
    assert!(stays_after(&mut conn, refresh(display)).await);
    assert_eq!(wanted(), [false, true]);
    // Nobody watches this one.
    assert!(stays_after(&mut conn, needs(display - 1)).await);
    assert!(!first.is_option_true(OPTION_KEY_FRAME) && !first.is_option_true(OPTION_REFRESH));

    // It fails. The viewer is told once, and its question begins the capture anew.
    works.fails(true);
    for told in [true, false] {
        assert!(conn.tell_missing_displays().await);
        let message = next_message(&mut peer).await;
        assert_eq!(message.map(|message| (message.message_box().display, message.message_box().text.clone())),
            told.then(|| (display as u32 + 1, "RustDesk gets no picture".to_owned())));
    }
    assert_eq!(wanted(), [false, false]);
    time::sleep(Duration::from_millis(600)).await;
    assert!(stays_after(&mut conn, needs(display)).await);
    assert_eq!(wanted(), [false, true]);
    // Who asks has perhaps not heard why.
    assert!(conn.tell_missing_displays().await);
    assert!(next_message(&mut peer).await.is_some());

    // It works again. The line of this viewer stands still, so no picture gets through, and the others are spared.
    works.fails(false);
    let mut pictures = 0;
    for _ in 0..5 {
        assert!(conn.tell_missing_displays().await);
        let [key_frame, anew] = wanted();
        assert!(!anew);
        pictures += usize::from(key_frame);
    }
    assert_eq!(pictures, 1);

    // It can decode nothing that the host sends, so no picture helps.
    let none = OptionMessage { supported_decoding: Some(SupportedDecoding::default()).into(), ..Default::default() };
    conn.video_peer_mut().unwrap().apply_options(&none, Instant::now());
    assert!(!conn.video_peer().unwrap().is_served());
    assert!(stays_after(&mut conn, needs(display)).await);
    assert_eq!(wanted(), [false, false]);
    assert!(!stays_after(&mut conn, needs(ANNOUNCED)).await);
}

/// The main monitor was the second one, and then it was unplugged. The host went on naming the second one, and no viewer
/// could control it any more until its server process ended.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn each_login_begins_with_the_main_display_of_the_list_that_it_gets() {
    use super::{host_end_tests::*, session_type_tests::next_message};
    use display_service::TEST_DISPLAYS;
    use scrap::wayland::Display;

    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let _credential = CREDENTIAL_TEST.lock().unwrap_or_else(|error| error.into_inner());
    put_in_force(0x73);
    renew_lease();
    let (server, first, second) = server(0);
    let logins = [
        (5_400_002, vec![Display::for_test(-1280, false), Display::for_test(0, true)], 1),
        (5_400_003, vec![Display::for_test(0, true)], 0),
        (5_400_004, vec![Display::for_test(0, true), Display::for_test(1280, false)], 0),
    ];
    for (id, displays, main) in logins {
        let count = displays.len();
        *TEST_DISPLAYS.lock().unwrap() = Some(displays);
        let (mut conn, _mailboxes, mut viewer) = connection(id).await;
        conn.server = Arc::downgrade(&server);
        // The real one needs an X server.
        let completion = Arc::new(InputWorkerCompletion::new());
        completion.complete(true);
        conn.input_worker = Some(InputWorker { execution: Default::default(), completion });
        let is_in = conn.send_logon_response_and_keep_alive().await.is_some();
        *TEST_DISPLAYS.lock().unwrap() = None;
        assert!(is_in);
        let answer = next_message(&mut viewer).await.expect("an answer");
        let peer_info = answer.login_response().peer_info();
        assert_eq!((peer_info.displays.len(), peer_info.current_display), (count, main));
        assert_eq!(conn.display_idx, main as usize);
        assert_eq!((first.is_subed(id), second.is_subed(id)), (main == 0, main == 1));
    }
}
