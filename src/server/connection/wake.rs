//! What this host does so that sleeping computers can be woken (`hbb_common::wake`): it names its own
//! cards while it is awake, and it wakes others for a viewer that is far away.

use super::*;
use hbb_common::wake::{self, HardwareAddress};

impl Connection {
    /// Names the cards after the login and beside everything else: some systems take a moment for the
    /// list, and nobody waits for it.
    pub(super) fn name_network_cards(&self) {
        // A tunnel carries nothing but the bytes of its target.
        if self.port_forward_socket.is_some() {
            return;
        }
        let mut viewer = self.inner.clone();
        tokio::task::spawn_blocking(move || {
            let cards = wake::cards();
            if !cards.is_empty() {
                let mut misc = Misc::new();
                misc.set_network_cards(wake::to_message(&cards));
                let mut message = Message::new();
                message.set_misc(misc);
                viewer.send(Arc::new(message));
            }
        });
    }

    /// Does this instead of a session. The viewer has proved the password, and all that it chooses is
    /// which cards are named: the target, the port and the content are always the same.
    pub(super) async fn wake_computer(&mut self, request: &WakeComputer) {
        log::info!("{} has another computer woken from here", self.ip);
        let named = request.addresses.iter().take(wake::MOST_ADDRESSES);
        let cards: Vec<_> = named
            .filter_map(|address| HardwareAddress::from_bytes(address))
            .collect();
        let sent = tokio::task::spawn_blocking(move || wake::wake_nearby(&cards)).await;
        let problem = match sent {
            Ok(Ok(())) => String::new(),
            Ok(Err(err)) => err.to_string(),
            Err(err) => err.to_string(),
        };
        let mut response = LoginResponse::new();
        response.set_computer_woken(ComputerWoken {
            problem,
            ..Default::default()
        });
        let mut message = Message::new();
        message.set_login_response(response);
        if let Err(err) = self.send_checked(message).await {
            log::warn!("The viewer did not hear about the packet: {err}");
        }
        self.let_peer_leave().await;
    }
}
