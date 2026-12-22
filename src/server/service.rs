use super::*;
use std::{
    collections::HashSet,
    ops::{Deref, DerefMut},
    thread::{self, JoinHandle},
    time,
};

pub trait Service: Send + Sync {
    fn name(&self) -> String;
    fn on_subscribe(&self, sub: ConnInner);
    fn on_unsubscribe(&self, id: i32);
    fn is_subed(&self, id: i32) -> bool;
    fn stop(&self);
    fn is_finished(&self) -> bool;
    fn join(&self);
    fn get_option(&self, opt: &str) -> Option<String>;
    fn set_option(&self, opt: &str, val: &str) -> Option<String>;
    fn ok(&self) -> bool;
}

pub trait Subscriber: Default + Send + Sync + 'static {
    fn id(&self) -> i32;
    fn send(&mut self, msg: Arc<Message>);
}

#[derive(Default)]
pub struct ServiceInner<T: Subscriber + From<ConnInner>> {
    name: String,
    handle: Option<JoinHandle<()>>,
    subscribes: HashMap<i32, T>,
    new_subscribes: HashMap<i32, T>,
    active: bool,
    need_snapshot: bool,
    options: HashMap<String, String>,
    // Video services survive encoder/capture-loop restarts. Keeping the wire generation here
    // prevents a restarted controller from reusing a generation on a live authenticated session.
    video_frame_generation: u64,
}

pub trait Reset {
    fn reset(&mut self);
    fn init(&mut self) {}
}

pub struct ServiceTmpl<T: Subscriber + From<ConnInner>>(Arc<RwLock<ServiceInner<T>>>);
pub struct ServiceSwap<T: Subscriber + From<ConnInner>>(ServiceTmpl<T>);
pub type GenericService = ServiceTmpl<ConnInner>;
pub const HIBERNATE_TIMEOUT: u64 = 30;
pub const MAX_ERROR_TIMEOUT: u64 = 1_000;
pub const SERVICE_OPTION_VALUE_TRUE: &str = "1";
pub const SERVICE_OPTION_VALUE_FALSE: &str = "0";

#[derive(Clone)]
pub struct EmptyExtraFieldService {
    pub sp: GenericService,
}

impl Deref for EmptyExtraFieldService {
    type Target = ServiceTmpl<ConnInner>;

    fn deref(&self) -> &Self::Target {
        &self.sp
    }
}

impl DerefMut for EmptyExtraFieldService {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.sp
    }
}

impl EmptyExtraFieldService {
    pub fn new(name: String, need_snapshot: bool) -> Self {
        Self {
            sp: GenericService::new(name, need_snapshot),
        }
    }
}

impl<T: Subscriber + From<ConnInner>> ServiceInner<T> {
    fn send_new_subscribes(&mut self, msg: Arc<Message>) {
        for s in self.new_subscribes.values_mut() {
            s.send(msg.clone());
        }
    }

    fn swap_new_subscribes(&mut self) {
        for (_, s) in self.new_subscribes.drain() {
            self.subscribes.insert(s.id(), s);
        }
        debug_assert!(self.new_subscribes.is_empty());
    }

    #[inline]
    fn has_subscribes(&self) -> bool {
        self.subscribes.len() > 0 || self.new_subscribes.len() > 0
    }

    /// The thread of the service sleeps (`thread::park`) while nobody subscribes. What it has to know changes
    /// first, and then this wakes it. If it is not asleep yet, its next sleep ends at once, so nothing is lost.
    fn wake(&self) {
        if let Some(handle) = &self.handle {
            handle.thread().unpark();
        }
    }
}

impl<T: Subscriber + From<ConnInner>> Service for ServiceTmpl<T> {
    #[inline]
    fn name(&self) -> String {
        self.0.read().unwrap().name.clone()
    }

    fn is_subed(&self, id: i32) -> bool {
        self.0.read().unwrap().subscribes.get(&id).is_some()
            || self.0.read().unwrap().new_subscribes.get(&id).is_some()
    }

    fn on_subscribe(&self, sub: ConnInner) {
        let mut lock = self.0.write().unwrap();
        if lock.subscribes.get(&sub.id()).is_some() {
            return;
        }
        if lock.need_snapshot {
            lock.new_subscribes.insert(sub.id(), sub.into());
        } else {
            lock.subscribes.insert(sub.id(), sub.into());
        }
        lock.wake();
    }

    fn on_unsubscribe(&self, id: i32) {
        let mut lock = self.0.write().unwrap();
        if let None = lock.subscribes.remove(&id) {
            lock.new_subscribes.remove(&id);
        }
    }

