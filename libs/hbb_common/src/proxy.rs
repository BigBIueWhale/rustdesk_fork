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
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock, Weak,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    net::TcpStream,
    runtime::Runtime,
    sync::{oneshot, Notify, OwnedSemaphorePermit, Semaphore},
    time::{sleep, timeout},
};

/// Of SOCKS.
const VERSION: u8 = 5;
/// More than any proxy says before it lets the data through.
const LONGEST_ANSWER: usize = 8 * 1024;
/// So long an HTTP proxy that has accepted a login counts as one that accepts it. It says so only together with what it has to
/// say about the computer, which can take long.
const TRUSTED_HTTP: Duration = Duration::from_secs(60);
/// So long after a login that was accepted nobody waits, so that a browser can open many connections through a tunnel. SOCKS5
/// has an answer of its own for the login, so there it costs little to let the first one try it again afterwards. That is not
/// for a search: it would renew this by itself all the time.
const FRESH: Duration = Duration::from_secs(2);
/// So many logins may be without an answer then. A refusal often takes two seconds.
const MOST_UNANSWERED: usize = 2;
/// After so long without an answer from an HTTP proxy, the next login may follow. It is probably looking for a computer that is
/// away, and can be silent for minutes.
const HTTP_SILENCE: Duration = Duration::from_secs(3);
/// SOCKS5 has only the login to answer. After this, the connection is probably dead.
const SOCKS5_SILENCE: Duration = Duration::from_secs(10);
/// So long somebody listens for the answer to a login, also if the connection has been given up before. Some proxies wait
/// before they refuse one.
const LISTENS: Duration = Duration::from_secs(60);
/// A proxy may hang up a connection that has said nothing for so long.
const STALE: Duration = Duration::from_secs(5);
/// For another one then, while others may wait behind.
const REDIAL: Duration = Duration::from_secs(3);
/// For the first answer of SOCKS5, before the login is sent.
const GREETING: Duration = Duration::from_secs(3);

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
    /// `proxy` is the file or the folder then.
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
                write!(f, "{{{proxy}}} cannot be read. It says whether to use a proxy. Choose it again in the settings.")
            }
        }
    }
}

impl std::error::Error for ProxyError {}

/// What a proxy has said about a login. In a company this is often the one of the user for everything there, and a few wrong
/// attempts lock it. So all connections of the program share this: a login that was refused is not sent again until the user
/// changes the settings or tries again himself.
struct Login {
    /// With the user name and the password. Other settings are another login, and nothing of the one counts for the other.
    proxy: Proxy,
    refused: Option<Failure>,
    /// When the last one was sent that was accepted. The answer can come a minute later, and says nothing about that minute.
    accepted: Option<Instant>,
    /// Those that were sent and have no answer yet, each with a number of its own.
    unanswered: Vec<(u64, Instant)>,
}

static LOGINS: Mutex<Vec<Login>> = Mutex::new(Vec::new());
/// There is an answer, or nobody waits for one any more.
static NEWS: Notify = Notify::const_new();

/// What is known about the login that this proxy gets.
fn with_login<T>(proxy: &Proxy, action: impl FnOnce(&mut Login) -> T) -> T {
    let mut logins = LOGINS.lock().unwrap();
    let index = logins.iter().position(|login| login.proxy == *proxy).unwrap_or_else(|| {
        logins.push(Login { proxy: proxy.clone(), refused: None, accepted: None, unanswered: Vec::new() });
        logins.len() - 1
    });
    action(&mut logins[index])
}

/// The user wants to try the settings once more, or has changed them.
pub fn may_log_in_again() {
    let mut logins = LOGINS.lock().unwrap();
    // The former ones are of no use any more, except for an answer that is still on its way.
    logins.retain(|login| !login.unanswered.is_empty());
    logins.iter_mut().for_each(|login| login.refused = None);
}

/// When the next login may be sent.
enum Next {
    Now,
    At(Instant),
    /// It was refused.
    Never(Failure),
}

impl Login {
    fn next(&self, now: Instant, is_search: bool) -> Next {
        if let Some(failure) = self.refused {
            return Next::Never(failure);
        }
        let Some(last_sent) = self.unanswered.iter().map(|(_, at)| *at).max() else { return Next::Now };
        let was_right_within = |time| self.accepted.map_or(false, |at| now.duration_since(at) < time);
        let is_http = self.proxy.kind == Kind::Http;
        let silence = if is_http { HTTP_SILENCE } else { SOCKS5_SILENCE };
        if !is_search && was_right_within(FRESH)
            || is_http && was_right_within(TRUSTED_HTTP) && self.unanswered.len() < MOST_UNANSWERED
            || now.duration_since(last_sent) >= silence
        {
            return Next::Now;
        }
        Next::At(last_sent + silence)
    }
}

/// A login on its way. It counts until there is an answer, or until this goes.
struct Sent {
    number: u64,
    proxy: Proxy,
    at: Instant,
    /// Its other end learns when this goes.
    _is_open: oneshot::Sender<()>,
}

