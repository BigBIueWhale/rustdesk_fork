use super::*;
use crate::server::connection::{control_egress_channel, ControlEgressReceiver};

fn viewer(service: &GenericService, id: i32) -> ControlEgressReceiver {
    let (sender, receiver) = control_egress_channel();
    service.on_subscribe(ConnInner::new(id, Some(sender), None));
    receiver
}

/// The viewer hears of each display that it watches, and of no other one.
#[test]
fn a_session_hears_why_its_displays_have_no_picture() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let (mine, others) = (3_000_001, 3_000_002);
    let mut server = crate::server::Server::without_services();
    let (fails, works) = (3_000, 3_001);
    let mut receivers = Vec::new();
    for display in [fails, works] {
        let service = GenericService::new(get_service_name(VideoSource::Monitor, display), true);
        receivers.push(viewer(&service, mine));
        server.services.insert(service.name(), Box::new(service));
    }
    let watched = |server: &Server, viewer| watched_displays(server, VideoSource::Monitor, viewer);
    assert_eq!(watched(&server, mine), HashMap::from([(fails, None), (works, None)]), "nothing is known of them");
    let name = |display| get_service_name(VideoSource::Monitor, display);
    let capture = |display, result: ResultType<()>| {
        capture_health::watch(&name(display), || {
            capture_health::works(&name(display));
            assert!(capture_health::missing(&name(display)).is_none());
            if result.is_err() {
                capture_health::cannot(&name(display), "RustDesk gets no picture".to_owned());
            }
            result
        })
    };
    capture(works, Ok(())).unwrap();
    capture(fails, Err(anyhow!("refused"))).unwrap_err();
    let reason = Some("RustDesk gets no picture".to_owned());
    assert_eq!(watched(&server, mine), HashMap::from([(fails, reason), (works, None)]));
    assert!(watched(&server, others).is_empty());
    assert!(watched_displays(&server, VideoSource::Camera(0), mine).is_empty());
}

#[test]
fn only_a_camera_without_a_picture_is_silent() {
    use std::io::ErrorKind::{NotConnected, TimedOut};
    let camera = VideoSource::Camera(1);
    for (source, result, is_silent) in [
        (camera, Err(TimedOut), true),
        // A still image, or a closed shutter.
        (camera, Err(WouldBlock), false),
        (camera, Err(NotConnected), false),
        (camera, Ok(()), false),
        (VideoSource::Monitor, Err(TimedOut), false),
    ] {
        assert_eq!(is_silent_camera(source, &result.map_err(std::io::Error::from)), is_silent, "{source:?} {result:?}");
    }
}

/// The service itself, with a display that does not exist. Every try fails, and at once.
#[test]
fn a_display_that_cannot_be_captured_is_told_by_its_service() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let service = new(VideoSource::Monitor, 3_002, None);
    let _receiver = viewer(&service, 3_000_003);
    let begun = Instant::now();
    while capture_health::missing(&service.name()).is_none() {
        assert!(begun.elapsed() < Duration::from_secs(30), "nobody is told");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(begun.elapsed() >= Duration::from_millis(2_900), "{:?}", begun.elapsed());
    service.stop();
    service.join();
}

/// The question of a viewer who comes is answered with the first try. Before, it ended each wait after it as well.
#[test]
fn a_display_without_memory_is_tried_again_when_somebody_asks_and_not_all_the_time() {
    let service = GenericService::new("no-memory-test".into(), true);
    let _first = viewer(&service, 1);
    service.set_option_bool(OPTION_REFRESH, true);
    let begun = Instant::now();
    let asks = std::thread::spawn({
        let service = service.clone();
        move || {
            std::thread::sleep(Duration::from_millis(800));
            service.set_option_bool(OPTION_REFRESH, true);
        }
    });
    let text = Mutex::new(None);
    capture_health::watch("no-memory-test", || {
        wait_for_memory(&service, 1);
        *text.lock().unwrap() = capture_health::missing("no-memory-test");
        Ok(())
    }).unwrap();
    let waited = begun.elapsed();
    asks.join().unwrap();
    assert!(waited >= Duration::from_millis(800) && waited < Duration::from_secs(4), "{waited:?}");
    let text = text.into_inner().unwrap().expect("the reason");
    assert!(text.starts_with("There is not enough memory to show display {2}."), "{text}");
}
