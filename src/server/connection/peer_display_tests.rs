use super::session_type_tests::connection;
use super::*;

/// More displays than any computer that runs this test has.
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
        set: vec![display - 1, display],
        ..Default::default()
    });
    misc
}

#[tokio::test]
async fn a_request_for_a_vanished_display_does_not_end_the_session() {
    let (mut conn, _mailboxes, _peer) = connection(5_400_001).await;
    let remote = raii::AuthedConnID::published_for_test(5_400_001, AuthConnType::Remote);
    conn.authorized = true;
    conn.enter_registry(remote);
    conn.note_announced_displays(ANNOUNCED as usize);
    // A later, shorter list does not turn an earlier display into an invalid one.
    conn.note_announced_displays(1);

    for request in [refresh, switch, capture] {
        for (display, stays) in [(ANNOUNCED - 1, true), (ANNOUNCED, false), (-1, false)] {
            let mut message = Message::new();
            message.set_misc(request(display));
            assert_eq!(conn.on_message(message).await, stays, "{display}");
        }
    }
    assert_eq!(conn.display_idx, *display_service::PRIMARY_DISPLAY_IDX);
}

#[test]
fn a_display_is_present_vanished_or_invalid() {
    use PeerDisplay::*;
    for (raw, present, announced, expected) in [
        (0, 1, 1, Present(0)),
        // Plugged in, and its announcement is still on the way.
        (1, 2, 1, Present(1)),
        (1, 1, 2, Vanished),
        // The displays cannot be listed, or there are none.
        (0, 0, 1, Vanished),
        (2, 1, 2, Invalid),
        (0, 0, 0, Invalid),
        (-1, 1, 2, Invalid),
    ] {
        assert_eq!(PeerDisplay::resolve(raw, present, announced), expected);
    }
}