    fn stop(&self) {
        let mut lock = self.0.write().unwrap();
        lock.active = false;
        lock.wake();
    }

    fn is_finished(&self) -> bool {
        self.0.read().unwrap().handle.as_ref().map_or(true, JoinHandle::is_finished)
    }

    fn join(&self) {
        self.stop();
        let handle = self.0.write().unwrap().handle.take();
        if let Some(handle) = handle {
            if let Err(e) = handle.join() {
                log::error!("Failed to join thread for service {}, {:?}", self.name(), e);
            }
        }
    }

    fn get_option(&self, opt: &str) -> Option<String> {
        self.0.read().unwrap().options.get(opt).cloned()
    }

    fn set_option(&self, opt: &str, val: &str) -> Option<String> {
        self.0
            .write()
            .unwrap()
            .options
            .insert(opt.to_string(), val.to_string())
    }

    #[inline]
    fn ok(&self) -> bool {
        let lock = self.0.read().unwrap();
        lock.active && lock.has_subscribes()
    }
}

impl<T: Subscriber + From<ConnInner>> Clone for ServiceTmpl<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Subscriber + From<ConnInner>> ServiceTmpl<T> {
    pub fn new(name: String, need_snapshot: bool) -> Self {
        Self(Arc::new(RwLock::new(ServiceInner::<T> {
            name,
            active: true,
            need_snapshot,
            ..Default::default()
        })))
    }

    #[inline]
    pub fn is_option_true(&self, opt: &str) -> bool {
        self.get_option(opt)
            .map_or(false, |v| v == SERVICE_OPTION_VALUE_TRUE)
    }

    #[inline]
    pub fn set_option_bool(&self, opt: &str, val: bool) {
        if val {
            self.set_option(opt, SERVICE_OPTION_VALUE_TRUE);
        } else {
            self.set_option(opt, SERVICE_OPTION_VALUE_FALSE);
        }
    }

    #[inline]
    pub fn has_subscribes(&self) -> bool {
        self.0.read().unwrap().has_subscribes()
    }

