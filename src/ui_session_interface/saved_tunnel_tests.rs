//! The tunnels that the owner has saved for a computer: what is written, and which ports are open then.
use super::*;
use crate::{client::{viewer_command_channel, ViewerCommandReceiver}, viewer_pipeline_smoke_tests::ViewerPipelineUi};
use hbb_common::{config::PeerConfig, tcp::new_exclusive_listener};

type Tunnel = (i32, String, i32);

fn tunnel(port: i32) -> Tunnel {
    (port, "localhost".to_owned(), 22)
}

/// A free port of this computer.
async fn free_port() -> i32 {
    new_exclusive_listener("127.0.0.1:0").await.unwrap().local_addr().unwrap().port().into()
}

async fn is_open(port: i32) -> bool {
    new_exclusive_listener(("127.0.0.1", port as u16)).await.is_err()
}

struct Tunnels {
    session: Session<ViewerPipelineUi>,
    commands: ViewerCommandReceiver,
    supervisor: PortForwardSupervisorOwner,
}

impl Tunnels {
    fn new(conn_type: ConnType, saved: Vec<Tunnel>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let id = format!("192.0.2.{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let mut config = PeerConfig::default();
        config.port_forwards = saved;
        config.store(&id).unwrap();
        let session = Session::<ViewerPipelineUi>::default();
        session.lc.write().unwrap().initialize(id, conn_type, None);
        let (sender, commands) = viewer_command_channel();
        *session.sender.write().unwrap() = Some(sender);
        let supervisor = PortForwardSupervisorOwner::start(session.clone()).unwrap();
        Self { session, commands, supervisor }
    }

    fn saved(&self) -> Vec<Tunnel> {
        PeerConfig::load(&self.session.get_id()).unwrap().port_forwards
    }

    /// What the window does, and in the meantime what the loop of the session does with it.
    async fn change(&mut self, change: impl FnOnce(&Session<ViewerPipelineUi>) -> ResultType<()> + Send + 'static) -> ResultType<()> {
        let session = self.session.clone();
        let mut asked = tokio::task::spawn_blocking(move || change(&session));
        loop {
            tokio::select! {
                answer = &mut asked => return answer.unwrap(),
                command = self.commands.recv() => match command {
                    Some(Ok(Data::SavedPortForward(request))) => {
                        let result = self.session.apply_saved_port_forward(request.change, &self.supervisor).await;
                        request.completed.try_send(result).unwrap();
                    }
                    _ => panic!("something else was asked for"),
                },
            }
        }
    }

    async fn add(&mut self, port: i32) -> ResultType<()> {
        self.change(move |session| session.add_port_forward(port, "localhost".to_owned(), 22)).await
    }

    async fn remove(&mut self, port: i32) -> ResultType<()> {
        self.change(move |session| session.remove_port_forward(port)).await
    }

    /// Everything that was open is closed afterwards.
    async fn end(self, ports: &[i32]) {
        self.supervisor.close_and_join().await.unwrap();
        for port in ports {
            assert!(!is_open(*port).await, "{port} is still open");
        }
    }
}

#[tokio::test]
async fn a_saved_tunnel_that_cannot_start_keeps_no_other_back() {
    let taken = new_exclusive_listener("127.0.0.1:0").await.unwrap();
    let blocked = i32::from(taken.local_addr().unwrap().port());
    let (a, b, twice) = (free_port().await, free_port().await, free_port().await);
    let mut stale = tunnel(twice);
    stale.1 = "stale".to_owned();
    let saved = vec![tunnel(blocked), tunnel(a), tunnel(65536), tunnel(twice), tunnel(b), stale];
    let mut tunnels = Tunnels::new(ConnType::PORT_FORWARD, saved.clone());
    start_saved_port_forwards(&tunnels.session, &tunnels.supervisor).await;
    assert!(is_open(a).await && is_open(b).await);
    // Nobody can say which of the two was meant.
    assert!(!is_open(twice).await);
    let errors = tunnels.session.ui_handler.take_errors();
    // The window of the test keeps equal messages once.
    assert_eq!(errors.len(), 3, "{errors:?}");
    for port in [blocked, 65536, twice] {
        assert!(errors.iter().any(|error| error.contains(&format!("local port {port}:"))), "{errors:?}");
    }
    assert_eq!(tunnels.saved(), saved);

    // The owner removes it and saves it anew.
    tunnels.remove(twice).await.unwrap();
    tunnels.add(twice).await.unwrap();
    assert!(is_open(twice).await);
    assert_eq!(tunnels.saved().iter().filter(|saved| saved.0 == twice).count(), 1);
    tunnels.end(&[a, b, twice]).await;
}

#[tokio::test]
async fn a_list_of_too_many_tunnels_opens_none() {
    let port = free_port().await;
    let saved = (0..=MAX_OWNED_PORT_FORWARD_MAPPINGS as i32).map(|index| tunnel(port + index)).collect();
    let tunnels = Tunnels::new(ConnType::PORT_FORWARD, saved);
    start_saved_port_forwards(&tunnels.session, &tunnels.supervisor).await;
    assert!(!is_open(port).await);
    let errors = tunnels.session.ui_handler.take_errors();
    assert!(errors.len() == 1 && errors[0].contains("limit (32) exceeded"), "{errors:?}");
    tunnels.end(&[port]).await;
}

#[tokio::test]
async fn a_new_tunnel_is_saved_and_open_and_a_removed_one_is_neither() {
    let mut tunnels = Tunnels::new(ConnType::PORT_FORWARD, vec![]);
    let taken = new_exclusive_listener("127.0.0.1:0").await.unwrap();
    let port = i32::from(taken.local_addr().unwrap().port());
    let error = tunnels.add(port).await.unwrap_err().to_string();
    assert!(error.contains("was saved but could not be applied"), "{error}");
    assert_eq!(tunnels.saved(), [tunnel(port)]);
    drop(taken);
    // It is in the list already, and is opened all the same.
    tunnels.add(port).await.unwrap();
    assert!(is_open(port).await);
    assert_eq!(tunnels.saved(), [tunnel(port)]);
    tunnels.remove(port).await.unwrap();
    assert!(!is_open(port).await && tunnels.saved().is_empty());
    for wrong in [0, -1, 65536] {
        assert!(tunnels.add(wrong).await.unwrap_err().to_string().contains("Invalid local port-forward port"));
    }
    assert!(tunnels.saved().is_empty());
    tunnels.end(&[]).await;
}

#[tokio::test]
async fn without_its_session_nothing_is_saved() {
    let port = free_port().await;
    for state in ["not connected", "closed", "ended", "busy", "another kind"] {
        let kind = if state == "another kind" { ConnType::RDP } else { ConnType::PORT_FORWARD };
        let mut tunnels = Tunnels::new(kind, vec![tunnel(port)]);
        let sender = tunnels.session.sender.read().unwrap().clone().unwrap();
        match state {
            "not connected" => *tunnels.session.sender.write().unwrap() = None,
            "closed" => sender.send(Data::Close).unwrap(),
            "ended" => drop(std::mem::replace(&mut tunnels.commands, viewer_command_channel().1)),
            "busy" => while sender.send(Data::CancelJob(1)).is_ok() {},
            _ => {}
        }
        let session = tunnels.session.clone();
        let refused = tokio::task::spawn_blocking(move || {
            session.add_port_forward(port + 1, "localhost".to_owned(), 22).is_err() && session.remove_port_forward(port).is_err()
        });
        assert!(refused.await.unwrap(), "{state}");
        assert_eq!(tunnels.saved(), [tunnel(port)], "{state}");
        tunnels.end(&[]).await;
    }
}

#[tokio::test]
async fn an_answer_that_comes_late_is_called_unknown_and_not_refused() {
    let port = free_port().await;
    let mut tunnels = Tunnels::new(ConnType::PORT_FORWARD, vec![]);
    let session = tunnels.session.clone();
    let asked = tokio::task::spawn_blocking(move || session.add_port_forward(port, "localhost".to_owned(), 22));
    let error = asked.await.unwrap().unwrap_err().to_string();
    assert!(error.contains("not yet known") && error.contains("may still finish"), "{error}");
    assert!(tunnels.saved().is_empty());
    let Some(Ok(Data::SavedPortForward(request))) = tunnels.commands.recv().await else { panic!("nothing was asked for") };
    tunnels.session.apply_saved_port_forward(request.change, &tunnels.supervisor).await.unwrap();
    assert!(is_open(port).await && tunnels.saved() == [tunnel(port)]);
    tunnels.end(&[port]).await;
}

#[tokio::test]
async fn only_a_session_for_a_remote_desktop_starts_its_program() {
    for kind in [ConnType::PORT_FORWARD, ConnType::DEFAULT_CONN] {
        let tunnels = Tunnels::new(kind, vec![]);
        assert!(tunnels.session.request_rdp_launch().is_err());
        tunnels.end(&[]).await;
    }
    // Its tunnel is not there yet, and that is what the window is told.
    let mut tunnels = Tunnels::new(ConnType::RDP, vec![]);
    let session = tunnels.session.clone();
    let asked = tokio::task::spawn_blocking(move || session.request_rdp_launch());
    let Some(Ok(Data::RequestRdpLaunch(request))) = tunnels.commands.recv().await else { panic!("nothing was asked for") };
    tunnels.session.handle_rdp_launch_request(request, &tunnels.supervisor).await;
    assert!(asked.await.unwrap().unwrap_err().to_string().contains("is not active"));
    tunnels.end(&[]).await;
}

/// 0 stands for any free port, and only the tunnel of a remote desktop may have that one.
#[tokio::test]
async fn any_free_port_is_only_for_a_remote_desktop() {
    for (kind, port) in [(ConnType::PORT_FORWARD, 0), (ConnType::RDP, free_port().await)] {
        let tunnels = Tunnels::new(kind, vec![]);
        assert!(tunnels.supervisor.add(tunnel(port).into()).await.is_err(), "{kind:?}");
        tunnels.end(if port == 0 { &[] } else { std::slice::from_ref(&port) }).await;
    }
    for port in [0, -1, 65536] {
        let (_control, receiver) = crate::port_forward::port_forward_control();
        let session = Session::<ViewerPipelineUi>::default();
        let listener = crate::port_forward::listen_one_off(String::new(), port, session, receiver, "localhost".to_owned(), 22);
        let error = tokio::time::timeout(std::time::Duration::from_secs(5), listener).await.unwrap().unwrap_err().to_string();
        assert!(error.contains("Invalid local port-forward port"), "{error}");
    }
}
