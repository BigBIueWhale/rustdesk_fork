//! Waking a saved computer (`hbb_common::wake`).
//!
//! The packet has to start in the network of the sleeping computer. If the viewer is somewhere else,
//! another computer of its owner that is awake there sends it: the helper. The viewer proves the password
//! to it as always, and then asks for the packet instead of a session.

use super::{
    Client, LostProofs, ViewerKeyingError, LOGIN_MSG_OFFLINE, LOGIN_MSG_OTHER_VIDEO_PROTOCOL, WRONG,
};
use crate::{
    peer_text::bound_peer_login_error,
    wake_outcome::{WakeAnswer, WakeOutcome},
};
use hbb_common::{
    anyhow::Error,
    cpace::HandshakeError,
    config::{is_behind_proxy, Config, LocalConfig, PeerConfig, CONNECT_TIMEOUT, READ_TIMEOUT},
    direct_address::DirectAddress,
    log,
    message_proto::*,
    protobuf::Message as _,
    proxy::ProxyError,
    socket_client::{connect_as_viewer, connect_in_search},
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
) -> WakeAnswer {
    let cards = match PeerConfig::load(&id) {
        Ok(computer) => wake::addresses(&computer.network_cards),
        Err(err) => {
            log::error!("{err}");
            Vec::new()
        }
    };
    if cards.is_empty() {
        return WakeOutcome::NoCards.into();
    }
    if !helper.is_empty() {
        return ask_helper(&helper, &password, remember, &cards).await;
    }
    let saved: Vec<_> = address_of(&id).into_iter().collect();
    let send = move || {
        // The packet cannot go through a proxy, and the way of a router would lead around it.
        if is_behind_proxy() { wake::wake_nearby(&cards) } else { wake::wake(&cards, &saved) }
    };
    match tokio::task::spawn_blocking(send).await {
        Ok(Ok(())) => WakeOutcome::Sent.into(),
        failed => {
            log::warn!("No packet was sent: {failed:?}");
            WakeOutcome::NoNetwork.into()
        }
    }
}

/// Whether RustDesk answers there now. Fails if only the user can help.
///
/// A connection alone says nothing: `ssh -D` reports one before it has tried, and a router can accept one for a computer
/// that is away. So this begins the exchange of the password and stops before the proof. The host counts no attempt then,
/// and learns no password.
#[tokio::main(flavor = "current_thread")]
pub(crate) async fn answers(id: String) -> ResultType<bool> {
    /// For all of it: the dialog asks again soon, and the packet waits for the first answer.
    const LIMIT_MS: u64 = 8000;
    timeout(LIMIT_MS, ask_whether_awake(&id)).await.unwrap_or(Ok(false))
}

async fn ask_whether_awake(id: &str) -> ResultType<bool> {
    // It does not stand in line behind the connections of a tunnel to the computer that is to be woken.
    let mut stream = match connect_in_search(id, 3000).await {
        Ok(stream) => stream,
        Err(err) if super::needs_user(&err) => return Err(err),
        Err(_) => return Ok(false),
    };
    let Some(framed) = stream.as_framed_tcp_mut() else { return Ok(false) };
    let has_answered = std::cell::Cell::new(false);
    let before_the_proof = async {
        has_answered.set(true);
        false
    };
    let exchange = hbb_common::cpace::run_viewer(framed, "no password", None, before_the_proof);
    // One that takes no password for a while is awake as well.
    let is_paused = matches!(timeout(5000, exchange).await, Ok(Err(HandshakeError::Paused(_))));
    Ok(has_answered.get() || is_paused)
}

/// The saved computers that could send the packet for `id`: those that are probably in the same network,
/// and all others. They come from the files, because the window may not have shown its list yet.
#[cfg(feature = "flutter")]
pub(crate) fn helpers(id: &str) -> [Vec<std::collections::HashMap<&'static str, String>>; 2] {
    let saved = PeerConfig::peers(None).into_iter().filter(|(other, ..)| other != id);
    let (near, others): (Vec<_>, Vec<_>) = saved.partition(|(other, ..)| is_near(id, other));
    [near, others].map(|computers| {
        let named = |(id, _, info)| crate::ui_interface::peer_to_map(id, info);
        computers.into_iter().map(named).collect()
    })
}

