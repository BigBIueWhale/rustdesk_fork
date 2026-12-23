use super::*;
use crate::clipboard::{clipboard_listener, wire};
pub use crate::clipboard::{ClipboardContext, ClipboardSide};
pub use crate::clipboard::{CLIPBOARD_INTERVAL as INTERVAL, CLIPBOARD_NAME as NAME};
#[cfg(windows)]
use crate::ipc::{self, ClipboardFile, ClipboardNonFile, Data};
#[cfg(feature = "unix-file-copy-paste")]
pub use crate::{
    clipboard::{check_clipboard_files, FILE_CLIPBOARD_NAME as FILE_NAME},
    clipboard_file::unix_file_clip,
};
#[cfg(all(feature = "unix-file-copy-paste", target_os = "linux"))]
use clipboard::platform::unix::fuse::{init_fuse_context, uninit_fuse_context};
use clipboard_master::CallbackResult;
use std::{io, sync::Mutex, time::{Duration, Instant}};
#[cfg(windows)]
use tokio::runtime::Runtime;

/// What a viewer gets of the clip that is on this computer.
#[derive(Clone, Copy, PartialEq)]
enum Wanted {
    Files,
    AllButFiles,
    All,
}

/// The viewers that get it, and since when they wait.
static WANTED: Mutex<Vec<(i32, Wanted, Instant)>> = Mutex::new(Vec::new());
/// The viewers for which the next list of files is an answer, and no new copy.
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
static ANSWERED_WITH_FILES: Mutex<Vec<i32>> = Mutex::new(Vec::new());
/// Wakes the thread that answers them.
static ANSWERER: Mutex<Option<clipboard_listener::Waker>> = Mutex::new(None);
/// After a start of the system the first connection manager needs a few seconds, and after the loss of one the next one
/// comes half a minute later.
const MANAGER_STARTS: Duration = Duration::from_secs(45);

