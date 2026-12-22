//! A viewer session that may get what the user copies on this phone.

use crate::{
    client::ViewerCommandSender,
    ui_session_interface::{InvokeUiSession, Session},
};

/// A logged-in connection round whose permissions let the user's clips through.
pub(crate) struct ClipboardSession {
    /// The command channel of the round, which is its identity.
    pub sender: ViewerCommandSender,
    /// View-only mode may turn the clipboard off and on again between two looks at the permissions.
    pub view_mode_revision: u64,
    pub peer_version: String,
    pub peer_platform: String,
}

impl PartialEq for ClipboardSession {
    fn eq(&self, other: &Self) -> bool {
        self.sender.same_round(&other.sender) && self.view_mode_revision == other.view_mode_revision
    }
}

impl ClipboardSession {
    /// The current round of `session`, if clips may go to it now.
    pub(crate) fn of<T: InvokeUiSession>(session: &Session<T>) -> Option<Self> {
        // A new round forgets the login of the previous one before it publishes its sender. The
        // sender is read first, so it cannot be paired with an earlier login.
        let sender = session.sender.read().unwrap().clone()?;
        let is_connected = session
            .connection_round_owner
            .with_connected(|| ())
            .is_some();
        if !is_connected
            || !sender.is_open()
            || !session.is_default()
            || !session.is_text_clipboard_required()
        {
            return None;
        }
        let config = session.lc.read().unwrap();
        if config.view_only.v {
            return None;
        }
        let peer = config.peer_info.as_ref()?;
        Some(Self {
            sender,
            view_mode_revision: config.view_mode_revision,
            peer_version: peer.version.clone(),
            peer_platform: peer.platform.clone(),
        })
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{
        client::{viewer_command_channel, ViewerCommandReceiver},
        viewer_pipeline_smoke_tests::ViewerPipelineUi,
    };
    use hbb_common::{message_proto::PeerInfo, rendezvous_proto::ConnType};

    type TestSession = Session<ViewerPipelineUi>;

    /// A Remote session that is logged in and shares its clipboard.
    fn logged_in() -> (TestSession, ViewerCommandReceiver) {
        let session = TestSession::default();
        let (sender, receiver) = viewer_command_channel();
        *session.sender.write().unwrap() = Some(sender);
        for permission in [
            &session.server_keyboard_enabled,
            &session.server_clipboard_enabled,
        ] {
            *permission.write().unwrap() = true;
        }
        {
            let mut lc = session.lc.write().unwrap();
            lc.conn_type = ConnType::DEFAULT_CONN;
            lc.peer_info = Some(PeerInfo {
                version: "1.4.7".to_owned(),
                platform: "Linux".to_owned(),
                ..Default::default()
            });
            lc.get_config().view_only.v = false;
            lc.get_config().disable_clipboard.v = false;
        }
        session
            .connection_round_owner
            .admit_connected(0, || ())
            .unwrap();
        (session, receiver)
    }

    #[test]
    fn a_logged_in_remote_session_gets_clips() {
        let (session, _receiver) = logged_in();
        let open = ClipboardSession::of(&session).unwrap();
        assert_eq!(open.peer_version, "1.4.7");
        assert_eq!(open.peer_platform, "Linux");
        assert!(ClipboardSession::of(&session).is_some_and(|again| again == open));
    }

    #[test]
    fn every_missing_condition_refuses_clips() {
        let refusals: [(&str, fn(&TestSession)); 9] = [
            ("view-only mode", |s| {
                s.lc.write().unwrap().get_config().view_only.v = true
            }),
            ("clipboard disabled by the user", |s| {
                s.lc.write().unwrap().get_config().disable_clipboard.v = true
            }),
            ("clipboard refused by the host", |s| {
                *s.server_clipboard_enabled.write().unwrap() = false
            }),
            ("input refused by the host", |s| {
                *s.server_keyboard_enabled.write().unwrap() = false
            }),
            ("file transfer", |s| {
                s.lc.write().unwrap().conn_type = ConnType::FILE_TRANSFER
            }),
            ("not logged in", |s| s.lc.write().unwrap().peer_info = None),
            ("connection round over", |s| {
                assert!(s.connection_round_owner.finish(0))
            }),
            ("command channel closed", |s| {
                s.sender.read().unwrap().as_ref().unwrap().close().unwrap()
            }),
            ("no command channel", |s| *s.sender.write().unwrap() = None),
        ];
        for (reason, refuse) in refusals {
            let (session, _receiver) = logged_in();
            assert!(ClipboardSession::of(&session).is_some());
            refuse(&session);
            assert!(ClipboardSession::of(&session).is_none(), "{reason}");
        }
    }

    #[test]
    fn a_reconnect_or_a_change_of_view_only_mode_is_another_session() {
        let (session, _receiver) = logged_in();
        let first = ClipboardSession::of(&session).unwrap();
        session.lc.write().unwrap().view_mode_revision += 1;
        let after_view_only = ClipboardSession::of(&session).unwrap();
        assert!(first != after_view_only);
        let (sender, _next_receiver) = viewer_command_channel();
        *session.sender.write().unwrap() = Some(sender);
        assert!(ClipboardSession::of(&session).unwrap() != after_view_only);
    }
}
