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
    collections::BTreeMap,
    fmt,
    future::Future,
    io,
    net::IpAddr,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    net::TcpStream,
    sync::{OwnedSemaphorePermit, Semaphore, SemaphorePermit},
    time::timeout,
};

/// Of SOCKS.
const VERSION: u8 = 5;
/// More than any proxy says before it lets the data through.
const LONGEST_ANSWER: usize = 8 * 1024;
/// So long a login that the proxy has accepted counts as right, and the connections do not wait for each other.
const TRUSTED: Duration = Duration::from_secs(60);
/// So long the others wait for the answer to one that may be wrong. An HTTP proxy that looks for a computer which is away can be
/// silent for minutes.
const PATIENCE: Duration = Duration::from_secs(3);
/// A proxy may hang up a connection that has said nothing for so long.
const STALE: Duration = Duration::from_secs(5);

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
    /// It wants NTLM or Kerberos, for example.
    OtherLogin,
    Refused,
    ComputerNotReached,
    /// Not an answer of such a proxy.
    Nonsense,
    /// Of the saved settings.
    PasswordUnreadable,
    Unusable,
    /// `proxy` is the file then.
    ChoiceUnreadable,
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
            Failure::OtherLogin => write!(f, "The proxy {{{proxy}}} takes no login with a user name and a password. Other kinds, such as NTLM or Kerberos, are not supported."),
            Failure::Refused => write!(f, "The proxy {{{proxy}}} does not allow the connection to this computer."),
            Failure::ComputerNotReached => write!(f, "The proxy {{{proxy}}} cannot reach the remote computer."),
            Failure::Nonsense => write!(f, "The proxy {{{proxy}}} does not answer like a proxy of this kind."),
            Failure::PasswordUnreadable => {
                write!(f, "The saved password for the proxy {{{proxy}}} cannot be read on this computer. Enter it again in the settings.")
            }
            Failure::Unusable => write!(f, "The settings for the proxy {{{proxy}}} are not valid."),
            Failure::ChoiceUnreadable => {
                write!(f, "The file {{{proxy}}} cannot be read. It says which proxy to use. Choose it again in the settings.")
            }
        }
    }
}

impl std::error::Error for ProxyError {}

/// What the proxy has said about a login. In a company this is often the one of the user for everything there, and a few
/// wrong attempts lock it. So all connections of the program share this: a login that was refused is not sent again until
/// the user changes the settings or tries again himself.
struct Known {
    refused: Option<(Proxy, Failure)>,
    accepted: Option<(Proxy, Instant)>,
}

static KNOWN: Mutex<Known> = Mutex::new(Known { refused: None, accepted: None });

/// The user wants to try the settings once more, or has changed them.
pub fn may_log_in_again() {
    KNOWN.lock().unwrap().refused = None;
}

/// While nobody knows whether the login is right, one connection tries it and the others wait. Each computer has a line of its
/// own, and only the first of it stands in the common one. So many connections to one that is away do not keep those to
/// another waiting.
struct Turn {
    _common: SemaphorePermit<'static>,
    _line: OwnedSemaphorePermit,
}

static COMMON: Semaphore = Semaphore::const_new(1);
static LINES: Mutex<BTreeMap<String, Weak<Semaphore>>> = Mutex::new(BTreeMap::new());

impl Turn {
    async fn wait(computer: String, waits_in_line: bool) -> Option<Self> {
        let line = {
            let mut lines = LINES.lock().unwrap();
            lines.retain(|_, line| line.strong_count() > 0);
            let known = lines.get(&computer).and_then(Weak::upgrade);
            known.unwrap_or_else(|| {
                let new = Arc::new(Semaphore::new(1));
                lines.insert(computer, Arc::downgrade(&new));
                new
            })
        };
        let line = if waits_in_line { line.acquire_owned().await.ok() } else { line.try_acquire_owned().ok() };
        Some(Self { _line: line?, _common: COMMON.acquire().await.ok()? })
    }
}

