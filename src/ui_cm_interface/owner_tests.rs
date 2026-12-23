//! What the connection manager does for one connection must never reach another one, also when the other has the same
//! number, comes at the same moment, or has just ended.

use super::*;
use crate::ipc;

fn client(id: i32, peer: &str, conn_type: ipc::CmAuthConnType) -> (Client, CmEgressReceiver) {
    let (tx, receiver) = cm_egress_channel();
    (Client {
        id,
        registry_generation: 0,
        authorized: true,
        disconnected: false,
        duration: CmConnectionDuration::Finished(Some(std::time::Duration::ZERO)),
        is_file_transfer: conn_type == ipc::CmAuthConnType::FileTransfer,
        is_view_camera: conn_type == ipc::CmAuthConnType::ViewCamera,
        is_terminal: conn_type == ipc::CmAuthConnType::Terminal,
        only_shown: false,
        port_forward: String::new(),
        conn_type,
        name: peer.to_owned(),
        peer_id: peer.to_owned(),
        keyboard: true,
        clipboard: true,
        audio: true,
        file: true,
        privacy_mode: false,
        in_voice_call: false,
        incoming_voice_call: false,
        voice_call_id: 0,
        last_voice_call_id: 0,
        source_generation: 0,
        cm_auth_token: "synthetic-owned-chat".to_owned(),
        tx,
    }, receiver)
}

fn admit(client: &mut Client, source: u64) -> CmClientOwner {
    CLIENTS.write().unwrap().admit(client, source).unwrap().0
}

fn texts(receiver: &mut CmEgressReceiver) -> Vec<String> {
    let mut messages = Vec::new();
    while let Some(item) = receiver.take_next().expect("healthy CM mailbox") {
        match item {
            CmEgressItem::Data(ipc::Data::ChatMessage { text }) => messages.push(text),
            _ => panic!("unexpected CM chat output"),
        }
    }
    messages
}

#[test]
fn cm_chat_current_owners_keep_payloads_and_session_types() {
    *CLIENTS.write().unwrap() = CmClientRegistry::default();
    for (index, conn_type) in [ipc::CmAuthConnType::Remote, ipc::CmAuthConnType::FileTransfer,
        ipc::CmAuthConnType::ViewCamera, ipc::CmAuthConnType::Terminal,
        ipc::CmAuthConnType::PortForward].into_iter().enumerate()
    {
        let (mut client, mut receiver) = client(7 + index as i32, "peer", conn_type);
        let owner = admit(&mut client, 1);
        assert!(owner.generation > 0);
        for text in ["  exact text  ", "unicode \u{05e9}\u{05dc}\u{05d5}\u{05dd}\nnext line"] {
            send_chat(owner.id, owner.generation, text.to_owned());
        }
        assert_eq!(texts(&mut receiver), ["  exact text  ", "unicode \u{05e9}\u{05dc}\u{05d5}\u{05dd}\nnext line"]);
        let registry = CLIENTS.read().unwrap();
        assert!(registry.is_current(owner));
        assert_eq!(registry.clients[&owner.id].conn_type, conn_type);
        assert!(!registry.clients[&owner.id].disconnected);
    }
}