impl Sent {
    /// Notes the login if it may be sent now, or says when that is. As long as there is no answer, or none for a while, this one
    /// keeps the place of its computer: the next one to the same does not come into the common line.
    fn if_allowed(proxy: &Proxy, is_search: bool, place: &mut Option<OwnedSemaphorePermit>) -> Result<Self, Next> {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let at = Instant::now();
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        with_login(proxy, |login| match login.next(at, is_search) {
            Next::Now => Ok(login.unanswered.push((number, at))),
            next => Err(next),
        })?;
        let (is_open, answered) = oneshot::channel();
        if let Some(place) = place.take() {
            tokio::spawn(async move {
                timeout(HTTP_SILENCE, answered).await.ok();
                drop(place);
            });
        }
        Ok(Self { number, proxy: proxy.clone(), at, _is_open: is_open })
    }

    /// Remembers what the answer says about the login.
    fn learn(self, answer: &Result<(), Failure>) {
        with_login(&self.proxy, |login| match answer {
            // Not if one that was sent later was right.
            Err(failure @ (Failure::LoginNeeded | Failure::OtherLogin)) if login.accepted.map_or(true, |at| at <= self.at) => {
                login.refused = Some(*failure);
                login.accepted = None;
            }
            // It has looked for the computer.
            Ok(()) | Err(Failure::ComputerNotReached) => login.accepted = login.accepted.max(Some(self.at)),
            Err(_) => {}
        })
    }

    /// Returns when nobody needs to listen for the answer any more: it is there, or a login that was sent later was right.
    fn is_settled(&self) -> impl Future<Output = ()> {
        let (proxy, number, sent_at) = (self.proxy.clone(), self.number, self.at);
        async move {
            loop {
                let news = NEWS.notified();
                tokio::pin!(news);
                news.as_mut().enable();
                let is_settled = with_login(&proxy, |login| {
                    login.unanswered.iter().all(|(other, _)| *other != number) || login.accepted.map_or(false, |at| at > sent_at)
                });
                if is_settled {
                    return;
                }
                news.await;
            }
        }
    }
}

impl Drop for Sent {
    fn drop(&mut self) {
        with_login(&self.proxy, |login| login.unanswered.retain(|(number, _)| *number != self.number));
        NEWS.notify_waiters();
    }
}

/// Where the logins wait until the next one may be sent. Each computer has a line of its own, and only the first of it stands in
/// the common one. So many connections to a computer that is away do not keep those to another waiting.
static COMMON: Semaphore = Semaphore::const_new(1);
static LINES: Mutex<BTreeMap<String, Weak<Semaphore>>> = Mutex::new(BTreeMap::new());

fn line_of(computer: &str) -> Arc<Semaphore> {
    let mut lines = LINES.lock().unwrap();
    lines.retain(|_, line| line.strong_count() > 0);
    if let Some(known) = lines.get(computer).and_then(Weak::upgrade) {
        return known;
    }
    let new = Arc::new(Semaphore::new(1));
    lines.insert(computer.to_owned(), Arc::downgrade(&new));
    new
}