impl ProxyError {
    /// It does not pass by itself: the user has to change the settings, or to try again.
    pub fn needs_user(&self) -> bool {
        matches!(
            self.failure,
            Failure::LoginNeeded
                | Failure::OtherLogin
                | Failure::PasswordUnreadable
                | Failure::Unusable
                | Failure::ChoiceUnreadable
        )
    }

    pub(crate) fn password_unreadable(proxy: &str) -> Self {
        Self { proxy: proxy.to_owned(), failure: Failure::PasswordUnreadable }
    }

    pub(crate) fn unusable(proxy: &str) -> Self {
        Self { proxy: proxy.to_owned(), failure: Failure::Unusable }
    }

    pub(crate) fn choice_unreadable(file: &std::path::Path) -> Self {
        Self { proxy: file.display().to_string(), failure: Failure::ChoiceUnreadable }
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

    /// Connects to an address as people write it. This takes `ms_timeout` at most, and before it perhaps the time in line. A
    /// connection that does not wait `in_line` fails if another one to this computer does.
    pub async fn connect(&self, target: &str, ms_timeout: u64, in_line: bool) -> ResultType<Stream> {
        let target = DirectAddress::parse(target).ok_or_else(|| anyhow!("{target} is no address"))?;
        let port = target.port.unwrap_or(DIRECT_PORT as u16);
        // The zone of a link-local address means a network of this computer.
        let host = &target.host;
        if host.len() > 255 || !host.bytes().all(|byte| byte.is_ascii_graphic()) || host.contains('%') {
            return Err(self.error(Failure::ComputerNotReached));
        }
        self.unless_refused().map_err(|failure| self.error(failure))?;

        let begun = Instant::now();
        let mut socket = self.dial(ms_timeout).await?;
        let dialled = Instant::now();
        let turn = self.turn(in_url(host, port), in_line).await.map_err(|failure| self.error(failure))?;
        if dialled.elapsed() > STALE {
            socket = self.dial(ms_timeout).await?;
        }
        let left = Duration::from_millis(ms_timeout).saturating_sub(dialled - begun);
        timeout(left, self.ask(&mut socket, host, port, turn))
            .await
            .unwrap_or(Err(Failure::NoAnswer))
            .map_err(|failure| self.error(failure))?;
        // Its other end is the proxy. Nobody may look there for the computer.
        let local = socket.local_addr()?;
        Ok(Stream::Tcp(FramedStream::from(socket, local)))
    }

    async fn dial(&self, ms_timeout: u64) -> ResultType<TcpStream> {
        connect_socket_to(&self.name(), ms_timeout).await.map_err(|err| {
            log::info!("The proxy cannot be reached: {err}");
            self.error(Failure::NotReached)
        })
    }

    fn unless_refused(&self) -> Result<(), Failure> {
        match &KNOWN.lock().unwrap().refused {
            Some((refused, failure)) if refused == self => Err(*failure),
            _ => Ok(()),
        }
    }

    fn may_be_refused(&self) -> bool {
        let known = KNOWN.lock().unwrap();
        let is_accepted = known.accepted.as_ref().map_or(false, |(accepted, at)| accepted == self && at.elapsed() < TRUSTED);
        self.login.is_some() && !is_accepted
    }

    /// Returns when the login may be sent, which is at once if it was right a short time ago.
    async fn turn(&self, computer: String, in_line: bool) -> Result<Option<Turn>, Failure> {
        if !self.may_be_refused() {
            return Ok(None);
        }
        let turn = Turn::wait(computer, in_line).await.ok_or(Failure::NoAnswer)?;
        // Those before may have learned it.
        self.unless_refused()?;
        Ok(self.may_be_refused().then_some(turn))
    }

    /// Asks for `host`. When this returns, the next byte is the first one of the other computer.
    async fn ask(
        &self,
        proxy: &mut (impl AsyncRead + AsyncWrite + Unpin),
        host: &str,
        port: u16,
        turn: Option<Turn>,
    ) -> Result<(), Failure> {
        match self.kind {
            Kind::Socks5 => {
                // It answers this before it looks for the computer.
                self.learn(turn, self.log_in_socks5(proxy)).await?;
                self.ask_socks5(proxy, host, port).await
            }
            Kind::Http => self.learn(turn, self.ask_http(proxy, host, port)).await,
        }
    }

    /// Remembers what `answer` says about the login, and then lets the next one try.
    async fn learn(&self, mut turn: Option<Turn>, answer: impl Future<Output = Result<(), Failure>>) -> Result<(), Failure> {
        tokio::pin!(answer);
        let answer = match timeout(PATIENCE, &mut answer).await {
            Ok(answer) => answer,
            Err(_) => {
                turn = None;
                answer.await
            }
        };
        let mut known = KNOWN.lock().unwrap();
        match answer {
            Err(failure @ (Failure::LoginNeeded | Failure::OtherLogin)) => {
                *known = Known { refused: Some((self.clone(), failure)), accepted: None };
            }
            // It has looked for the computer.
            Ok(()) | Err(Failure::ComputerNotReached) => known.accepted = Some((self.clone(), Instant::now())),
            Err(_) => {}
        }
        drop(turn);
        answer
    }

    /// RFC 1928, and RFC 1929 for the login.
    async fn log_in_socks5(&self, proxy: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> Result<(), Failure> {
        const WITHOUT_LOGIN: u8 = 0;
        const WITH_LOGIN: u8 = 2;

        let methods: &[u8] = if self.login.is_some() { &[WITHOUT_LOGIN, WITH_LOGIN] } else { &[WITHOUT_LOGIN] };
        proxy.write_all(&[&[VERSION, methods.len() as u8], methods].concat()).await?;
        match (read(proxy).await?, &self.login) {
            ([VERSION, WITHOUT_LOGIN], _) => {}
            ([VERSION, WITH_LOGIN], Some((user, password))) => {
                let sized = |text: &str| [&[text.len() as u8], text.as_bytes()].concat();
                proxy.write_all(&[vec![1], sized(user), sized(password)].concat()).await?;
                match read(proxy).await {
                    Ok([_, 0]) => {}
                    Ok(_) => return Err(Failure::LoginNeeded),
                    // Some only hang up.
                    Err(err) if has_hung_up(&err) => return Err(Failure::LoginNeeded),
                    Err(err) => return Err(err.into()),
                }
            }
            ([VERSION, 0xff], Some(_)) => return Err(Failure::OtherLogin),
            // It wants a login, and there is none.
            ([VERSION, 0xff], None) => return Err(Failure::LoginNeeded),
            _ => return Err(Failure::Nonsense),
        }
        Ok(())
    }

    async fn ask_socks5(
        &self,
        proxy: &mut (impl AsyncRead + AsyncWrite + Unpin),
        host: &str,
        port: u16,
    ) -> Result<(), Failure> {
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
                b"407" if offers_basic(&answer) => Err(Failure::LoginNeeded),
                b"407" => Err(Failure::OtherLogin),
                [b'3' | b'4', ..] => Err(Failure::Refused),
                [b'5', ..] => Err(Failure::ComputerNotReached),
                _ => Err(Failure::Nonsense),
            },
            _ => Err(Failure::Nonsense),
        }
    }
}

/// The only login that this program has. RFC 9110, 11.7.1: a header can name several kinds, and there can be several headers.
fn offers_basic(answer: &[u8]) -> bool {
    let answer = String::from_utf8_lossy(answer).to_ascii_lowercase();
    let mut kinds = answer.lines().filter_map(|line| line.strip_prefix("proxy-authenticate:")).peekable();
    // Without the header, nothing speaks for another one.
    kinds.peek().is_none()
        || kinds.flat_map(|kinds| kinds.split(',')).any(|kind| kind.split_whitespace().next() == Some("basic"))
}

fn has_hung_up(err: &io::Error) -> bool {
    use io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    matches!(err.kind(), UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe)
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
