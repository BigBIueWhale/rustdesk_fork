//! The connections of the viewer through a proxy, for a network that lets nothing else out. Only the user chooses one; no
//! variable and no setting of the system does. Without one, connections are direct as ever, and with one, never.
//!
//! What a proxy answers comes from a stranger, long before the other computer has proved who it is. So these few lines
//! read it themselves: with a fixed length and time, and not one byte more than belongs to the answer, because what
//! follows is from the other computer. The proxy sees the address and what crosses the network anyway: the exchange of
//! the password and everything after it is between the two computers.

use crate::{
    config::DIRECT_PORT,
    direct_address::DirectAddress,
    socket_client::connect_socket_to,
    tcp::FramedStream,
    ResultType, Stream,
};
use anyhow::anyhow;
use sodiumoxide::base64;
use std::{
    fmt, io,
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    sync::Semaphore,
    time::timeout,
};

/// More than any proxy says before it lets the data through.
const LONGEST_ANSWER: usize = 8 * 1024;
/// So long a login that the proxy has accepted counts as right, and the connections do not wait for each other.
const TRUSTED: Duration = Duration::from_secs(60);
/// So long the others wait for the answer to one that may be wrong. An HTTP proxy that looks for a computer which is away can be
/// silent for minutes.
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Socks5,
    /// The method CONNECT.
    Http,
}

#[derive(Clone, PartialEq)]
pub struct Proxy {
    kind: Kind,
    /// Always with a port.
    address: DirectAddress,
    /// The user name and the password, if it wants them.
    login: Option<(String, String)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    NotReached,
    NoAnswer,
    LoginNeeded,
    Refused,
    ComputerNotReached,
    /// Not an answer of such a proxy.
    Nonsense,
    /// Of the saved settings.
    PasswordUnreadable,
    Unusable,
}

/// The name of the proxy is in braces, so that the text can be translated.
#[derive(Debug)]
pub struct ProxyError {
    proxy: String,
    failure: Failure,
}

impl fmt::Display for ProxyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let proxy = &self.proxy;
        match self.failure {
            Failure::NotReached => write!(f, "The proxy {{{proxy}}} cannot be reached."),
            Failure::NoAnswer => write!(f, "The proxy {{{proxy}}} does not answer."),
            Failure::LoginNeeded => write!(f, "The proxy {{{proxy}}} does not accept the user name and password."),
            Failure::Refused => write!(f, "The proxy {{{proxy}}} does not allow the connection to this computer."),
            Failure::ComputerNotReached => write!(f, "The proxy {{{proxy}}} cannot reach the remote computer."),
            Failure::Nonsense => write!(f, "The proxy {{{proxy}}} does not answer like a proxy of this kind."),
            Failure::PasswordUnreadable => {
                write!(f, "The saved password for the proxy {{{proxy}}} cannot be read on this computer. Enter it again in the settings.")
            }
            Failure::Unusable => write!(f, "The settings for the proxy {{{proxy}}} are not valid."),
        }
    }
}

impl std::error::Error for ProxyError {}

/// What the proxy has said about a login. In a company this is often the one of the user for everything there, and a few
/// wrong attempts lock it. So all connections of the program share this: a login that was refused is not sent again until
/// the user changes the settings or tries again himself.
struct Login {
    refused: Option<Proxy>,
    accepted: Option<(Proxy, Instant)>,
}

static LOGIN: Mutex<Login> = Mutex::new(Login { refused: None, accepted: None });
/// While nobody knows whether a login is right, one connection tries it.
static TURN: Semaphore = Semaphore::const_new(1);

impl Login {
    fn is_refused(proxy: &Proxy) -> bool {
        LOGIN.lock().unwrap().refused.as_ref() == Some(proxy)
    }

    fn may_be_wrong(proxy: &Proxy) -> bool {
        let login = LOGIN.lock().unwrap();
        let is_accepted = login.accepted.as_ref().map_or(false, |(accepted, at)| accepted == proxy && at.elapsed() < TRUSTED);
        proxy.login.is_some() && !is_accepted
    }

    fn learn(proxy: &Proxy, answer: &Result<(), Failure>) {
        let mut login = LOGIN.lock().unwrap();
        match answer {
            Err(Failure::LoginNeeded) => {
                login.refused = Some(proxy.clone());
                login.accepted = None;
            }
            // It has looked for the computer.
            Ok(()) | Err(Failure::ComputerNotReached) => login.accepted = Some((proxy.clone(), Instant::now())),
            Err(_) => {}
        }
    }
}

/// The user has changed the settings, or wants to try them once more.
pub(crate) fn may_log_in_again() {
    LOGIN.lock().unwrap().refused = None;
}