#[test]
fn cm_chat_requires_current_owner_during_admission_and_reuse() {
    *CLIENTS.write().unwrap() = CmClientRegistry::default();
    let (mut first, mut first_receiver) = client(7, "first-peer", ipc::CmAuthConnType::Remote);
    let first_owner = admit(&mut first, 1);
    for generation in [0, -1, first_owner.generation + 1] {
        send_chat(7, generation, "invalid-generation".to_owned());
    }
    send_chat(7, first_owner.generation, "fresh-first".to_owned());
    assert_eq!(texts(&mut first_receiver), ["fresh-first"]);

    let (mut replacement, mut replacement_receiver) = client(7, "replacement-peer", ipc::CmAuthConnType::Remote);
    let pending = CLIENTS.write().unwrap().prepare_admission(&mut replacement, 2).unwrap();
    send_chat(7, first_owner.generation, "pending-admission".to_owned());
    assert!(texts(&mut first_receiver).is_empty());
    CLIENTS.write().unwrap().abort_admission(pending);
    send_chat(7, first_owner.generation, "after-abort".to_owned());
    assert_eq!(texts(&mut first_receiver), ["after-abort"]);

    assert!(CLIENTS.write().unwrap().retire(first_owner, false));
    send_chat(7, first_owner.generation, "disconnected".to_owned());
    assert!(texts(&mut first_receiver).is_empty());
    let replacement_owner = admit(&mut replacement, 3);
    assert!(replacement_owner.generation > first_owner.generation);
    send_chat(7, first_owner.generation, "stale-first".to_owned());
    send_chat(7, replacement_owner.generation, "fresh-replacement".to_owned());
    assert_eq!(texts(&mut replacement_receiver), ["fresh-replacement"]);
    send_chat(404, replacement_owner.generation, "missing-id".to_owned());
    assert!(texts(&mut replacement_receiver).is_empty());
    assert!(texts(&mut first_receiver).is_empty());
}

#[test]
fn cm_chat_delayed_command_refuses_after_registry_replacement() {
    *CLIENTS.write().unwrap() = CmClientRegistry::default();
    let (mut first, mut first_receiver) = client(7, "first-peer", ipc::CmAuthConnType::Remote);
    let first_owner = admit(&mut first, 1);
    let (mut replacement, mut replacement_receiver) = client(7, "replacement-peer", ipc::CmAuthConnType::Remote);
    let mut registry = CLIENTS.write().unwrap();
    let (ready, started) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        ready.send(()).unwrap();
        send_chat(first_owner.id, first_owner.generation, "delayed-first".to_owned());
    });
    started.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
    let replacement_owner = registry.admit(&mut replacement, 2).unwrap().0;
    drop(registry);
    worker.join().unwrap();
    send_chat(7, replacement_owner.generation, "fresh-after-delay".to_owned());
    let old = texts(&mut first_receiver);
    let fresh = texts(&mut replacement_receiver);
    assert!(old.is_empty());
    assert_eq!(fresh, ["fresh-after-delay"]);
}

// Closing, and removing from the history.

fn closes(receiver: &mut CmEgressReceiver) -> usize {
    let mut count = 0;
    while let Some(item) = receiver.take_next().expect("healthy CM mailbox") {
        assert!(matches!(item, CmEgressItem::Data(Data::Close)));
        count += 1;
    }
    count
}

fn present(owner: CmClientOwner) -> bool {
    CLIENTS.read().unwrap().record_is_current(owner)
}

#[test]
fn cm_disconnect_result_matches_queue_admission() {
    for case in ["missing", "wrong-generation", "pending", "disconnected", "reused",
        "receiver-gone", "saturated", "accepted"]
    {
        *CLIENTS.write().unwrap() = CmClientRegistry::default();
        let (mut current, receiver) = client(7, "first", ipc::CmAuthConnType::Remote);
        let mut receiver = Some(receiver);
        if case == "saturated" {
            let (sender, limited_receiver) = cm_egress_channel_with_limits(
                CmEgressLimits { max_messages: 0, ..CM_EGRESS_LIMITS });
            current.tx = sender;
            receiver = Some(limited_receiver);
        }
        let owner = admit(&mut current, 1);
        let (mut replacement, mut replacement_receiver) = client(7, "replacement", ipc::CmAuthConnType::Remote);
        let pending = if case == "pending" {
            Some(CLIENTS.write().unwrap().prepare_admission(&mut replacement, 2).unwrap())
        } else { None };
        if case == "disconnected" {
            assert!(CLIENTS.write().unwrap().retire(owner, false));
        } else if case == "reused" {
            admit(&mut replacement, 2);
        } else if case == "receiver-gone" {
            drop(receiver.take());
        }
        let id = if case == "missing" { 404 } else { owner.id };
        let generation = owner.generation + if case == "wrong-generation" { 1 } else { 0 };
        let reported = close(id, generation);
        let queued = if case == "saturated" {
            assert!(matches!(receiver.as_mut().unwrap().take_next().unwrap(),
                Some(CmEgressItem::Failed(CmEgressFailure::MessageCapacity))));
            0
        } else if let Some(receiver) = receiver.as_mut() {
            closes(receiver)
        } else { 0 };
        assert_eq!(closes(&mut replacement_receiver), 0);
        if let Some(pending) = pending { CLIENTS.write().unwrap().abort_admission(pending); }
        let expected = case == "accepted";
        let case_correct = reported == expected && queued == if expected { 1 } else { 0 };
        assert!(case_correct, "{case}");
    }
}