    pub fn subscriber_ids(&self) -> Vec<i32> {
        let lock = self.0.read().unwrap();
        if !lock.active {
            return Vec::new();
        }
        let mut ids = lock
            .subscribes
            .keys()
            .chain(lock.new_subscribes.keys())
            .copied()
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn snapshot<F>(&self, callback: F) -> ResultType<()>
    where
        F: FnMut(ServiceSwap<T>) -> ResultType<()>,
    {
        if self.0.read().unwrap().new_subscribes.len() > 0 {
            log::info!("Call snapshot of {} service", self.name());
            let mut callback = callback;
            callback(ServiceSwap::<T>(self.clone()))?;
        }
        Ok(())
    }

    #[inline]
    pub fn send(&self, msg: Message) {
        self.send_shared(Arc::new(msg));
    }

    pub fn send_to(&self, msg: Message, id: i32) {
        if let Some(s) = self.0.write().unwrap().subscribes.get_mut(&id) {
            s.send(Arc::new(msg));
        }
    }

    #[cfg(target_os = "linux")]
    pub fn send_to_ids(&self, msg: Message, ids: &[i32]) {
        let msg = Arc::new(msg);
        let mut lock = self.0.write().unwrap();
        for id in ids {
            if let Some(subscriber) = lock.subscribes.get_mut(id) {
                subscriber.send(Arc::clone(&msg));
            }
        }
    }

    pub fn send_shared(&self, msg: Arc<Message>) {
        let mut lock = self.0.write().unwrap();
        for s in lock.subscribes.values_mut() {
            s.send(msg.clone());
        }
    }

    pub fn send_without(&self, msg: Message, sub: i32) {
        let mut lock = self.0.write().unwrap();
        let msg = Arc::new(msg);
        for s in lock.subscribes.values_mut() {
            if sub != s.id() {
                s.send(msg.clone());
            }
        }
    }

    pub fn repeat<S, F, Svc>(svc: &Svc, interval_ms: u64, callback: F)
    where
        F: 'static + FnMut(Svc, &mut S) -> ResultType<()> + Send,
        S: 'static + Default + Reset,
        Svc: 'static + Clone + Send + DerefMut<Target = ServiceTmpl<T>>,
    {
        let interval = time::Duration::from_millis(interval_ms);
        let mut callback = callback;
        let sp = svc.clone();
        let thread = thread::spawn(move || {
            let mut state = S::default();
            let mut may_reset = false;
            while sp.active() {
                if !sp.has_subscribes() {
                    if may_reset {
                        state.reset();
                        may_reset = false;
                    }
                    thread::park();
                    continue;
                }
                let now = time::Instant::now();
                if !may_reset {
                    may_reset = true;
                    state.init();
                }
                if let Err(err) = callback(sp.clone(), &mut state) {
                    log::error!("Error of {} service: {}", sp.name(), err);
                    thread::sleep(time::Duration::from_millis(MAX_ERROR_TIMEOUT));
                    #[cfg(windows)]
                    crate::platform::windows::try_change_desktop();
                }
                let elapsed = now.elapsed();
                if elapsed < interval {
                    thread::sleep(interval - elapsed);
                }
            }
            log::info!("Service {} exit", sp.name());
        });
        svc.own(thread);
    }

    pub fn run<F, Svc>(svc: &Svc, callback: F)
    where
        F: 'static + FnMut(Svc) -> ResultType<()> + Send,
        Svc: 'static + Clone + Send + DerefMut<Target = ServiceTmpl<T>>,
    {
        let sp = svc.clone();
        let mut callback = callback;
        let thread = thread::spawn(move || {
            let mut error_timeout = HIBERNATE_TIMEOUT;
            while sp.active() {
                if !sp.has_subscribes() {
                    thread::park();
                    continue;
                }
                log::debug!("Enter {} service inner loop", sp.name());
                let tm = time::Instant::now();
                if let Err(err) = callback(sp.clone()) {
                    log::error!("Error of {} service: {}", sp.name(), err);
                    if tm.elapsed() > time::Duration::from_millis(MAX_ERROR_TIMEOUT) {
                        error_timeout = HIBERNATE_TIMEOUT;
                    } else {
                        error_timeout *= 2;
                    }
                    if error_timeout > MAX_ERROR_TIMEOUT {
                        error_timeout = MAX_ERROR_TIMEOUT;
                    }
                    thread::sleep(time::Duration::from_millis(error_timeout));
                    #[cfg(windows)]
                    crate::platform::windows::try_change_desktop();
                } else {
                    log::debug!("Exit {} service inner loop", sp.name());
                }
                if sp.has_subscribes() {
                    thread::sleep(time::Duration::from_millis(HIBERNATE_TIMEOUT));
                }
            }
            log::info!("Service {} exit", sp.name());
        });
        svc.own(thread);
    }

    /// From now on, whoever subscribes or stops the service wakes its thread. What came before that may have
    /// found it asleep already.
    fn own(&self, thread: JoinHandle<()>) {
        let mut lock = self.0.write().unwrap();
        lock.handle = Some(thread);
        lock.wake();
    }

    #[inline]
    pub fn active(&self) -> bool {
        self.0.read().unwrap().active
    }
}

#[cfg(target_os = "windows")]
impl ServiceTmpl<ConnInner> {
    pub fn cm_clipboard_authorities(&self) -> Vec<crate::ipc::CmClipboardAuthority> {
        let lock = self.0.read().unwrap();
        let mut authorities = lock
            .subscribes
            .values()
            .chain(lock.new_subscribes.values())
            .filter_map(ConnInner::cm_clipboard_authority)
            .collect::<Vec<_>>();
        authorities.sort_by_key(|authority| authority.id);
        authorities.dedup_by_key(|authority| authority.id);
        authorities
    }
}

impl ServiceTmpl<ConnInner> {
    pub fn send_video_frame_with_targets<F>(
        &self,
        mut msg: Message,
        source: video_service::VideoSource,
        display: usize,
        prepare: F,
    ) -> ResultType<u64>
    where
        F: FnOnce(&HashSet<i32>, u64) -> ResultType<()>,
    {
        let Some(message::Union::VideoFrame(frame)) = msg.union.as_mut() else {
            bail!("controlled video service received a non-video frame");
        };
        if usize::try_from(frame.display).ok() != Some(display) {
            bail!("controlled video service received a mismatched display");
        }
        if frame.generation != 0 {
            bail!("controlled video frame arrived with caller-supplied generation");
        }
        let mut lock = self.0.write().unwrap();
        let conn_ids = lock.subscribes.keys().copied().collect::<HashSet<_>>();
        let generation = lock.video_frame_generation.checked_add(1).ok_or_else(|| {
            hbb_common::anyhow::anyhow!("controlled video frame generation exhausted")
        })?;
        lock.video_frame_generation = generation;
        // Install the exact controller round and wire identity before any connection can dequeue
        // the shared frame. The authenticated connection supplies the connection/source scope.
        prepare(&conn_ids, generation)?;
        frame.generation = generation;
        let msg = Arc::new(msg);
        for subscriber in lock.subscribes.values_mut() {
            subscriber.send_video_frame(Arc::clone(&msg), source, display, generation);
        }
        Ok(generation)
    }
}

impl<T: Subscriber + From<ConnInner>> ServiceSwap<T> {
    #[inline]
    pub fn send(&self, msg: Message) {
        self.send_shared(Arc::new(msg));
    }