impl ProxyError {
    /// It does not pass by itself: the user has to change the settings, or to try again.
    pub fn needs_user(&self) -> bool {
        matches!(self.failure, Failure::LoginNeeded | Failure::PasswordUnreadable | Failure::Unusable)
    }

    pub(crate) fn password_unreadable(proxy: &str) -> Self {
        Self { proxy: proxy.to_owned(), failure: Failure::PasswordUnreadable }
    }

    pub(crate) fn unusable(proxy: &str) -> Self {
        Self { proxy: proxy.to_owned(), failure: Failure::Unusable }
    }
}

impl From<io::Error> for Failure {
    fn from(err: io::Error) -> Self {
        // It has hung up in the middle of the answer.
        if err.kind() == io::ErrorKind::UnexpectedEof { Self::Nonsense } else { Self::NoAnswer }
    }
}

impl Proxy {
    /// `address` begins with `socks5://` or `http://`, and needs a port.
    pub fn new(address: &str, user: &str, password: &str) -> Option<Self> {
        let (kind, address) = [("socks5://", Kind::Socks5), ("http://", Kind::Http)]
            .iter()
            .find_map(|(scheme, kind)| Some((*kind, address.strip_prefix(scheme)?)))?;
        let address = DirectAddress::parse(address).filter(|address| address.port.is_some())?;
        let is_sendable = |text: &str| text.len() <= 255 && !text.chars().any(char::is_control);
        // In the login for HTTP, a colon ends the name.
        let is_name = is_sendable(user) && (kind == Kind::Socks5 || !user.contains(':'));
        if !is_name || !is_sendable(password) || user.is_empty() && !password.is_empty() {
            return None;
        }
        let login = (!user.is_empty()).then(|| (user.to_owned(), password.to_owned()));
        Some(Self { kind, address, login })
    }

    fn name(&self) -> String {
        in_url(&self.address.host, self.address.port.unwrap_or_default())
    }

    fn error(&self, failure: Failure) -> anyhow::Error {
        ProxyError { proxy: self.name(), failure }.into()
    }

    /// Connects to an address as people write it. All of it takes `ms_timeout` at most.
    pub async fn connect(&self, target: &str, ms_timeout: u64) -> ResultType<Stream> {
        let target = DirectAddress::parse(target).ok_or_else(|| anyhow!("{target} is no address"))?;
        let port = target.port.unwrap_or(DIRECT_PORT as u16);
        // The zone of a link-local address means a network of this computer.
        let host = &target.host;
        if host.len() > 255 || !host.bytes().all(|byte| byte.is_ascii_graphic()) || host.contains('%') {
            return Err(self.error(Failure::ComputerNotReached));
        }
        if Login::is_refused(self) {
            return Err(self.error(Failure::LoginNeeded));
        }
        let started = Instant::now();
        let limit = Duration::from_millis(ms_timeout);
        let mut socket = connect_socket_to(&self.name(), ms_timeout)
            .await
            .map_err(|err| {
                log::info!("The proxy cannot be reached: {err}");
                self.error(Failure::NotReached)
            })?;
        let left = limit.saturating_sub(started.elapsed());
        timeout(left, self.ask_in_turn(&mut socket, host, port))
            .await
            .unwrap_or(Err(Failure::NoAnswer))
            .map_err(|failure| self.error(failure))?;
        // Its other end is the proxy. Nobody may look there for the computer.
        let local = socket.local_addr()?;
        Ok(Stream::Tcp(FramedStream::from(socket, local)))
    }

    async fn ask_in_turn(
        &self,
        proxy: &mut (impl AsyncRead + AsyncWrite + Unpin),
        host: &str,
        port: u16,
    ) -> Result<(), Failure> {
        let mut turn = None;
        if Login::may_be_wrong(self) {
            turn = TURN.acquire().await.ok();
            // Somebody else may have learned it meanwhile.
            if Login::is_refused(self) {
                return Err(Failure::LoginNeeded);
            }
            turn = turn.filter(|_| Login::may_be_wrong(self));
        }
        let answer = self.ask(proxy, host, port);
        tokio::pin!(answer);
        let answer = match timeout(PATIENCE, &mut answer).await {
            Ok(answer) => answer,
            Err(_) => {
                turn = None;
                answer.await
            }
        };
        // Before the next one has its turn.
        Login::learn(self, &answer);
        drop(turn);
        answer
    }

    /// Asks for `host`. When this returns, the next byte is the first one of the other computer.
    async fn ask(
        &self,
        proxy: &mut (impl AsyncRead + AsyncWrite + Unpin),
        host: &str,
        port: u16,
    ) -> Result<(), Failure> {
        match self.kind {
            Kind::Socks5 => self.ask_socks5(proxy, host, port).await,
            Kind::Http => self.ask_http(proxy, host, port).await,
        }
    }