#[test]
fn cm_history_result_matches_exact_removal() {
    for case in ["missing", "wrong-generation", "pending", "active", "accepted", "repeat"] {
        *CLIENTS.write().unwrap() = CmClientRegistry::default();
        let (mut current, mut receiver) = client(7, "first", ipc::CmAuthConnType::Remote);
        let owner = admit(&mut current, 1);
        if case != "active" { assert!(CLIENTS.write().unwrap().retire(owner, false)); }
        let (mut replacement, _replacement_receiver) = client(7, "replacement", ipc::CmAuthConnType::Remote);
        let pending = if case == "pending" {
            Some(CLIENTS.write().unwrap().prepare_admission(&mut replacement, 2).unwrap())
        } else { None };
        if case == "repeat" { assert!(remove(owner.id, owner.generation)); }
        let existed = present(owner);
        let id = if case == "missing" { 404 } else { owner.id };
        let generation = owner.generation + if case == "wrong-generation" { 1 } else { 0 };
        let reported = remove(id, generation);
        let removed = existed && !present(owner);
        let expected = case == "accepted";
        let case_correct = reported == expected && removed == expected;
        assert_eq!(closes(&mut receiver), 0);
        if let Some(pending) = pending { CLIENTS.write().unwrap().abort_admission(pending); }
        assert!(case_correct, "{case}");
    }
}

#[test]
fn cm_disconnect_current_owners_keep_all_session_types() {
    *CLIENTS.write().unwrap() = CmClientRegistry::default();
    let (mut sibling, mut sibling_receiver) = client(99, "sibling", ipc::CmAuthConnType::Remote);
    let sibling_owner = admit(&mut sibling, 1);
    for (index, conn_type) in [ipc::CmAuthConnType::Remote, ipc::CmAuthConnType::FileTransfer,
        ipc::CmAuthConnType::ViewCamera, ipc::CmAuthConnType::Terminal,
        ipc::CmAuthConnType::PortForward].into_iter().enumerate()
    {
        let (mut current, mut receiver) = client(7 + index as i32, "peer", conn_type);
        let owner = admit(&mut current, 1);
        remove(owner.id, owner.generation);
        assert!(present(owner), "active history must remain");
        close(owner.id, owner.generation);
        assert_eq!(closes(&mut receiver), 1);
        assert!(present(owner), "queue submission does not retire the registry");
        assert!(CLIENTS.write().unwrap().retire(owner, false));
        remove(owner.id, owner.generation);
        assert!(!present(owner));
        assert!(present(sibling_owner));
        assert_eq!(closes(&mut sibling_receiver), 0);
    }
}