/// Whether two computers are probably in the same network: behind the same router with another port, or
/// with neighbouring addresses.
#[cfg(any(feature = "flutter", test))]
fn is_near(id: &str, other: &str) -> bool {
    let (Some(computer), Some(other)) = (DirectAddress::parse(id), DirectAddress::parse(other)) else {
        return false;
    };
    if other == computer {
        return false;
    }
    other.host.eq_ignore_ascii_case(&computer.host)
        || match (other.host.parse(), computer.host.parse()) {
            (Ok(IpAddr::V4(a)), Ok(IpAddr::V4(b))) => {
                a.is_private() && a.octets()[..3] == b.octets()[..3]
            }
            (Ok(IpAddr::V6(a)), Ok(IpAddr::V6(b))) => a.segments()[..4] == b.segments()[..4],
            _ => false,
        }
}

fn address_of(id: &str) -> Option<IpAddr> {
    DirectAddress::parse(id)?.host.parse().ok()
}

async fn ask_helper(
    helper: &str,
    password: &str,
    remember: bool,
    cards: &[HardwareAddress],
) -> WakeAnswer {
    let saved = PeerConfig::load(helper).map(|saved| saved.password_prs);
    let saved = String::from_utf8(saved.unwrap_or_default()).unwrap_or_default();
    let (credential, is_derived) = match password {
        "" => (saved, true),
        typed => (typed.to_owned(), false),
    };
    let Ok(prs) = Client::prepare_initiator_credential(&credential, is_derived) else {
        return WakeOutcome::PasswordNeeded.into();
    };
    let stream = match connect_as_viewer(helper, CONNECT_TIMEOUT).await {
        Ok(stream) => stream,
        Err(err) => {
            log::warn!("The helper cannot be reached: {err}");
            if err.is::<ProxyError>() {
                return WakeAnswer::failed(err);
            }
            return WakeOutcome::HelperNotReached.into();
        }
    };
    match ask(stream, helper, &prs, cards).await {
        Ok(answer) => {
            if remember && !is_derived {
                save_password(helper, &prs);
            }
            answer
        }
        Err(err) => {
            log::warn!("The helper sent no packet: {err}");
            what_went_wrong(&err)
        }
    }
}

