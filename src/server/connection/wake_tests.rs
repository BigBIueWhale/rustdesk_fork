use super::{
    session_type_tests::{connection, next_message},
    *,
};
use hbb_common::wake::HardwareAddress;

fn request() -> Message {
    crate::client::wake::request(&[HardwareAddress::from_bytes(&[2, 0, 0, 0, 0, 1]).unwrap()])
}

async fn answer_to(message: Message, id: i32) -> LoginResponse {
    let (mut host, _mailboxes, mut viewer) = connection(id).await;
    let (goes_on, answer) = tokio::join!(host.on_message(message), next_message(&mut viewer));
    assert!(!goes_on && !host.authorized, "no session begins");
    match answer.unwrap().union {
        Some(message::Union::LoginResponse(response)) => response,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_viewer_has_another_computer_woken_instead_of_a_session() {
    let answer = answer_to(request(), 91_001).await;
    // Whether there is a network here is for the test computer to say.
    assert!(answer.has_computer_woken());

    let mut empty = request();
    empty.mut_login_request().mut_wake_computer().addresses.clear();
    assert!(!answer_to(empty, 91_002).await.computer_woken().problem.is_empty());
}

#[tokio::test]
async fn an_older_version_refuses_it_before_a_session_begins() {
    // What such a version sees.
    let mut message = request();
    message.mut_login_request().union = None;
    assert!(answer_to(message, 91_003).await.has_error());
    // And one that did not look at the first number yet.
    let login = request().login_request().clone();
    assert!(!hbb_common::is_direct_address(&login.username));
}