#[test]
fn cm_disconnect_requires_exact_live_owner() {
    for case in ["zero-generation", "negative-generation", "wrong-generation", "missing-id",
        "pending-admission", "disconnected", "reused-id", "aborted-admission-control"]
    {
        *CLIENTS.write().unwrap() = CmClientRegistry::default();
        let (mut first, mut first_receiver) = client(7, "first", ipc::CmAuthConnType::Remote);
        let first_owner = admit(&mut first, 1);
        let (mut replacement, mut replacement_receiver) = client(7, "replacement", ipc::CmAuthConnType::Remote);
        let mut current_owner = first_owner;
        let mut pending = None;
        if matches!(case, "pending-admission" | "aborted-admission-control") {
            pending = Some(CLIENTS.write().unwrap().prepare_admission(&mut replacement, 2).unwrap());
        } else if case == "disconnected" {
            assert!(CLIENTS.write().unwrap().retire(first_owner, false));
        } else if case == "reused-id" {
            current_owner = admit(&mut replacement, 2);
        }
        if case == "aborted-admission-control" {
            CLIENTS.write().unwrap().abort_admission(pending.take().unwrap());
        }
        let generation = match case {
            "zero-generation" => 0,
            "negative-generation" => -1,
            "wrong-generation" => first_owner.generation + 1,
            _ => first_owner.generation,
        };
        let id = if case == "missing-id" { 404 } else { first_owner.id };
        close(id, generation);
        let old = closes(&mut first_receiver);
        let new = closes(&mut replacement_receiver);
        let expected = if case == "aborted-admission-control" { 1 } else { 0 };
        if let Some(owner) = pending {
            CLIENTS.write().unwrap().abort_admission(owner);
        }
        if case == "disconnected" {
            current_owner = admit(&mut replacement, 2);
        }
        close(current_owner.id, current_owner.generation);
        let fresh = if current_owner == first_owner {
            closes(&mut first_receiver)
        } else {
            closes(&mut replacement_receiver)
        };
        let case_correct = old == expected && new == 0 && fresh == 1;
        assert!(case_correct, "{case}");
    }
}

#[test]
fn cm_history_removal_requires_exact_disconnected_owner() {
    for case in ["zero-generation", "negative-generation", "wrong-generation", "missing-id",
        "pending-admission", "reused-id", "active-control"]
    {
        *CLIENTS.write().unwrap() = CmClientRegistry::default();
        let (mut first, mut first_receiver) = client(7, "first", ipc::CmAuthConnType::Remote);
        let first_owner = admit(&mut first, 1);
        if case != "active-control" {
            assert!(CLIENTS.write().unwrap().retire(first_owner, false));
        }
        let (mut replacement, mut replacement_receiver) = client(7, "replacement", ipc::CmAuthConnType::Remote);
        let mut current_owner = first_owner;
        let pending = if case == "pending-admission" {
            Some(CLIENTS.write().unwrap().prepare_admission(&mut replacement, 2).unwrap())
        } else {
            None
        };
        if case == "reused-id" {
            current_owner = admit(&mut replacement, 2);
            assert!(CLIENTS.write().unwrap().retire(current_owner, false));
        }
        let generation = match case {
            "zero-generation" => 0,
            "negative-generation" => -1,
            "wrong-generation" => first_owner.generation + 1,
            _ => first_owner.generation,
        };
        let id = if case == "missing-id" { 404 } else { first_owner.id };
        remove(id, generation);
        let preserved = present(current_owner);
        if let Some(owner) = pending {
            CLIENTS.write().unwrap().abort_admission(owner);
        }
        if case == "active-control" {
            assert!(CLIENTS.write().unwrap().retire(current_owner, false));
        }
        remove(current_owner.id, current_owner.generation);
        let removed = !present(current_owner);
        let queues_empty = closes(&mut first_receiver) == 0 && closes(&mut replacement_receiver) == 0;
        let case_correct = preserved && removed && queues_empty;
        assert!(case_correct, "{case}");
    }
}

