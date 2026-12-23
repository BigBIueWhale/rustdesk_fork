//! What a viewer gets of the clip that is on this computer, and how old its own one is here.

use super::session_type_tests::{connection, next_message};
use super::*;
use crate::clipboard::age::testing;
use hbb_common::tcp::FramedStream;

const MINUTE: u64 = 60_000;

/// A session of remote control that has begun ten minutes ago, and may have everything but files.
async fn session(id: i32) -> (Connection, FramedStream) {
    let (mut conn, mailboxes, peer) = connection(id).await;
    drop(mailboxes);
    conn.authorized = true;
    conn.enter_registry(raii::AuthedConnID::published_for_test(id, AuthConnType::Remote));
    conn.confine_capabilities_to_conn_type(AuthConnType::Remote);
    conn.lr.version = "1.4.7".to_owned();
    (conn.clipboard, conn.file, conn.keyboard) = (true, true, true);
    (conn.enable_file_transfer, conn.services_subed) = (false, true);
    conn.login_time = age::announced(Some(&ClipAge { at_least: 10 * MINUTE, at_most: Some(10 * MINUTE), ..Default::default() }));
    (conn, peer)
}

async fn switch_files(conn: &mut Connection, on: bool) {
    let value = if on { BoolOption::Yes } else { BoolOption::No };
    conn.update_options(&OptionMessage { enable_file_transfer: value.into(), ..Default::default() }).await.unwrap();
}

/// The age of the copy that the viewer hears of.
async fn announced(peer: &mut FramedStream) -> Option<ClipAge> {
    while let Some(message) = next_message(peer).await {
        if let Some(age) = wire::age_of_copy(&message) { return age; }
    }
    None
}

#[tokio::test]
async fn files_from_the_time_without_file_copying_come_when_it_is_switched_on() {
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let (mut conn, mut peer) = session(6_300_001).await;
    // Copied before the session: the viewer has decided about that at the login.
    testing::copied(20 * MINUTE as i64);
    switch_files(&mut conn, true).await;
    assert!(announced(&mut peer).await.is_none());
    switch_files(&mut conn, false).await;
    // Copied during the session.
    testing::copied(5 * MINUTE as i64);
    switch_files(&mut conn, true).await;
    let age = announced(&mut peer).await.expect("the viewer hears of the files");
    assert!((5 * MINUTE..6 * MINUTE).contains(&age.at_most.unwrap()));
    // It has them now, and at the login it asks for itself.
    switch_files(&mut conn, true).await;
    switch_files(&mut conn, false).await;
    conn.services_subed = false;
    switch_files(&mut conn, true).await;
    assert!(announced(&mut peer).await.is_none());
}

/// With several people logged in at a Windows host, the user first chooses a session. The viewer asks before that, and
/// "nothing" would make it send its older clip.
#[tokio::test]
async fn a_question_waits_until_the_services_have_begun() {
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let id = 6_300_003;
    let (mut conn, mut peer) = session(id).await;
    conn.services_subed = false;
    testing::copied(20 * MINUTE as i64);
    let wanted = wire::news(clipboard_news::Kind::Wanted);
    assert!(conn.on_message(wanted).await);
    assert!(next_message(&mut peer).await.is_none());
    conn.begin_monitor_services().await;
    let age = announced(&mut peer).await.expect("the clip is announced");
    assert!((20 * MINUTE..21 * MINUTE).contains(&age.at_most.unwrap()));
    #[cfg(not(target_os = "windows"))]
    assert!(crate::server::clipboard_service::is_asked_by(id));
    #[cfg(target_os = "windows")]
    assert!(conn.wants_clip);
    // Once is enough.
    conn.begin_monitor_services().await;
    assert!(next_message(&mut peer).await.is_none());
}

/// An earlier clip can still be on its way, and the age of that one does not hold for new files.
#[tokio::test]
async fn new_files_are_announced_and_an_answer_is_not() {
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let id = 6_300_004;
    let (mut conn, mut peer) = session(id).await;
    conn.enable_file_transfer = true;
    let files = crate::clipboard_file::unix_file_clip::get_format_list();
    crate::server::clipboard_service::files_answer(id);
    for is_answer in [true, false] {
        conn.handle_file_clip(files.clone()).await;
        let mut message = next_message(&mut peer).await.unwrap();
        if !is_answer {
            assert!(wire::age_of_copy(&message).unwrap().is_none());
            message = next_message(&mut peer).await.unwrap();
        }
        assert!(wire::brings_copy(&message), "{message:?}");
    }
}

#[tokio::test]
async fn a_clip_is_as_old_as_its_announcement_however_long_it_takes() {
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let (mut conn, _peer) = session(6_300_002).await;
    let clip = || {
        let mut message = Message::new();
        message.set_multi_clipboards(MultiClipboards { clipboards: vec![Clipboard { content: b"home".to_vec().into(),
            ..Default::default() }], ..Default::default() });
        message
    };
    testing::nothing();
    let told = ClipAge { at_least: 60 * MINUTE, at_most: Some(60 * MINUTE), ..Default::default() };
    for (news, age) in [(wire::news(clipboard_news::Kind::Copied), 0), (wire::news_of_copy(told), 60 * MINUTE)] {
        conn.note_announced_copy(&news);
        time::sleep(Duration::from_millis(400)).await;
        assert!(conn.on_message(clip()).await);
        let here = age::of_clip().unwrap();
        assert!((age + 400..age + MINUTE).contains(&here.at_least), "{here:?}");
    }
    // An earlier viewer announces nothing.
    assert!(conn.on_message(clip()).await);
    assert!(age::of_clip().unwrap().at_least < 400);
}

/// A locked computer keeps its clipboard closed to everybody, and nobody sits there. The viewer's question waits
/// until it opens, unless the viewer has copied something newer itself.
#[cfg(target_os = "windows")]
#[tokio::test]
async fn a_question_waits_for_a_closed_clipboard() {
    let (mut conn, mut peer) = session(6_300_010).await;
    testing::copied(20 * MINUTE as i64);
    let mut queue = conn.start_cm_ipc_para.take().unwrap().rx_to_cm;
    let mut asked = move || {
        std::iter::from_fn(|| queue.try_recv().ok()).filter(|data| matches!(data, ipc::Data::AnnounceCopiedFiles)).count()
    };
    assert!(conn.on_message(wire::news(clipboard_news::Kind::Wanted)).await);
    assert_eq!(asked(), 1);
    conn.look_again().await;
    assert_eq!(asked(), 0, "nothing is closed");
    for _ in 0..3 {
        conn.on_clipboard_closed();
        conn.on_clipboard_closed();
        conn.look_again().await;
        conn.look_again().await;
        assert_eq!(asked(), 1);
    }
    // The viewer has heard how old the clip is, and nothing that would make it send its own.
    assert!(announced(&mut peer).await.is_some());
    assert!(next_message(&mut peer).await.is_none());
    assert!(conn.wants_clip);
    // Something newer comes from the viewer. It wants nothing older any more.
    conn.on_clipboard_closed();
    let mut message = Message::new();
    message.set_multi_clipboards(MultiClipboards { clipboards: vec![Clipboard { content: b"home".to_vec().into(),
        ..Default::default() }], ..Default::default() });
    assert!(conn.on_message(message).await);
    conn.look_again().await;
    assert_eq!((asked(), conn.wants_clip), (0, false));
}