/// A viewer asks for the clip that was here when it came, because it has an older one or none. The thread of
/// the clipboard answers with the clip or with "nothing": a program can take a while to give its clip.
pub(super) fn answer_with_clip(conn_id: i32, files: bool) {
    let mut wanted = WANTED.lock().unwrap();
    // One answer is enough for somebody who asks again and again.
    wanted.retain(|(id, ..)| *id != conn_id);
    wanted.push((conn_id, if files { Wanted::All } else { Wanted::AllButFiles }, Instant::now()));
    drop(wanted);
    wake_answerer();
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
pub(super) fn is_asked_by(conn_id: i32) -> bool {
    take_wanted().iter().any(|(id, ..)| *id == conn_id)
}

/// In a function of its own, because the head of a loop would hold the lock until the end of the loop.
fn take_wanted() -> Vec<(i32, Wanted, Instant)> {
    std::mem::take(&mut *WANTED.lock().unwrap())
}

/// The files that follow on the way of their own were there before the viewer asked.
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
pub(super) fn files_answer(conn_id: i32) {
    let mut answered = ANSWERED_WITH_FILES.lock().unwrap();
    answered.retain(|id| *id != conn_id);
    answered.push(conn_id);
}

/// Whether the list of files that goes to a viewer now is such an answer.
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
pub(super) fn takes_files_as_answer(conn_id: i32) -> bool {
    let mut answered = ANSWERED_WITH_FILES.lock().unwrap();
    let before = answered.len();
    answered.retain(|id| *id != conn_id);
    answered.len() < before
}

/// Something was copied here just now. The viewer hears that first: an earlier clip can still be on its way, and what
/// is said of that one does not hold for this one.
fn send_copy(sp: &GenericService, clip: Message) {
    sp.send(wire::news(clipboard_news::Kind::Copied));
    sp.send(clip);
}

/// `answer` gets a viewer, what it wants, and whether this is the last time. It returns whether the viewer has its
/// answer. Meanwhile others can ask, or the same one again.
fn answer_all(mut answer: impl FnMut(i32, Wanted, bool) -> bool) {
    for (conn_id, wanted, since) in take_wanted() {
        if !answer(conn_id, wanted, since.elapsed() >= MANAGER_STARTS) {
            let mut waiting = WANTED.lock().unwrap();
            if !waiting.iter().any(|(id, ..)| *id == conn_id) {
                waiting.push((conn_id, wanted, since));
            }
        }
    }
}

fn wake_answerer() {
    if let Some(answerer) = ANSWERER.lock().unwrap().as_ref() {
        answerer.wake();
    }
}

/// A viewer may have files from now on.
#[cfg(feature = "unix-file-copy-paste")]
pub(super) fn offer_files(conn_id: i32) {
    let mut wanted = WANTED.lock().unwrap();
    if !wanted.iter().any(|(id, wanted, _)| *id == conn_id && *wanted != Wanted::AllButFiles) {
        wanted.push((conn_id, Wanted::Files, Instant::now()));
    }
    drop(wanted);
    wake_answerer();
}

/// How old the clip is that a viewer can ask for. What was copied at the login screen belongs to nobody.
pub(super) fn age_of_clip() -> Option<ClipAge> {
    crate::clipboard::age::of_clip().filter(|_| !crate::platform::is_login_screen())
}

struct Handler {
    ctx: Option<ClipboardContext>,
    #[cfg(target_os = "windows")]
    stream: Option<ipc::ConnectionTmpl<parity_tokio_ipc::ConnectionClient>>,
    #[cfg(target_os = "windows")]
    rt: Option<Runtime>,
    /// Since when a copy could not be read, because there is no connection manager.
    #[cfg(target_os = "windows")]
    unread_since: Option<Instant>,
}

pub fn new(name: String) -> GenericService {
    let svc = EmptyExtraFieldService::new(name, false);
    GenericService::run(&svc.clone(), run);
    svc.sp
}

fn run(sp: EmptyExtraFieldService) -> ResultType<()> {
    let result = follow_clipboard(&sp);
    // A viewer still waits. If nothing is there, it can send its own clip.
    if sp.name() == NAME {
        for (conn_id, ..) in take_wanted() {
            sp.send_to(wire::nothing_to_give(age_of_clip()), conn_id);
        }
    }
    result
}

fn follow_clipboard(sp: &EmptyExtraFieldService) -> ResultType<()> {
    #[cfg(all(feature = "unix-file-copy-paste", target_os = "linux"))]
    let _fuse_call_on_ret = {
        if sp.name() == FILE_NAME {
            Some(init_fuse_context(false).map(|_| crate::SimpleCallOnReturn {
                b: true,
                f: Box::new(|| {
                    uninit_fuse_context(false);
                }),
            }))
        } else {
            None
        }
    };

    let ctx = Some(ClipboardContext::new().map_err(|e| io::Error::new(io::ErrorKind::Other, e))?);
    let (_subscription, rx_cb_result) = clipboard_listener::subscribe(sp.name())?;
    let mut handler = Handler {
        ctx,
        #[cfg(target_os = "windows")]
        stream: None,
        #[cfg(target_os = "windows")]
        rt: None,
        #[cfg(target_os = "windows")]
        unread_since: None,
    };

    if sp.name() == NAME {
        *ANSWERER.lock().unwrap() = Some(rx_cb_result.waker());
    }
    while sp.ok() {
        if sp.name() == NAME {
            answer_all(|conn_id, wanted, is_last_time| handler.answer(sp, conn_id, wanted, is_last_time));
        }
        match rx_cb_result.recv_timeout(Duration::from_millis(INTERVAL)) {
            Some(CallbackResult::Next) => {
                #[cfg(feature = "unix-file-copy-paste")]
                if sp.name() == FILE_NAME {
                    handler.check_clipboard_file();
                    continue;
                }
                if let Some(msg) = handler.get_clipboard_msg(sp) {
                    send_copy(sp, msg);
                }
            }
            Some(CallbackResult::Stop) => {
                log::debug!("Clipboard listener stopped");
                break;
            }
            Some(CallbackResult::StopWithError(err)) => {
                bail!("Clipboard listener stopped with error: {}", err);
            }
            None => {
                #[cfg(target_os = "windows")]
                if sp.name() == NAME && handler.unread_since.is_some() {
                    if let Some(msg) = handler.get_clipboard_msg(sp) {
                        send_copy(sp, msg);
                    }
                }
            }
        }
    }

    Ok(())
}

// R-X13 (§8): the clipboard-text decode helpers (WAYLAND_CLIPBOARD_SKIP_CHECK_MAX_UTF8_BYTES +
// decode_utf8_prefix + decode_text_clipboard) fed only should_skip_wayland_clipboard_sync's
// echo-suppression check, removed with the Wayland clipboard-input path.

// R-X13 (§8): should_skip_wayland_clipboard_sync + is_recent_wayland_clipboard_input (the Wayland
// clipboard-input echo-suppression filter, fed by the excised uinput clipboard-paste injection) are
// removed — nothing self-injects clipboard text any more, so there is no echo to suppress.

impl Handler {
    /// Returns whether the viewer has its answer. On Windows the clip comes from the connection manager, which may
    /// not be there yet.
    fn answer(&mut self, sp: &GenericService, conn_id: i32, wanted: Wanted, is_last_time: bool) -> bool {
        #[cfg(feature = "unix-file-copy-paste")]
        if wanted != Wanted::AllButFiles && self.announce_files_to(conn_id) {
            return true;
        }
        if wanted == Wanted::Files {
            // What is there are no files. The viewer may have asked for it before, and it can still be on its way.
            sp.send_to(wire::nothing_to_give(age_of_clip()), conn_id);
            return true;
        }
        #[cfg(not(target_os = "windows"))]
        let clip = {
            let _ = is_last_time;
            // Also what another viewer has brought here.
            crate::clipboard::read_for_viewer(&mut self.ctx)
        };
        #[cfg(target_os = "windows")]
        let clip = match self.read_clip_for(sp, |id| id == conn_id, true) {
            Ok(clip) => clip,
            Err(_) if !is_last_time => return false,
            Err(error) => {
                log::error!("the clip that a viewer wants cannot be read: {error}");
                None
            }
        };
        let is_taken_back = clip.as_ref().is_some_and(wire::is_taken_back);
        // What cannot be sent is still newer than the clip of the viewer.
        let nothing = || wire::nothing_to_give(age_of_clip().filter(|_| !is_taken_back));
        sp.send_to(clip.filter(|_| !is_taken_back).unwrap_or_else(nothing), conn_id);
        true
    }

    #[cfg(feature = "unix-file-copy-paste")]
    fn announce_files_to(&mut self, conn_id: i32) -> bool {
        let urls = check_clipboard_files(&mut self.ctx, ClipboardSide::Host, false).unwrap_or_default();
        #[cfg(target_os = "macos")]
        if crate::clipboard::is_file_url_set_by_rustdesk(&urls) {
            return false;
        }
        if urls.is_empty() {
            return false;
        }
        match clipboard::platform::unix::serv_files::list_local_files(&urls) {
            Ok(files) => {
                files_answer(conn_id);
                clipboard::announce_files(conn_id, files, unix_file_clip::get_format_list());
            }
            Err(error) => {
                log::error!("the files that a viewer wants cannot be listed: {error}");
                return false;
            }
        }
        true
    }

    #[cfg(feature = "unix-file-copy-paste")]
    fn check_clipboard_file(&mut self) {
        let changes = clipboard_listener::changes();
        if let Some(urls) = check_clipboard_files(&mut self.ctx, ClipboardSide::Host, false) {
            if !urls.is_empty() {
                if crate::clipboard::is_file_url_set_by_rustdesk(&urls) {
                    return;
                }
                match clipboard::platform::unix::serv_files::sync_files(&urls) {
                    // It took a while to list a large folder. Something else was copied since.
                    Ok(()) if clipboard_listener::changes() != changes => {}
                    Ok(()) => {
                        // Use `send_data()` here to reuse `handle_file_clip()` in `connection.rs`.
                        hbb_common::allow_err!(clipboard::send_data(
                            0,
                            unix_file_clip::get_format_list()
                        ));
                    }
                    Err(e) => {
                        log::error!("Failed to sync clipboard files: {}", e);
                        clipboard::tell_unreadable_copy(false, &e);
                    }
                }
            }
        }
    }

    fn get_clipboard_msg(&mut self, sp: &GenericService) -> Option<Message> {
        #[cfg(not(target_os = "windows"))]
        let _ = sp;

        #[cfg(target_os = "windows")]
        return match self.read_clip_for(sp, |_| true, false) {
            Ok(clip) => {
                self.unread_since = None;
                clip
            }
            Err(error) => {
                // It is starting, or another one takes the place of a lost one. The clip is still there then.
                let since = *self.unread_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= MANAGER_STARTS {
                    log::error!("Failed to read clipboard from cm: {error}");
                    self.unread_since = None;
                }
                None
            }
        };

        #[cfg(target_os = "linux")]
        {
            // R-X13 (§8): the should_skip_wayland_clipboard_sync echo-suppression filter (which
            // skipped syncing clipboard text the server had just INJECTED via the Wayland uinput
            // clipboard-paste input) is removed — the uinput injection is excised, so nothing
            // self-injects to echo-suppress, and on the pinned-X11 fork the filter already returned
            // false (the is_x11 early-return). Peek + sync the host clipboard unconditionally.
            crate::clipboard::peek_clipboard(&mut self.ctx, ClipboardSide::Host, false)
        }
        #[cfg(target_os = "macos")]
        {
            crate::clipboard::check_clipboard(&mut self.ctx, ClipboardSide::Host, false)
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        None
    }

    /// Reads the clip with the rights of one of the connections for which `is_reader` holds. What a viewer has brought
    /// here counts only if `also_brought` is set.
    #[cfg(target_os = "windows")]
    fn read_clip_for(
        &mut self,
        sp: &GenericService,
        is_reader: impl Fn(i32) -> bool,
        also_brought: bool,
    ) -> ResultType<Option<Message>> {
        if crate::common::is_server() && crate::platform::is_root() {
            let Some(authority) = sp.cm_clipboard_authorities().into_iter().find(|authority| is_reader(authority.id)) else {
                bail!("No subscribed CM clipboard authority available");
            };
            let changes = clipboard_listener::changes();
            let clipboards = self.read_clipboard_from_cm_ipc(authority, also_brought)?;
            // If something else was copied since, the listener comes again.
            if clipboards.is_empty() || clipboard_listener::changes() != changes {
                return Ok(None);
            }
            let mut msg = Message::new();
            msg.set_multi_clipboards(MultiClipboards { clipboards, ..Default::default() });
            return Ok(Some(msg));
        }
        Ok(crate::clipboard::check_clipboard(&mut self.ctx, ClipboardSide::Host, also_brought))
    }

    #[cfg(windows)]
    fn read_clipboard_from_cm_ipc(
        &mut self,
        authority: ipc::CmClipboardAuthority,
        also_brought: bool,
    ) -> ResultType<Vec<Clipboard>> {
        if self.rt.is_none() {
            self.rt = Some(Runtime::new()?);
        }
        let Some(rt) = &self.rt else {
            bail!("failed to get tokio runtime");
        };
        let mut stream = self.stream.take();
        let result: ResultType<Vec<Clipboard>> = rt.block_on(async {
            // A large picture takes its time to be read, converted and handed over.
            hbb_common::timeout(15_000, async {
                if stream.is_none() {
                    stream = Some(crate::server::connect_authenticated_cm(100, "--cm").await?);
                }
                let Some(stream) = stream.as_mut() else {
                    bail!("failed to get CM clipboard stream");
                };
                stream.set_max_packet_length(ClipboardNonFile::METADATA_FRAME_BYTES);
                stream.send(&authorized_clipboard_non_file_request(&authority, also_brought)).await?;
                let mut monitor_ready_seen = false;
                loop {
                    match stream.next().await? {
                        Some(Data::ClipboardNonFile(Some((err, contents)))) => {
                            if !err.is_empty() {
                                bail!("{}", err);
                            }
                            let raw_len = ClipboardNonFile::raw_content_len(&contents)?;
                            let raw = if raw_len != 0 {
                                stream.set_max_packet_length(raw_len);
                                let raw = stream.next_raw().await?;
                                stream.set_max_packet_length(ClipboardNonFile::METADATA_FRAME_BYTES);
                                raw
                            } else {
                                hbb_common::bytes::BytesMut::new()
                            };
                            return Ok(ClipboardNonFile::restore_raw_contents(contents, raw)?);
                        }
                        Some(Data::ClipboardFile(ClipboardFile::MonitorReady))
                            if !monitor_ready_seen => {
                                monitor_ready_seen = true;
                            }
                        _ => {
                            bail!("failed to get clipboard data from cm");
                        }
                    }
                }
            }).await?
        });
        if result.is_ok() {
            self.stream = stream;
        }
        result
    }
}

#[cfg(windows)]
fn authorized_clipboard_non_file_request(authority: &ipc::CmClipboardAuthority, also_brought: bool) -> Data {
    Data::AuthorizedClipboardNonFile {
        also_brought,
        id: authority.id,
        conn_type: authority.conn_type,
        cm_auth_token: authority.cm_auth_token.clone(),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{clipboard::age, server::connection::ControlEgressItem};
    use hbb_common::futures::FutureExt;

    /// There is no clipboard where this runs.
    #[test]
    fn a_viewer_that_asks_gets_an_answer_and_nobody_else() {
        let service = EmptyExtraFieldService::new(NAME.to_owned(), false);
        let mut receivers = Vec::new();
        for id in [31, 32] {
            let (sender, receiver) = crate::server::connection::control_egress_channel();
            service.on_subscribe(ConnInner::new(id, Some(sender), None));
            receivers.push(receiver);
        }
        #[cfg(feature = "unix-file-copy-paste")]
        let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
        std::env::set_var("DISPLAY", ":nowhere");
        // The older clip of the viewer may not replace one that is there but cannot be read.
        for (set_age, keeps_clip) in [(age::testing::nothing as fn(), false), (|| age::testing::copied(3_600_000), true)] {
            set_age();
            for _ in 0..3 { answer_with_clip(32, true); }
            assert!(run(service.clone()).is_err());
            let mut sent = |index: usize| receivers[index].recv().now_or_never().flatten();
            assert!(sent(0).is_none());
            assert!(matches!(sent(1), Some(ControlEgressItem::Message(answer))
                if wire::is_nothing(&answer) && wire::age_of_kept_clip(&answer).is_some() == keeps_clip));
            assert!(sent(1).is_none());
            assert!(WANTED.lock().unwrap().is_empty());
        }
    }

    /// An earlier clip can still be on its way to the viewer, and that one may be older than what is there.
    #[test]
    fn a_new_copy_is_announced_before_it_comes() {
        let service = EmptyExtraFieldService::new(NAME.to_owned(), false);
        let (sender, mut receiver) = crate::server::connection::control_egress_channel();
        service.on_subscribe(ConnInner::new(33, Some(sender), None));
        let mut clip = Message::new();
        clip.set_multi_clipboards(MultiClipboards { clipboards: vec![Default::default()], ..Default::default() });
        service.snapshot(|_| Ok(())).unwrap();
        send_copy(&service, clip);
        let mut sent = || match receiver.recv().now_or_never().flatten() {
            Some(ControlEgressItem::Message(message)) => message,
            _ => panic!("nothing is sent"),
        };
        assert!(wire::age_of_copy(&sent()).unwrap().is_none());
        assert!(wire::is_clip(&sent()));
    }

    /// The viewer may have files now, but a text is there. It can have asked for that before, and what "nothing" says
    /// must not make it send its older clip.
    #[test]
    fn a_question_for_files_says_that_something_else_is_there() {
        #[cfg(feature = "unix-file-copy-paste")]
        let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
        std::env::set_var("DISPLAY", ":nowhere");
        let service = EmptyExtraFieldService::new(NAME.to_owned(), false);
        let (sender, mut receiver) = crate::server::connection::control_egress_channel();
        service.on_subscribe(ConnInner::new(34, Some(sender), None));
        age::testing::copied(3_600_000);
        assert!(Handler { ctx: None }.answer(&service, 34, Wanted::Files, false));
        assert!(matches!(receiver.recv().now_or_never().flatten(), Some(ControlEgressItem::Message(answer))
            if wire::age_of_kept_clip(&answer).is_some_and(|age| age.at_least >= 3_600_000)));
    }

    /// On Windows the connection manager may still be starting, and then the question has to wait. Reading a clip can
    /// take seconds, and no other session may stand still for that.
    #[test]
    fn a_question_waits_for_the_manager_and_holds_up_no_other() {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            answer_with_clip(51, false);
            let mut asked = Vec::new();
            answer_all(|id, _, is_last_time| {
                assert!(!is_last_time);
                // Another session asks, and so does the same one once more.
                for id in [52, 51] { answer_with_clip(id, false); }
                asked.push(id);
                false
            });
            for is_answered in [false, true, true] {
                answer_all(|id, _, _| { asked.push(id); is_answered });
            }
            sender.send(asked).unwrap();
        });
        assert_eq!(receiver.recv_timeout(Duration::from_secs(5)).unwrap(), [51, 52, 51, 52, 51]);
        assert!(WANTED.lock().unwrap().is_empty());
    }

    #[test]
    fn the_host_names_the_age_of_its_clip() {
        #[cfg(feature = "unix-file-copy-paste")]
        let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
        age::testing::nothing();
        assert!(age_of_clip().is_none());
        age::testing::copied(3_600_000);
        let age = age_of_clip().unwrap();
        assert!((3_600_000..3_605_000).contains(&age.at_least) && age.at_most == Some(age.at_least));
        age::testing::unknown();
        assert!(age_of_clip().is_none());
    }

    #[tokio::test]
    #[ignore = "needs an X server: runs in the VM with --native-tests x11"]
    async fn the_clip_that_was_here_before_goes_to_the_viewer_that_asks() {
        let text = arboard::ClipboardData::Text("office".to_owned());
        crate::clipboard::set_native_clipboard_data(vec![text], ClipboardSide::Host).unwrap();
        let service = EmptyExtraFieldService::new(NAME.to_owned(), false);
        let mut receivers = Vec::new();
        for id in [41, 42] {
            let (sender, receiver) = crate::server::connection::control_egress_channel();
            service.on_subscribe(ConnInner::new(id, Some(sender), None));
            receivers.push(receiver);
        }
        let followed = service.clone();
        let thread = std::thread::spawn(move || run(followed));
        answer_with_clip(42, false);
        let answer = hbb_common::timeout(5_000, receivers[1].recv()).await.unwrap().unwrap();
        let ControlEgressItem::Message(answer) = answer else { panic!("the connection has failed") };
        let Some(message::Union::MultiClipboards(clips)) = &answer.union else { panic!("{answer:?}") };
        assert!(clips.clipboards.iter().any(|clip| clip.content.as_ref() == b"office"), "{clips:?}");
        assert!(receivers[0].recv().now_or_never().is_none());
        // The user may paste at once.
        let begin = Instant::now();
        for _ in 0..6 {
            answer_with_clip(42, false);
            hbb_common::timeout(5_000, receivers[1].recv()).await.unwrap().unwrap();
        }
        assert!(begin.elapsed() < Duration::from_millis(600), "{:?}", begin.elapsed());
        for id in [41, 42] { service.on_unsubscribe(id); }
        thread.join().unwrap().unwrap();
    }
}
