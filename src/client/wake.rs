//! Waking a saved computer (`hbb_common::wake`).
//!
//! The packet has to start in the network of the sleeping computer. If the viewer is somewhere else,
//! another computer of its owner that is awake there sends it: the helper. The viewer proves the password
//! to it as always, and then asks for the packet instead of a session.

use super::{Client, LostProofs, ViewerKeyingError, WRONG};
use crate::wake_outcome::WakeOutcome;
use hbb_common::{
    anyhow::Error,
    config::{Config, LocalConfig, PeerConfig, CONNECT_TIMEOUT, READ_TIMEOUT},
    direct_address::DirectAddress,
    log,
    message_proto::*,
    protobuf::Message as _,
    socket_client::connect_tcp_local,
    timeout, tokio,
    wake::{self, HardwareAddress},
    ResultType, Stream,
};
use std::{net::IpAddr, sync::Mutex, time::Instant};

/// Wakes the computer `id` from here, or through `helper` if that is not empty. `password` is what
/// somebody has typed for the helper; otherwise the saved one counts.
#[tokio::main(flavor = "current_thread")]
pub(crate) async fn wake_computer(
    id: String,
    helper: String,
    password: String,
    remember: bool,
) -> WakeOutcome {
    let cards = match PeerConfig::load(&id) {
        Ok(computer) => wake::addresses(&computer.network_cards),
        Err(err) => {
            log::error!("{err}");
            Vec::new()
        }
    };
    if cards.is_empty() {
        return WakeOutcome::NoCards;
    }
    if !helper.is_empty() {
        return ask_helper(&helper, &password, remember, &cards).await;
    }
    let saved: Vec<_> = address_of(&id).into_iter().collect();
    match tokio::task::spawn_blocking(move || wake::wake(&cards, &saved)).await {
        Ok(Ok(())) => WakeOutcome::Sent,
        failed => {
            log::warn!("No packet was sent: {failed:?}");
            WakeOutcome::NoNetwork
        }
    }
}

/// Whether the computer takes connections now.
#[tokio::main(flavor = "current_thread")]
pub(crate) async fn answers(id: String) -> bool {
    connect_tcp_local(&id, None, 3000).await.is_ok()
}

/// The computers of `others` that are probably in the same network as `id`: behind the same router with
/// another port, or with a neighbouring address.
pub(crate) fn neighbours(id: &str, others: Vec<String>) -> Vec<String> {
    let Some(computer) = DirectAddress::parse(id) else {
        return Vec::new();
    };
    let is_near = |other: &String| {
        let Some(other) = DirectAddress::parse(other).filter(|other| *other != computer) else {
            return false;
        };
        other.host.eq_ignore_ascii_case(&computer.host)
            || match (other.host.parse(), computer.host.parse()) {
                (Ok(IpAddr::V4(a)), Ok(IpAddr::V4(b))) => {
                    a.is_private() && a.octets()[..3] == b.octets()[..3]
                }
                (Ok(IpAddr::V6(a)), Ok(IpAddr::V6(b))) => a.segments()[..4] == b.segments()[..4],
                _ => false,
            }
    };
    others.into_iter().filter(is_near).collect()
}

fn address_of(id: &str) -> Option<IpAddr> {
    DirectAddress::parse(id)?.host.parse().ok()
}

async fn ask_helper(
    helper: &str,
    password: &str,
    remember: bool,
    cards: &[HardwareAddress],
) -> WakeOutcome {
    let saved = PeerConfig::load(helper).map(|saved| saved.password_prs);
    let saved = String::from_utf8(saved.unwrap_or_default()).unwrap_or_default();
    let (credential, is_derived) = match password {
        "" => (saved, true),
        typed => (typed.to_owned(), false),
    };
    let Ok(prs) = Client::prepare_initiator_credential(&credential, is_derived) else {
        return WakeOutcome::PasswordNeeded;
    };
    match ask(helper, &prs, cards).await {
        Ok(outcome) => {
            if remember && !is_derived {
                save_password(helper, &prs);
            }
            outcome
        }
        Err(err) => {
            log::warn!("The helper sent no packet: {err}");
            match err.downcast_ref::<ViewerKeyingError>() {
                Some(&WRONG) => WakeOutcome::PasswordNeeded,
                Some(_) => WakeOutcome::Failed,
                None => WakeOutcome::HelperNotReached,
            }
        }
    }
}

fn save_password(helper: &str, prs: &str) {
    let saved = PeerConfig::load_for_write(helper).and_then(|mut config| {
        config.password_prs = prs.as_bytes().to_vec();
        config.store(helper)
    });
    if let Err(err) = saved {
        log::error!("The password of the helper was not saved: {err}");
    }
}