#[test]
fn cm_disconnect_and_history_delayed_commands_do_not_retarget() {
    for history in [false, true] {
        *CLIENTS.write().unwrap() = CmClientRegistry::default();
        let (mut first, mut first_receiver) = client(7, "first", ipc::CmAuthConnType::Remote);
        let first_owner = admit(&mut first, 1);
        let (mut replacement, mut replacement_receiver) = client(7, "replacement", ipc::CmAuthConnType::Remote);
        let mut registry = CLIENTS.write().unwrap();
        let (ready, started) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            ready.send(()).unwrap();
            if history {
                remove(first_owner.id, first_owner.generation);
            } else {
                close(first_owner.id, first_owner.generation);
            }
        });
        started.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        let replacement_owner = registry.admit(&mut replacement, 2).unwrap().0;
        if history {
            assert!(registry.retire(replacement_owner, false));
        }
        drop(registry);
        worker.join().unwrap();
        let old = closes(&mut first_receiver);
        let new = closes(&mut replacement_receiver);
        let preserved = present(replacement_owner);
        let fresh = if history {
            remove(replacement_owner.id, replacement_owner.generation);
            !present(replacement_owner)
        } else {
            close(replacement_owner.id, replacement_owner.generation);
            closes(&mut replacement_receiver) == 1
        };
        let case_correct = old == 0 && new == 0 && preserved && fresh;
        assert!(case_correct, "{history}");
    }
}

// The windows that act on voice calls belong to the Flutter interface.
#[cfg(feature = "flutter")]
mod voice {
    use super::*;

    #[derive(Clone, Copy, Debug)]
    enum Action { Accept, Dismiss, Stop }

    impl Action {
        fn send(self, owner: CmClientOwner) -> bool { self.send_call(owner, 42) }

        fn send_call(self, owner: CmClientOwner, call_id: i64) -> bool {
            match self {
                Self::Accept => handle_incoming_voice_call(owner.id, owner.generation, call_id, true),
                Self::Dismiss => handle_incoming_voice_call(owner.id, owner.generation, call_id, false),
                Self::Stop => close_voice_call(owner.id, owner.generation, call_id),
            }
        }

