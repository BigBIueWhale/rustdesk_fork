use super::*;
use crate::viewer_pipeline_smoke_tests::ViewerPipelineUi;
use hbb_common::{cpace::{run_initiator, run_responder}, tokio::net::{TcpListener, TcpStream}};

struct Call {
    remote: Remote<ViewerPipelineUi>,
    viewer: Stream,
    peer: Stream,
}

impl Call {
    async fn new() -> Self {
        let handler = Session::<ViewerPipelineUi>::default();
        handler.lc.write().unwrap().version = hbb_common::get_version_number("1.4.7");
        let (sender, receiver) = client::viewer_command_channel();
        let (_, refresh) = viewer_video_refresh_channel();
        let mut remote = Remote::new(handler, receiver, sender, refresh);
        remote.is_connected = true;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (client, accepted) = tokio::join!(TcpStream::connect(address), listener.accept());
        let mut viewer = Stream::from(client.unwrap(), address);
        let (mut peer, _) = accepted.unwrap();
        let (initiator, responder) = tokio::join!(
            run_initiator(viewer.as_framed_tcp_mut().unwrap(), "voice-call-test"),
            run_responder(&mut peer, "voice-call-test")
        );
        viewer.set_session_keys(initiator.unwrap());
        Self { remote, viewer, peer: Stream::keyed(peer, address, responder.unwrap()) }
    }

    async fn press(&mut self, button: Data) {
        assert!(self.remote.handle_msg_from_ui(button, &mut self.viewer).await);
    }

    async fn hear(&mut self, message: Message) {
        let bytes = message.write_to_bytes().unwrap();
        assert!(self.remote.handle_msg_from_peer(&bytes, std::time::Instant::now(), &mut self.viewer, None).await);
    }

    /// The number of the request that waits for an answer.
    fn waiting(&self) -> Option<i64> {
        self.remote.voice_call_request_timestamp.map(NonZeroI64::get)
    }

    fn told(&self) -> Vec<String> {
        self.remote.handler.ui_handler.take_voice_events()
    }

    /// What the host was sent: the number of a request, or None for the end of a call.
    async fn sent(&mut self) -> Vec<Option<i64>> {
        self.viewer.flush_writer().await.unwrap();
        let mut sent = Vec::new();
        while let Some(bytes) = self.peer.next_timeout(50).await {
            if let Some(message::Union::VoiceCallRequest(request)) =
                Message::parse_from_bytes(&bytes.unwrap()).unwrap().union
            {
                sent.push(request.is_connect.then_some(request.req_timestamp));
            }
        }
        sent
    }

    async fn end(mut self) {
        self.remote.shutdown_workers().await;
    }
}

use crate::client::new_voice_call_response as answer;

#[tokio::test]
async fn only_the_answer_to_the_waiting_request_counts_and_only_once() {
    for accepted in [true, false] {
        let mut call = Call::new().await;
        call.press(Data::NewVoiceCall).await;
        let id = call.waiting().unwrap();
        assert_eq!(call.sent().await, [Some(id)]);
        // A second press does not replace the request.
        call.press(Data::NewVoiceCall).await;
        for other in [0, -1, i64::MIN, i64::MAX, id - 1, id + 1] {
            for accepted in [true, false] {
                call.hear(answer(other, accepted)).await;
            }
        }
        assert_eq!((call.waiting(), call.sent().await), (Some(id), vec![]));
        assert_eq!(call.told(), ["waiting"]);

        call.hear(answer(id, accepted)).await;
        assert_eq!(call.waiting(), None);
        assert_eq!(call.remote.voice_call_audio.is_some(), accepted);
        assert_eq!(call.told(), [if accepted { "started" } else { "closed: " }]);
        for accepted in [true, false] {
            call.hear(answer(id, accepted)).await;
        }
        // During a call there is no second one.
        if accepted { call.press(Data::NewVoiceCall).await; }
        assert_eq!(call.remote.voice_call_audio.is_some(), accepted);
        assert!(call.told().is_empty() && call.sent().await.is_empty());
        call.end().await;
    }
}

#[tokio::test]
async fn an_answer_after_the_end_of_a_request_starts_no_microphone() {
    for by_host in [true, false] {
        for accepted in [true, false] {
            let mut call = Call::new().await;
            call.press(Data::NewVoiceCall).await;
            let first = call.waiting().unwrap();
            if by_host {
                call.hear(new_voice_call_close()).await;
            } else {
                call.press(Data::CloseVoiceCall).await;
            }
            assert_eq!(call.waiting(), None);
            let closed = if by_host { "closed: " } else { "closed: Closed manually by the peer" };
            assert_eq!(call.told(), ["waiting", closed]);
            call.hear(answer(first, true)).await;
            assert!(call.remote.voice_call_audio.is_none() && call.told().is_empty());

            // The next request has a number of its own, so a late answer cannot be taken for its answer.
            call.press(Data::NewVoiceCall).await;
            let second = call.waiting().unwrap();
            assert_ne!(first, second);
            call.hear(answer(first, true)).await;
            assert_eq!((call.waiting(), call.told()), (Some(second), vec!["waiting".to_owned()]));
            call.hear(answer(second, accepted)).await;
            assert_eq!(call.remote.voice_call_audio.is_some(), accepted);
            let close = if by_host { vec![] } else { vec![None] };
            assert_eq!(call.sent().await, [vec![Some(first)], close, vec![Some(second)]].concat());
            call.end().await;
        }
    }
}

#[tokio::test]
async fn the_host_ends_an_open_call_and_its_microphone() {
    let mut call = Call::new().await;
    // Without a call there is nothing to end.
    call.hear(new_voice_call_close()).await;
    assert!(call.told().is_empty());
    call.press(Data::NewVoiceCall).await;
    let id = call.waiting().unwrap();
    call.hear(answer(id, true)).await;
    assert!(call.remote.voice_call_audio.is_some());
    call.hear(new_voice_call_close()).await;
    assert!(call.remote.voice_call_audio.is_none());
    assert_eq!(call.told(), ["waiting", "started", "closed: "]);
    call.end().await;
}
