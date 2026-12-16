//! Session-local controls. Only the player thread touches mpv.
use std::sync::{
    Arc, Mutex,
    mpsc::{Receiver, SyncSender, sync_channel},
};
use zbus::blocking::{Connection, connection::Builder};

#[derive(Debug, PartialEq)]
pub enum Command {
    Previous,
    Toggle,
    Next,
}
type State = Arc<Mutex<(String, bool)>>;

struct Controls {
    state: State,
    tx: SyncSender<Command>,
}
#[zbus::interface(name = "org.ferrite.Media")]
impl Controls {
    fn status(&self) -> (String, bool) {
        self.state.lock().unwrap().clone()
    }
    fn previous(&self) {
        let _ = self.tx.try_send(Command::Previous);
    }
    fn play_pause(&self) {
        let _ = self.tx.try_send(Command::Toggle);
    }
    fn next(&self) {
        let _ = self.tx.try_send(Command::Next);
    }
}

pub struct Remote {
    _bus: Connection,
    state: State,
    pub rx: Receiver<Command>,
}
impl Remote {
    pub fn start() -> zbus::Result<Self> {
        Self::register("org.ferrite.Media")
    }
    fn register(name: &'static str) -> zbus::Result<Self> {
        let (tx, rx) = sync_channel(16);
        let state = State::default();
        let bus = Builder::session()?
            .name(name)?
            .serve_at(
                "/org/ferrite/Media",
                Controls {
                    tx,
                    state: state.clone(),
                },
            )?
            .build()?;
        Ok(Self {
            _bus: bus,
            state,
            rx,
        })
    }
    pub fn update(&self, title: &str, paused: bool) {
        let mut current = self.state.lock().unwrap();
        if current.0 != title {
            current.0 = title.chars().take(160).collect()
        }
        current.1 = paused;
    }
}

#[test]
#[ignore = "requires a session bus"]
fn remote_playback() {
    let remote = Remote::register("org.ferrite.Media.Test").unwrap();
    remote.update("Ferrite", true);
    let bus = Connection::session().unwrap();
    let call = |method: &str| {
        bus.call_method(
            Some("org.ferrite.Media.Test"),
            "/org/ferrite/Media",
            Some("org.ferrite.Media"),
            method,
            &(),
        )
        .unwrap()
    };
    assert_eq!(
        call("Status")
            .body()
            .deserialize::<(String, bool)>()
            .unwrap(),
        ("Ferrite".into(), true)
    );
    for (name, cmd) in [
        ("Previous", Command::Previous),
        ("PlayPause", Command::Toggle),
        ("Next", Command::Next),
    ] {
        call(name);
        assert_eq!(remote.rx.try_recv().unwrap(), cmd);
    }
}