pub(crate) async fn ask(helper: &str, prs: &str, cards: &[HardwareAddress]) -> ResultType<WakeOutcome> {
    /// See `LostProofs`. Nobody goes on asking a false helper by clicking.
    static PROOFS: Mutex<LostProofs> = Mutex::new(LostProofs::NONE);
    let mut stream = connect_tcp_local(helper, None, CONNECT_TIMEOUT).await?;
    let Some(framed) = stream.as_framed_tcp_mut() else {
        return Err(ViewerKeyingError::UnsupportedTransport.into());
    };
    let may_prove = LostProofs::turn(|now| PROOFS.lock().unwrap().may_go(now));
    let ticket = LocalConfig::get_ticket(helper);
    let (keys, next) = hbb_common::cpace::run_viewer(framed, prs, ticket, may_prove)
        .await
        .map_err(ViewerKeyingError::Handshake)?;
    PROOFS.lock().unwrap().one_was_right(Instant::now());
    stream.set_session_keys(keys);
    if let Some(next) = next {
        LocalConfig::set_ticket(helper, Some(next))?;
    }
    stream.send(&request(cards)).await?;
    answer(&mut stream, READ_TIMEOUT).await
}

/// Waits for the answer of the helper. It has so long for it, whatever else it sends.
async fn answer(stream: &mut Stream, limit_ms: u64) -> ResultType<WakeOutcome> {
    let response = timeout(limit_ms, async {
        while let Some(bytes) = stream.next().await {
            let message = Message::parse_from_bytes(&bytes?)?;
            if let Some(message::Union::LoginResponse(response)) = message.union {
                return Ok::<_, Error>(response.union);
            }
        }
        Ok(None)
    });
    Ok(match response.await?? {
        Some(login_response::Union::ComputerWoken(woken)) if woken.problem.is_empty() => {
            WakeOutcome::Sent
        }
        Some(login_response::Union::ComputerWoken(woken)) => {
            log::warn!("The helper: {}", hbb_common::log_field(&woken.problem));
            WakeOutcome::NoNetwork
        }
        _ => WakeOutcome::HelperTooOld,
    })
}

/// An older version takes this for the login of a session. It refuses it before anything begins there:
/// the first number is of no version, and nobody is named whom the viewer wants to reach.
pub(crate) fn request(cards: &[HardwareAddress]) -> Message {
    let mut login = LoginRequest {
        video_frame_receipt_version: u32::MAX,
        username: String::new(),
        my_id: Config::get_id(),
        my_name: crate::username(),
        version: crate::VERSION.to_owned(),
        ..Default::default()
    };
    login.set_wake_computer(WakeComputer {
        addresses: cards.iter().map(|card| card.bytes().to_vec().into()).collect(),
        ..Default::default()
    });
    let mut message = Message::new();
    message.set_login_request(login);
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A false helper talks and talks. Another one hangs up.
    #[tokio::test]
    async fn a_helper_has_one_limit_for_its_answer() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let viewer = tokio::net::TcpStream::connect(address).await.unwrap();
        let mut viewer = Stream::from(viewer, address);
        let mut helper = Stream::from(listener.accept().await.unwrap().0, address);
        let talk = async {
            loop {
                helper.send(&Message::new()).await.unwrap();
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        let began = Instant::now();
        tokio::select! {
            _ = talk => unreachable!(),
            answer = answer(&mut viewer, 300) => assert!(answer.is_err()),
        }
        assert!(began.elapsed().as_millis() < 2_000);
        drop(helper);
        let answer = answer(&mut viewer, 2_000).await;
        assert!(matches!(answer, Ok(WakeOutcome::HelperTooOld) | Err(_)));
    }

    #[test]
    fn a_neighbour_is_behind_the_same_router_or_has_a_near_address() {
        let others = |others: &[&str]| others.iter().map(|other| other.to_string()).collect();
        let all = [
            "home.example.org:4443",
            "HOME.example.org:21119",
            "other.example.org",
            "192.168.7.20",
            "192.168.8.20",
            "198.51.100.20",
            "2001:db8:1:2::20",
            "2001:db8:1:3::20",
        ];
        for (id, near) in [
            ("home.example.org", &all[..2]),
            ("192.168.7.5:4443", &all[3..4]),
            // Public addresses side by side belong to different owners.
            ("198.51.100.5", &[]),
            ("[2001:db8:1:2::5]:4443", &all[6..7]),
            ("192.168.7.20", &[]),
            ("not an address", &[]),
        ] {
            let expected: Vec<String> = others(near);
            assert_eq!(neighbours(id, others(&all)), expected, "{id}");
        }
    }
}