    #[inline]
    pub fn send_shared(&self, msg: Arc<Message>) {
        (self.0).0.write().unwrap().send_new_subscribes(msg);
    }

    #[inline]
    pub fn has_subscribes(&self) -> bool {
        (self.0).0.read().unwrap().subscribes.len() > 0
    }
}

impl<T: Subscriber + From<ConnInner>> Drop for ServiceSwap<T> {
    fn drop(&mut self) {
        (self.0).0.write().unwrap().swap_new_subscribes();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod pa_dispatch_tests {
    use super::*;

    #[tokio::test]
    async fn r_s11iu_pa_audio_dispatch_excludes_later_subscribers() {
        let service = EmptyExtraFieldService::new("audio".to_owned(), false).sp;
        let (first_tx, mut first_rx) = super::super::connection::audio_egress_channel();
        let (later_tx, mut later_rx) = super::super::connection::audio_egress_channel();
        service.on_subscribe(ConnInner::with_audio(42, None, None, Some(first_tx)));
        let recipients = service.subscriber_ids();
        service.on_subscribe(ConnInner::with_audio(43, None, None, Some(later_tx)));

        let mut frame = Message::new();
        frame.set_audio_frame(AudioFrame {
            data: vec![1].into(),
            ..Default::default()
        });
        service.send_to_ids(frame, &recipients);

        assert!(tokio::time::timeout(time::Duration::from_millis(50), first_rx.recv())
            .await
            .unwrap()
            .is_some());
        assert!(tokio::time::timeout(time::Duration::from_millis(10), later_rx.recv())
            .await
            .is_err());
        service.on_unsubscribe(42);

        let mut frame = Message::new();
        frame.set_audio_frame(AudioFrame {
            data: vec![2].into(),
            ..Default::default()
        });
        service.send_to_ids(frame, &recipients);
        assert!(tokio::time::timeout(time::Duration::from_millis(10), later_rx.recv())
            .await
            .is_err());
    }
}

#[cfg(test)]
mod rest_tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};
    use time::Duration;

    /// Only a thread that sleeps for good takes this long.
    const LIMIT: Duration = Duration::from_secs(10);

    #[derive(Debug, PartialEq)]
    enum News {
        Begins,
        Ends,
    }

    fn service() -> EmptyExtraFieldService {
        EmptyExtraFieldService::new("rest-test".to_owned(), false)
    }

    fn subscribe(service: &GenericService, id: i32) {
        service.on_subscribe(ConnInner::new(id, None, None));
    }

    /// Like the services that wait for their own events until nobody subscribes any more.
    fn run(service: &EmptyExtraFieldService) -> Receiver<News> {
        let (tell, news) = channel();
        GenericService::run(service, move |service| {
            tell.send(News::Begins)?;
            while service.ok() {
                thread::yield_now();
            }
            Ok(tell.send(News::Ends)?)
        });
        news
    }

    /// `reset` is the last thing that the thread does before it goes to sleep.
    #[derive(Default)]
    struct State(Option<Box<dyn FnMut() + Send>>);

    impl Reset for State {
        fn reset(&mut self) {
            self.0.as_mut().map(|on_reset| on_reset());
        }
    }

    fn repeat(
        service: &EmptyExtraFieldService,
        mut before_sleep: impl FnMut() + Send + 'static,
    ) -> Receiver<News> {
        let (tell, news) = channel();
        let tell_end = tell.clone();
        let mut on_reset = Some(Box::new(move || {
            before_sleep();
            tell_end.send(News::Ends).ok();
        }) as Box<dyn FnMut() + Send>);
        GenericService::repeat::<State, _, _>(service, 1, move |_, state| {
            state.0 = state.0.take().or_else(|| on_reset.take());
            Ok(tell.send(News::Begins)?)
        });
        news
    }

    fn wait_for(news: &Receiver<News>, expected: News) {
        while news.recv_timeout(LIMIT).expect("the thread of the service sleeps") != expected {}
    }