    /// RFC 1928, and RFC 1929 for the login.
    async fn ask_socks5(
        &self,
        proxy: &mut (impl AsyncRead + AsyncWrite + Unpin),
        host: &str,
        port: u16,
    ) -> Result<(), Failure> {
        const VERSION: u8 = 5;
        const WITHOUT_LOGIN: u8 = 0;
        const WITH_LOGIN: u8 = 2;

        let methods: &[u8] = if self.login.is_some() { &[WITHOUT_LOGIN, WITH_LOGIN] } else { &[WITHOUT_LOGIN] };
        proxy.write_all(&[&[VERSION, methods.len() as u8], methods].concat()).await?;
        match (read(proxy).await?, &self.login) {
            ([VERSION, WITHOUT_LOGIN], _) => {}
            ([VERSION, WITH_LOGIN], Some((user, password))) => {
                let sized = |text: &str| [&[text.len() as u8], text.as_bytes()].concat();
                proxy.write_all(&[vec![1], sized(user), sized(password)].concat()).await?;
                // Some only hang up.
                match read(proxy).await {
                    Ok([_, 0]) => {}
                    Err(err) if err.kind() != io::ErrorKind::UnexpectedEof => return Err(err.into()),
                    _ => return Err(Failure::LoginNeeded),
                }
            }
            // It wants a login, and there is none.
            ([VERSION, 0xff], _) => return Err(Failure::LoginNeeded),
            _ => return Err(Failure::Nonsense),
        }

        let mut request = vec![VERSION, 1, 0];
        match host.parse::<IpAddr>().map(|address| address.to_canonical()) {
            Ok(IpAddr::V4(address)) => {
                request.push(1);
                request.extend(address.octets());
            }
            Ok(IpAddr::V6(address)) => {
                request.push(4);
                request.extend(address.octets());
            }
            // The proxy looks the name up. It may be one that only its network knows.
            Err(_) => {
                request.extend([3, host.len() as u8]);
                request.extend(host.as_bytes());
            }
        }
        request.extend(port.to_be_bytes());
        proxy.write_all(&request).await?;

        let [version, reply, _, kind] = read(proxy).await?;
        match (version, reply) {
            (VERSION, 0) => {}
            (VERSION, 2) => return Err(Failure::Refused),
            (VERSION, 1..=8) => return Err(Failure::ComputerNotReached),
            _ => return Err(Failure::Nonsense),
        }
        // From where it connects. That is of no interest, but the data begins behind it.
        let length = match kind {
            1 => 4,
            4 => 16,
            3 => usize::from(read::<1>(proxy).await?[0]),
            _ => return Err(Failure::Nonsense),
        };
        let mut rest = [0; 255 + 2];
        proxy.read_exact(&mut rest[..length + 2]).await?;
        Ok(())
    }

    /// RFC 9110, 9.3.6.
    async fn ask_http(
        &self,
        proxy: &mut (impl AsyncRead + AsyncWrite + Unpin),
        host: &str,
        port: u16,
    ) -> Result<(), Failure> {
        let target = in_url(host, port);
        let login = self.login.as_ref().map_or_else(String::new, |(user, password)| {
            let login = base64::encode(format!("{user}:{password}"), base64::Variant::Original);
            format!("Proxy-Authorization: Basic {login}\r\n")
        });
        proxy.write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{login}\r\n").as_bytes()).await?;

        // Byte by byte, because behind the empty line there is the other computer. An answer that agrees has no body,
        // whatever its header says about one.
        let mut answer = Vec::with_capacity(512);
        while !answer.ends_with(b"\r\n\r\n") {
            if answer.len() == LONGEST_ANSWER {
                return Err(Failure::Nonsense);
            }
            let [byte] = read(proxy).await?;
            answer.push(byte);
            if !b"HTTP/1.".starts_with(&answer[..answer.len().min(7)]) {
                return Err(Failure::Nonsense);
            }
        }
        // "HTTP/1.1 200 Connection established". What it says in words is not for the user.
        match answer.get(8..13) {
            Some([b' ', status @ .., b' ' | b'\r']) if status.iter().all(u8::is_ascii_digit) => match status {
                [b'2', ..] => Ok(()),
                b"407" => Err(Failure::LoginNeeded),
                [b'3' | b'4', ..] => Err(Failure::Refused),
                [b'5', ..] => Err(Failure::ComputerNotReached),
                _ => Err(Failure::Nonsense),
            },
            _ => Err(Failure::Nonsense),
        }
    }
}

async fn read<const N: usize>(from: &mut (impl AsyncRead + Unpin)) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    from.read_exact(&mut bytes).await?;
    Ok(bytes)
}

/// An IPv6 address needs brackets before a port.
fn in_url(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