        fn name(self) -> &'static str {
            match self { Self::Accept => "accept", Self::Dismiss => "dismiss", Self::Stop => "stop" }
        }
    }

    fn commands(receiver: &mut CmEgressReceiver) -> Vec<&'static str> {
        queued_calls(receiver).into_iter().map(|(action, id)| {
            assert_eq!(id, 42);
            action
        }).collect()
    }

    fn queued_calls(receiver: &mut CmEgressReceiver) -> Vec<(&'static str, i64)> {
        let mut messages = Vec::new();
        while let Some(item) = receiver.take_next().expect("healthy CM mailbox") {
            match item {
                CmEgressItem::Data(Data::VoiceCallCommand(ipc::CmVoiceCallCommand::Respond { call_id, accept })) => {
                    messages.push((if accept { "accept" } else { "dismiss" }, call_id));
                }
                CmEgressItem::Data(Data::VoiceCallCommand(ipc::CmVoiceCallCommand::Stop { call_id })) => {
                    messages.push(("stop", call_id));
                }
                CmEgressItem::Data(Data::Close) => {}, // Exact predecessor retirement.
                _ => panic!("unexpected CM voice output"),
            }
        }
        messages
    }

    fn phase(owner: CmClientOwner, action: Action, call_id: i64) {
        let mut clients = CLIENTS.write().unwrap();
        let client = clients.current_mut(owner).unwrap();
        client.voice_call_id = call_id;
        client.incoming_voice_call = !matches!(action, Action::Stop);
        client.in_voice_call = matches!(action, Action::Stop);
    }

    #[test]
    fn cm_voice_actions_require_current_call_and_phase() {
        for action in [Action::Accept, Action::Dismiss, Action::Stop] {
            for conn_type in [ipc::CmAuthConnType::Remote, ipc::CmAuthConnType::ViewCamera] {
                for state in ["idle", "incoming", "active"] {
                    for call_id in [0, -1, 41, 42, 43, i64::MAX] {
                        *CLIENTS.write().unwrap() = CmClientRegistry::default();
                        let (mut current, mut receiver) = client(7, "current", conn_type);
                        let owner = admit(&mut current, 1);
                        if state != "idle" {
                            let mut registry = CLIENTS.write().unwrap();
                            assert!(registry.update_voice_call(owner, ipc::CmVoiceCallEvent::Incoming { call_id: 42 }).is_some());
                            if state == "active" {
                                assert!(registry.update_voice_call(owner, ipc::CmVoiceCallEvent::Started { call_id: 42 }).is_some());
                            }
                        }
                        let reported = action.send_call(owner, call_id);
                        let queued = queued_calls(&mut receiver);
                        let expected = call_id == 42 && state == if matches!(action, Action::Stop) { "active" } else { "incoming" };
                        let correct = reported == expected && queued == if expected { vec![(action.name(), call_id)] } else { Vec::new() };
                        assert!(correct, "{action:?} {state} {call_id}");
                    }
                }
            }
        }
    }

    #[test]
    fn cm_voice_events_require_current_call_and_transition() {
        for event_name in ["incoming", "started", "closed"] {
            for conn_type in [ipc::CmAuthConnType::Remote, ipc::CmAuthConnType::ViewCamera] {
                for state in ["idle", "incoming", "active"] {
                    for call_id in [0, -1, 41, 42, 43, i64::MAX] {
                        let mut registry = CmClientRegistry::default();
                        let (mut current, _receiver) = client(7, "current", conn_type);
                        let owner = registry.admit(&mut current, 1).unwrap().0;
                        let current = registry.current_mut(owner).unwrap();
                        current.last_voice_call_id = if state == "idle" { 41 } else { 42 };
                        current.voice_call_id = if state == "idle" { 0 } else { 42 };
                        current.incoming_voice_call = state == "incoming";
                        current.in_voice_call = state == "active";
                        let before = (current.voice_call_id, current.last_voice_call_id, current.incoming_voice_call, current.in_voice_call);
                        let event = match event_name {
                            "incoming" => ipc::CmVoiceCallEvent::Incoming { call_id },
                            "started" => ipc::CmVoiceCallEvent::Started { call_id },
                            _ => ipc::CmVoiceCallEvent::Closed { call_id, reason: String::new() },
                        };
                        let reported = registry.update_voice_call(owner, event).is_some();
                        let expected = match event_name {
                            "incoming" => state == "idle" && call_id > 41,
                            "started" => state == "incoming" && call_id == 42,
                            _ => state != "idle" && call_id == 42,
                        };
                        let current = registry.current_mut(owner).unwrap();
                        let after = (current.voice_call_id, current.last_voice_call_id, current.incoming_voice_call, current.in_voice_call);
                        let wanted = if !expected { before } else { match event_name {
                            "incoming" => (call_id, call_id, true, false),
                            "started" => (42, 42, false, true),
                            _ => (0, 42, false, false),
                        }};
                        let correct = reported == expected && after == wanted;
                        assert!(correct, "{event_name} {state} {call_id}");
                    }
                }
            }
        }
    }

    #[test]
    fn cm_voice_current_owners_keep_actions_and_allowed_types() {
        for conn_type in [ipc::CmAuthConnType::Remote, ipc::CmAuthConnType::ViewCamera] {
            *CLIENTS.write().unwrap() = CmClientRegistry::default();
            let (mut current, mut receiver) = client(7, "current", conn_type);
            let owner = admit(&mut current, 1);
            let (mut sibling, mut sibling_receiver) = client(8, "sibling", conn_type);
            let sibling_owner = admit(&mut sibling, 1);
            for action in [Action::Accept, Action::Dismiss, Action::Stop] {
                phase(owner, action, 42);
                assert!(action.send(owner));
                assert_eq!(commands(&mut receiver), [action.name()]);
                assert!(commands(&mut sibling_receiver).is_empty());
                assert!(CLIENTS.read().unwrap().is_current(owner));
                assert!(CLIENTS.read().unwrap().is_current(sibling_owner));
            }
        }
    }

    #[test]
    fn cm_voice_requires_exact_live_owner_and_truthful_admission() {
        for action in [Action::Accept, Action::Dismiss, Action::Stop] {
            for case in ["zero-generation", "negative-generation", "wrong-generation", "missing-id",
                "pending", "disconnected", "reused", "file-transfer", "terminal", "port-forward",
                "receiver-gone", "saturated", "aborted-control", "accepted-control"]
            {
                *CLIENTS.write().unwrap() = CmClientRegistry::default();
                let conn_type = match case {
                    "file-transfer" => ipc::CmAuthConnType::FileTransfer,
                    "terminal" => ipc::CmAuthConnType::Terminal,
                    "port-forward" => ipc::CmAuthConnType::PortForward,
                    _ => ipc::CmAuthConnType::Remote,
                };
                let (mut current, receiver) = client(7, "current", conn_type);
                let mut receiver = Some(receiver);
                if case == "saturated" {
                    let (sender, limited_receiver) = cm_egress_channel_with_limits(
                        CmEgressLimits { max_messages: 0, ..CM_EGRESS_LIMITS });
                    current.tx = sender;
                    receiver = Some(limited_receiver);
                }
                let owner = admit(&mut current, 1);
                phase(owner, action, 42);
                let (mut replacement, mut replacement_receiver) = client(7, "replacement", ipc::CmAuthConnType::Remote);
                let mut pending = if case == "pending" || case == "aborted-control" {
                    Some(CLIENTS.write().unwrap().prepare_admission(&mut replacement, 2).unwrap())
                } else { None };
                if case == "aborted-control" {
                    CLIENTS.write().unwrap().abort_admission(pending.take().unwrap());
                } else if case == "disconnected" {
                    assert!(CLIENTS.write().unwrap().retire(owner, false));
                } else if case == "reused" {
                    admit(&mut replacement, 2);
                } else if case == "receiver-gone" {
                    drop(receiver.take());
                }
                let requested = CmClientOwner {
                    id: if case == "missing-id" { 404 } else { owner.id },
                    generation: match case {
                        "zero-generation" => 0,
                        "negative-generation" => -1,
                        "wrong-generation" => owner.generation + 1,
                        _ => owner.generation,
                    },
                };
                let reported = action.send(requested);
                let old = if case == "saturated" {
                    assert!(matches!(receiver.as_mut().unwrap().take_next().unwrap(),
                        Some(CmEgressItem::Failed(CmEgressFailure::MessageCapacity))));
                    Vec::new()
                } else if let Some(receiver) = receiver.as_mut() { commands(receiver) } else { Vec::new() };
                let new = commands(&mut replacement_receiver);
                if case == "pending" { CLIENTS.write().unwrap().abort_admission(pending.take().unwrap()); }
                let expected = case == "accepted-control" || case == "aborted-control";
                let case_correct = reported == expected && new.is_empty()
                    && old == if expected { vec![action.name()] } else { Vec::new() };
                assert!(case_correct, "{action:?} {case}");
            }
        }
    }

    #[test]
    fn cm_voice_delayed_actions_never_retarget_replacements() {
        for action in [Action::Accept, Action::Dismiss, Action::Stop] {
            *CLIENTS.write().unwrap() = CmClientRegistry::default();
            let (mut first, mut first_receiver) = client(7, "first", ipc::CmAuthConnType::Remote);
            let first_owner = admit(&mut first, 1);
            phase(first_owner, action, 42);
            let (mut replacement, mut replacement_receiver) = client(7, "replacement", ipc::CmAuthConnType::Remote);
            let mut registry = CLIENTS.write().unwrap();
            let (ready, started) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                ready.send(()).unwrap();
                action.send(first_owner)
            });
            started.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
            let replacement_owner = registry.admit(&mut replacement, 2).unwrap().0;
            let client = registry.current_mut(replacement_owner).unwrap();
            client.voice_call_id = 42;
            client.incoming_voice_call = !matches!(action, Action::Stop);
            client.in_voice_call = matches!(action, Action::Stop);
            drop(registry);
            let stale_admitted = worker.join().unwrap();
            let fresh = action.send(replacement_owner);
            let old = commands(&mut first_receiver);
            let new = commands(&mut replacement_receiver);
            let case_correct = !stale_admitted && fresh && old.is_empty() && new == [action.name()];
            assert!(case_correct, "{action:?}");
        }
    }
}