fn what_went_wrong(err: &Error) -> WakeAnswer {
    match err.downcast_ref::<ViewerKeyingError>() {
        // The dialog has words of its own for this one.
        Some(&WRONG) => WakeOutcome::PasswordNeeded.into(),
        Some(keying) if keying.requests_credential_entry() => WakeAnswer {
            outcome: WakeOutcome::PasswordNeeded,
            reason: keying.to_string(),
        },
        Some(keying) => WakeAnswer::failed(keying),
        None => WakeAnswer::failed(NO_ANSWER),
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

const NO_ANSWER: &str = "The connection ended before an answer came.";

pub(crate) async fn ask(
    mut stream: Stream,
    helper: &str,
    prs: &str,
    cards: &[HardwareAddress],
) -> ResultType<WakeAnswer> {
    /// See `LostProofs`. Nobody goes on asking a false helper by clicking.
    static PROOFS: Mutex<LostProofs> = Mutex::new(LostProofs::NONE);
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
        if let Err(err) = LocalConfig::set_ticket(helper, Some(next)) {
            log::warn!("The next connection will be one of a stranger until it is keyed: {err}");
        }
    }
    stream.send(&request(cards)).await?;
    answer(&mut stream, READ_TIMEOUT).await
}

/// Waits for the answer of the helper. It has so long for it, whatever else it sends.
async fn answer(stream: &mut Stream, limit_ms: u64) -> ResultType<WakeAnswer> {
    let answer = timeout(limit_ms, async {
        let mut reason = String::new();
        while let Some(bytes) = stream.next().await {
            match Message::parse_from_bytes(&bytes?)?.union {
                Some(message::Union::LoginResponse(response)) => {
                    return Ok::<_, Error>(meaning_of(response));
                }
                // A host that has to end the connection says why.
                Some(message::Union::Misc(misc)) => {
                    if let Some(misc::Union::CloseReason(text)) = misc.union {
                        reason = bound_peer_login_error(text);
                    }
                }
                _ => {}
            }
        }
        Ok(WakeAnswer::failed(if reason.is_empty() { NO_ANSWER } else { &reason }))
    });
    answer.await?
}

fn meaning_of(response: LoginResponse) -> WakeAnswer {
    match response.union {
        Some(login_response::Union::ComputerWoken(woken)) if woken.problem.is_empty() => {
            WakeOutcome::Sent.into()
        }
        Some(login_response::Union::ComputerWoken(woken)) => {
            log::warn!("The helper: {}", hbb_common::log_field(&woken.problem));
            WakeOutcome::NoNetwork.into()
        }
        Some(login_response::Union::Error(error)) if is_of_an_older_version(&error) => {
            WakeOutcome::HelperTooOld.into()
        }
        Some(login_response::Union::Error(error)) => {
            log::warn!("The helper: {}", hbb_common::log_field(&error));
            WakeAnswer::failed(bound_peer_login_error(error))
        }
        _ => WakeAnswer::failed(NO_ANSWER),
    }
}

/// How a version that does not know the request refuses it, see `request`. One that knows it never says
/// this to it.
fn is_of_an_older_version(error: &str) -> bool {
    [LOGIN_MSG_OFFLINE, LOGIN_MSG_OTHER_VIDEO_PROTOCOL].contains(&error)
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
        // Neither says that the helper is too old.
        match answer(&mut viewer, 2_000).await {
            Ok(answer) => assert_eq!(answer, WakeAnswer::failed(NO_ANSWER)),
            Err(err) => assert_eq!(what_went_wrong(&err), WakeAnswer::failed(NO_ANSWER)),
        }
    }

    #[test]
    fn only_the_refusal_of_an_older_version_says_that_the_helper_is_too_old() {
        let refused = |text: &str| {
            let mut response = LoginResponse::new();
            response.set_error(text.to_owned());
            meaning_of(response)
        };
        for text in ["Offline", "Incompatible remote video protocol. Upgrade both RustDesk peers."] {
            assert_eq!(refused(text), WakeOutcome::HelperTooOld.into(), "{text}");
        }
        for text in ["All places are taken. Try again later.", "Wrong Password", ""] {
            assert_eq!(refused(text), WakeAnswer::failed(text));
        }
        let long = refused(&"x".repeat(1 << 20));
        assert!(long.reason.len() <= crate::peer_text::MAX_PEER_LOGIN_ERROR_BYTES);
        assert_eq!(meaning_of(LoginResponse::new()), WakeAnswer::failed(NO_ANSWER));
    }

    #[test]
    fn what_goes_wrong_with_the_password_is_said() {
        use hbb_common::cpace::HandshakeError;
        let said = |error| what_went_wrong(&ViewerKeyingError::Handshake(error).into());
        assert_eq!(said(HandshakeError::Confirmation), WakeOutcome::PasswordNeeded.into());
        let unclear = said(HandshakeError::PeerConfirmationUnavailable);
        assert_eq!(unclear.outcome, WakeOutcome::PasswordNeeded);
        assert!(unclear.reason.contains("may have been changed"), "{unclear:?}");
        let paused = said(HandshakeError::Paused(30));
        assert_eq!(paused.outcome, WakeOutcome::Failed);
        assert!(paused.reason.contains("30 seconds"), "{paused:?}");
        assert!(said(HandshakeError::Io).reason.contains("lost"));
    }

    /// The ones that the window has not shown yet.
    #[cfg(feature = "flutter")]
    #[test]
    fn the_helpers_come_from_the_files() {
        let computers = ["192.168.77.5", "192.168.77.20", "198.51.100.77"];
        for id in computers {
            let mut config = PeerConfig::default();
            config.info.platform = "Linux".to_owned();
            config.info.hostname = format!("pc of {id}");
            config.store(id).unwrap();
        }
        let ids = |computers: &[std::collections::HashMap<&str, String>]| -> Vec<String> {
            computers.iter().map(|computer| computer["id"].clone()).collect()
        };
        let [near, others] = helpers(computers[0]);
        assert_eq!(ids(&near), [computers[1]]);
        assert_eq!(near[0]["hostname"], "pc of 192.168.77.20");
        let others = ids(&others);
        assert!(others.contains(&computers[2].to_owned()));
        assert!(!others.contains(&computers[0].to_owned()), "a sleeping computer cannot help itself");
        for id in computers {
            PeerConfig::remove(id);
        }
    }

    #[test]
    fn a_neighbour_is_behind_the_same_router_or_has_a_near_address() {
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
            let found: Vec<_> = all.into_iter().filter(|other| is_near(id, other)).collect();
            assert_eq!(found, near, "{id}");
        }
    }
}