/// The questions to a proxy run here and not in the session that asks. That one can end, or do nothing for a while because its
/// window is behind others, and then it would hold up everybody else or miss the answer.
fn questions() -> io::Result<&'static Runtime> {
    static QUESTIONS: OnceLock<Runtime> = OnceLock::new();
    if QUESTIONS.get().is_none() {
        let new = tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("proxy").enable_all().build()?;
        // Another connection may have been faster.
        if let Err(second) = QUESTIONS.set(new) {
            second.shutdown_background();
        }
    }
    QUESTIONS.get().ok_or_else(|| io::ErrorKind::Other.into())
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

    /// Connects to an address as people write it. That takes `ms_timeout` at most, and before it perhaps as long in line. A
    /// connection that does not wait `in_line` fails if another one to this computer does.
    pub async fn connect(&self, target: &str, ms_timeout: u64, in_line: bool) -> ResultType<Stream> {
        let target = DirectAddress::parse(target).ok_or_else(|| anyhow!("{target} is no address"))?;
        let port = target.port.unwrap_or(DIRECT_PORT as u16);
        // The zone of a link-local address means a network of this computer.
        let host = target.host;
        if host.len() > 255 || !host.bytes().all(|byte| byte.is_ascii_graphic()) || host.contains('%') {
            return Err(self.error(Failure::ComputerNotReached));
        }
        self.unless_refused().map_err(|failure| self.error(failure))?;

        let (tell, answer) = oneshot::channel();
        let limit = Duration::from_millis(ms_timeout);
        questions()?.spawn(self.clone().question(host, port, limit, in_line, tell));
        let socket = answer.await.unwrap_or(Err(Failure::NoAnswer)).map_err(|failure| self.error(failure))?;
        let socket = TcpStream::from_std(socket)?;
        // Its other end is the proxy. Nobody may look there for the computer.
        let local = socket.local_addr()?;
        Ok(Stream::Tcp(FramedStream::from(socket, local)))
    }

    /// Asks for a connection and says how it went. If nobody waits for that any more, this still listens for the answer to a
    /// login, because the next one must not be sent if it was refused.
    async fn question(self, host: String, port: u16, limit: Duration, in_line: bool, mut tell: oneshot::Sender<Result<std::net::TcpStream, Failure>>) {
        let computer = in_url(&host, port);
        let ready = tokio::select! {
            ready = self.get_ready(&computer, limit, in_line) => ready,
            _ = tell.closed() => return,
        };
        let (mut socket, sent, left) = match ready {
            Ok(ready) => ready,
            Err(failure) => {
                tell.send(Err(failure)).ok();
                return;
            }
        };
        let is_settled = sent.as_ref().map(Sent::is_settled);
        let answer = {
            let answer = self.ask(&mut socket, &host, port, sent);
            tokio::pin!(answer);
            let in_time = tokio::select! {
                answer = timeout(left, &mut answer) => answer.ok(),
                _ = tell.closed() => None,
            };
            match in_time {
                Some(answer) => answer,
                None => {
                    tell.send(Err(Failure::NoAnswer)).ok();
                    if let Some(is_settled) = is_settled {
                        tokio::select! {
                            _ = timeout(LISTENS, answer) => {}
                            _ = is_settled => {}
                        }
                    }
                    return;
                }
            }
        };
        tell.send(answer.and_then(|()| Ok(socket.into_std()?))).ok();
    }

    /// Connects to the proxy, and returns when the login may be sent, with the time that is left for the answer.
    async fn get_ready(&self, computer: &str, limit: Duration, in_line: bool) -> Result<(TcpStream, Option<Sent>, Duration), Failure> {
        let begun = Instant::now();
        let mut socket = self.dial(limit).await?;
        let mut dialled = Instant::now();
        let left = limit.saturating_sub(dialled - begun);
        if self.login.is_none() {
            return Ok((socket, None, left));
        }
        let wait = async {
            let line = line_of(computer);
            // Mostly there is nobody to wait for.
            let mut place = line.clone().try_acquire_owned().ok();
            match Sent::if_allowed(self, !in_line, &mut place) {
                Ok(sent) => return Ok(sent),
                Err(Next::Never(failure)) => return Err(failure),
                Err(_) => {}
            }
            if place.is_none() && in_line {
                place = line.acquire_owned().await.ok();
            }
            if place.is_none() {
                return Err(Failure::NoAnswer);
            }
            let _first = COMMON.acquire().await.map_err(|_| Failure::NoAnswer)?;
            loop {
                let news = NEWS.notified();
                tokio::pin!(news);
                news.as_mut().enable();
                if dialled.elapsed() > STALE {
                    socket = self.dial(REDIAL).await?;
                    dialled = Instant::now();
                }
                match Sent::if_allowed(self, !in_line, &mut place) {
                    Ok(sent) => return Ok(sent),
                    Err(Next::Never(failure)) => return Err(failure),
                    Err(Next::At(next)) => {
                        tokio::select! {
                            _ = sleep(next.saturating_duration_since(Instant::now())) => {}
                            _ = news => {}
                        }
                    }
                    Err(Next::Now) => {}
                }
            }
        };
        let sent = timeout(limit, wait).await.unwrap_or(Err(Failure::NoAnswer))?;
        Ok((socket, Some(sent), left))
    }

    async fn dial(&self, limit: Duration) -> Result<TcpStream, Failure> {
        connect_socket_to(&self.name(), limit.as_millis() as u64).await.map_err(|err| {
            log::info!("The proxy cannot be reached: {err}");
            Failure::NotReached
        })
    }

    fn unless_refused(&self) -> Result<(), Failure> {
        with_login(self, |login| login.refused.map_or(Ok(()), Err))
    }

    /// Asks for `host`. When this returns, the next byte is the first one of the other computer.
    async fn ask(
        &self,
        proxy: &mut (impl AsyncRead + AsyncWrite + Unpin),
        host: &str,
        port: u16,
        sent: Option<Sent>,
    ) -> Result<(), Failure> {
        let learn = |answer: Result<(), Failure>| {
            if let Some(sent) = sent {
                sent.learn(&answer);
            }
            answer
        };
        match self.kind {
            Kind::Socks5 => {
                // It answers this before it looks for the computer.
                learn(self.log_in_socks5(proxy).await)?;
                self.ask_socks5(proxy, host, port).await
            }
            Kind::Http => learn(self.ask_http(proxy, host, port).await),
        }
    }

    /// RFC 1928, and RFC 1929 for the login.
    async fn log_in_socks5(&self, proxy: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> Result<(), Failure> {
        const WITHOUT_LOGIN: u8 = 0;
        const WITH_LOGIN: u8 = 2;

        let methods: &[u8] = if self.login.is_some() { &[WITHOUT_LOGIN, WITH_LOGIN] } else { &[WITHOUT_LOGIN] };
        let greeting = async {
            proxy.write_all(&[&[VERSION, methods.len() as u8], methods].concat()).await?;
            read(proxy).await
        };
        // The others wait until the login is answered, but not for a proxy that does not even greet.
        let method = timeout(GREETING, greeting).await.map_err(|_| Failure::NoAnswer)??;
        match (method, &self.login) {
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
