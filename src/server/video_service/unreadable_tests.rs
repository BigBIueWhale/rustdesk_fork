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
    tell_unreadable(&service, &failure());
    assert_eq!(heard(&mut first).as_deref(), Some(text));

    let mut second = viewer(&service, 2);
    tell_unreadable(&service, &failure());
    assert_eq!(heard(&mut second).as_deref(), Some(text));
    assert_eq!(heard(&mut first), None);
}