    /// Fails instead of hanging.
    fn join(service: &GenericService) {
        let (tell, joined) = channel();
        let service = service.clone();
        thread::spawn(move || {
            service.join();
            tell.send(()).ok();
        });
        joined.recv_timeout(LIMIT).expect("the thread of the service does not end");
    }

    #[test]
    fn whoever_subscribes_while_the_thread_goes_to_sleep_is_served() {
        let service = service();
        let late = service.clone();
        let mut next = 1;
        let news = repeat(&service, move || {
            next += 1;
            subscribe(&late, next);
        });
        subscribe(&service, 1);
        for id in 1..1000 {
            wait_for(&news, News::Begins);
            service.on_unsubscribe(id);
            wait_for(&news, News::Ends);
        }
        join(&service);
    }

    #[test]
    fn whoever_subscribes_at_any_moment_is_served() {
        let service = service();
        let news = run(&service);
        for id in 1..2000 {
            subscribe(&service, id);
            wait_for(&news, News::Begins);
            service.on_unsubscribe(id);
            wait_for(&news, News::Ends);
            // Before the thread sleeps, while it goes to sleep, and after that.
            for _ in 0..id * 4 {
                std::hint::spin_loop();
            }
        }
        join(&service);
    }

    #[test]
    fn whoever_subscribes_before_the_service_knows_its_thread_is_served() {
        let service = service();
        let (tell, news) = channel();
        let sleeper = service.clone();
        let thread = thread::spawn(move || {
            while !sleeper.has_subscribes() {
                tell.send(News::Ends).ok();
                thread::park();
            }
            tell.send(News::Begins).ok();
        });
        wait_for(&news, News::Ends);
        thread::sleep(Duration::from_millis(50));
        subscribe(&service, 1);
        service.own(thread);
        wait_for(&news, News::Begins);
    }

    #[test]
    fn a_service_ends_at_any_moment() {
        for _ in 0..500 {
            let service = service();
            let _news = run(&service);
            join(&service);
        }
        // While the thread goes to sleep. Nobody but the first `stop` wakes it.
        let service = service();
        let stopped = service.clone();
        let news = repeat(&service, move || stopped.stop());
        subscribe(&service, 1);
        wait_for(&news, News::Begins);
        service.on_unsubscribe(1);
        let began = time::Instant::now();
        while !service.is_finished() {
            assert!(began.elapsed() < LIMIT, "the thread of the service does not end");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Each time that a thread goes to sleep, something has woken it before.
    #[cfg(target_os = "linux")]
    fn sleeps(thread: &str) -> u64 {
        let status = std::fs::read_to_string(format!("/proc/self/task/{thread}/status")).unwrap();
        let count = status.lines().find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"));
        count.unwrap().trim().parse().unwrap()
    }

    /// The fewest in five seconds, because on a busy computer the threads may need the first one to begin.
    #[cfg(target_os = "linux")]
    fn wake_ups_in_a_second(threads: &HashSet<String>) -> u64 {
        let count = || threads.iter().map(|thread| sleeps(thread)).sum::<u64>();
        let mut fewest = u64::MAX;
        for _ in 0..5 {
            let before = count();
            thread::sleep(Duration::from_secs(1));
            fewest = fewest.min(count() - before);
            if fewest == 0 {
                break;
            }
        }
        fewest
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_service_rests_after_its_last_subscriber() {
        use hbb_common::libc;

        let this_thread = || unsafe { libc::syscall(libc::SYS_gettid) }.to_string();
        let (tell, threads) = channel();
        let (runs, repeats) = (service(), service());
        let tell_too = tell.clone();
        GenericService::run(&runs, move |_| Ok(tell.send(this_thread())?));
        GenericService::repeat::<State, _, _>(&repeats, 1, move |_, _| Ok(tell_too.send(this_thread())?));
        for service in [&runs, &repeats] {
            subscribe(service, 1);
            let thread = threads.recv_timeout(LIMIT).unwrap();
            service.on_unsubscribe(1);
            assert_eq!(wake_ups_in_a_second(&HashSet::from([thread])), 0);
            join(service);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_services_of_a_host_without_a_session_rest() {
        let threads = || -> HashSet<String> {
            let tasks = std::fs::read_dir("/proc/self/task").unwrap();
            tasks.map(|task| task.unwrap().file_name().into_string().unwrap()).collect()
        };
        let others = threads();
        let host = crate::server::new();
        let own = &threads() - &others;
        assert!(own.len() >= host.read().unwrap().services.len(), "{own:?}");
        assert_eq!(wake_ups_in_a_second(&own), 0);
    }
}
