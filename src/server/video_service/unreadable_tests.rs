use super::*;
use crate::server::connection::{control_egress_channel, ControlEgressItem, ControlEgressReceiver};
use hbb_common::futures::FutureExt;

fn viewer(service: &GenericService, id: i32) -> ControlEgressReceiver {
    let (sender, receiver) = control_egress_channel();
    service.on_subscribe(ConnInner::new(id, Some(sender), None));
    receiver
}

fn heard(viewer: &mut ControlEgressReceiver) -> Option<String> {
    match viewer.recv().now_or_never()?? {
        ControlEgressItem::Message(message) => Some(message.message_box().text.clone()),
        _ => panic!("the way to the viewer is broken"),
    }
}

#[test]
fn who_never_had_a_picture_is_told_why_and_only_once() {
    let service = GenericService::new("unreadable-test".into(), true);
    let failure = || std::io::Error::new(std::io::ErrorKind::Unsupported, "gets no picture");
    let text = "Keyboard, mouse, files and terminal work, but RustDesk gets no picture";

    let mut first = viewer(&service, 1);
    tell_unreadable(&service, 0, &failure());
    assert_eq!(heard(&mut first).as_deref(), Some(text));

    let mut second = viewer(&service, 2);
    tell_unreadable(&service, 0, &failure());
    assert_eq!(heard(&mut second).as_deref(), Some(text));
    assert_eq!(heard(&mut first), None);
}

/// The question of a viewer who comes is answered with the first try. Before, it ended each wait after it as well.
#[test]
fn a_display_without_memory_is_tried_again_when_somebody_asks_and_not_all_the_time() {
    let service = GenericService::new("no-memory-test".into(), true);
    let mut first = viewer(&service, 1);
    service.set_option_bool(OPTION_REFRESH, true);
    let begun = Instant::now();
    let asks = std::thread::spawn({
        let service = service.clone();
        move || {
            std::thread::sleep(Duration::from_millis(800));
            service.set_option_bool(OPTION_REFRESH, true);
        }
    });
    wait_for_memory(&service, 1);
    let waited = begun.elapsed();
    asks.join().unwrap();
    assert!(waited >= Duration::from_millis(800) && waited < Duration::from_secs(4), "{waited:?}");
    let text = heard(&mut first).unwrap();
    assert!(text.starts_with("There is not enough memory to show display {2}."), "{text}");
}
