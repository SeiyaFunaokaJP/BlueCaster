//! The core that keeps running on Linux and macOS (`bluecaster-core` without
//! an option), as the real program: a client over its socket, a second start,
//! `--quit`, `--resync`, SIGTERM, and a start after a core was killed.
//!
//! Each test has its own instance and folder. The settings have no device and
//! no check for updates, so the core connects to nothing and stores no key. Only processes these tests
//! start are ended.

#![cfg(not(windows))]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use ipc::{ClientMessage, Method, PROTOCOL_VERSION, read_frame, write_frame};
use serde_json::Value;
use tokio::net::UnixStream;

const EXE: &str = env!("CARGO_BIN_EXE_bluecaster-core");
const WAIT: Duration = Duration::from_secs(40);

/// A test's instance and folder, removed at its end
struct Instance {
    name: String,
    dir: PathBuf,
}

impl Instance {
    /// In /tmp: macOS' own temporary folder has a long path
    fn new(test: &str) -> Instance {
        let name = format!("res-{test}-{}", std::process::id());
        let dir = PathBuf::from(format!("/tmp/bc-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), r#"{"check_updates_on_startup": false}"#).unwrap();
        Instance { name, dir }
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("run").join(format!("core-{}.sock", self.name))
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(EXE);
        c.args(args)
            .env("BLUECASTER_INSTANCE", &self.name)
            .env("BLUECASTER_CONFIG_DIR", &self.dir)
            // The socket goes into the test's folder
            .env_remove("XDG_RUNTIME_DIR")
            .stdin(Stdio::null());
        c
    }

    fn start(&self, args: &[&str]) -> Core {
        Core(self.command(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("the core starts"))
    }

    /// Runs to its end
    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Whether the saved settings say that a session was running
    fn session_kept(&self) -> bool {
        let text = std::fs::read_to_string(self.dir.join("settings.json")).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["resume_session"] == true
    }

    fn save_session(&self) {
        let settings = r#"{"check_updates_on_startup": false, "resume_session": true}"#;
        std::fs::write(self.dir.join("settings.json"), settings).unwrap();
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Ended also when an assertion fails
struct Core(Child);

impl Core {
    fn ended(&mut self) -> ExitStatus {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the core still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn signal(&self, name: &str) {
        let sent = Command::new("kill").args([name, &self.0.id().to_string()]).status().unwrap();
        assert!(sent.success());
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Client(UnixStream);

impl Client {
    /// Connects once the core listens, and reads its welcome and snapshot
    async fn connect(socket: &Path) -> Client {
        let deadline = Instant::now() + WAIT;
        let stream = loop {
            match ipc::socket::connect(socket).await {
                Ok(s) => break s,
                Err(e) => assert!(Instant::now() < deadline, "the core does not listen: {e}"),
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let mut client = Client(stream);
        let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
        write_frame(&mut client.0, &hello).await.unwrap();
        assert_eq!(client.next().await.unwrap()["type"], "welcome");
        assert_eq!(client.next().await.unwrap()["type"], "snapshot");
        client
    }

    /// None at the end of the connection
    async fn next(&mut self) -> Option<Value> {
        tokio::time::timeout(WAIT, read_frame(&mut self.0)).await.expect("no message").unwrap()
    }

    async fn request(&mut self, id: u64, call: Method) -> Value {
        write_frame(&mut self.0, &ClientMessage::Request { id, call }).await.unwrap();
        loop {
            let m = self.next().await.expect("the connection ended");
            if m["type"] == "response" && m["id"] == id {
                return m;
            }
        }
    }

    /// Reads to the end of the connection; whether the core said bye
    async fn said_bye(mut self) -> bool {
        let mut bye = false;
        while let Some(m) = self.next().await {
            bye |= m["event"]["kind"] == "bye";
        }
        bye
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_client_a_second_start_and_quit() {
    let inst = Instance::new("quit");
    inst.save_session();
    assert_eq!(inst.run(&["--quit"]).status.code(), Some(2), "none runs");
    assert_eq!(inst.run(&["--resync"]).status.code(), Some(2), "none runs");
    let mut core = inst.start(&[]);
    let mut client = Client::connect(&inst.socket()).await;
    let r = client.request(1, Method::StateSnapshot).await;
    assert!(r["error"].is_null() && r["result"].is_object(), "{r}");

    let second = inst.run(&[]);
    assert_eq!(second.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&second.stdout).contains("already running"));
    // Nothing streams
    assert_eq!(inst.run(&["--resync"]).status.code(), Some(1));
    assert!(client.request(2, Method::StateSnapshot).await["error"].is_null());

    let quit = inst.run(&["--quit"]);
    assert_eq!((quit.status.code(), String::from_utf8_lossy(&quit.stderr).as_ref()), (Some(0), ""));
    assert!(!inst.socket().exists());
    assert_eq!(core.ended().code(), Some(0));
    assert!(client.said_bye().await);
    assert!(!inst.session_kept(), "Exit forgets the session");
}

#[tokio::test(flavor = "current_thread")]
async fn sigterm_ends_the_core_and_keeps_the_session() {
    let inst = Instance::new("term");
    inst.save_session();
    let mut core = inst.start(&["--headless"]);
    let client = Client::connect(&inst.socket()).await;
    core.signal("-TERM");
    assert_eq!(core.ended().code(), Some(0));
    assert!(client.said_bye().await);
    assert!(!inst.socket().exists());
    assert!(inst.session_kept(), "the next start connects it again");
}

#[tokio::test(flavor = "current_thread")]
async fn a_killed_core_does_not_keep_the_next_one_from_starting() {
    let inst = Instance::new("kill");
    let mut core = inst.start(&["--background"]);
    drop(Client::connect(&inst.socket()).await);
    core.signal("-KILL");
    core.ended();
    assert!(inst.socket().exists(), "left behind");
    assert_eq!(inst.run(&["--quit"]).status.code(), Some(2), "nobody answers");
    let _next = inst.start(&["--background"]);
    let mut client = Client::connect(&inst.socket()).await;
    assert!(client.request(1, Method::StateSnapshot).await["error"].is_null());
}

/// As after restored settings: the new core starts while the old one is
/// still exiting
#[tokio::test(flavor = "current_thread")]
async fn a_restarted_core_waits_for_the_one_before_it() {
    let inst = Instance::new("again");
    let mut first = inst.start(&["--background"]);
    let client = Client::connect(&inst.socket()).await;
    let mut second = inst.start(&["--background", "--restarted"]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(second.0.try_wait().unwrap().is_none(), "it waits");
    first.signal("-TERM");
    assert_eq!(first.ended().code(), Some(0));
    drop(client);
    let mut client = Client::connect(&inst.socket()).await;
    assert!(client.request(1, Method::StateSnapshot).await["error"].is_null());
    assert_eq!(inst.run(&["--quit"]).status.code(), Some(0));
    assert_eq!(second.ended().code(), Some(0));
}

/// It asks GitHub for a newer release when it starts, unless the setting is
/// off. A proxy of the test's own gets the question, and nobody else.
#[test]
fn the_start_looks_for_an_update() {
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let (tx, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for connection in proxy.incoming().flatten() {
            let mut line = String::new();
            let _ = std::io::BufRead::read_line(&mut std::io::BufReader::new(connection), &mut line);
            let _ = tx.send(line);
        }
    });
    let start = |inst: &Instance| {
        let mut command = inst.command(&["--background"]);
        for name in ["ALL_PROXY", "HTTPS_PROXY", "https_proxy", "all_proxy"] {
            command.env(name, &address);
        }
        command.env_remove("NO_PROXY").env_remove("no_proxy");
        Core(command.stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("the core starts"))
    };
    let inst = Instance::new("update");
    std::fs::write(inst.dir.join("settings.json"), "{}").unwrap();
    let core = start(&inst);
    let line = asked.recv_timeout(WAIT).expect("a question");
    assert!(line.starts_with("CONNECT api.github.com:443"), "{line}");
    drop(core);
    let off = Instance::new("no-update");
    let _core = start(&off);
    assert!(asked.recv_timeout(Duration::from_secs(3)).is_err());
}

/// The core's balloon arrives at a desktop of the test's own, on a D-Bus of
/// its own: the real desktop shows nothing
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "current_thread")]
async fn a_balloon_is_a_notification_of_the_desktop() {
    use linux_sys::test_bus::{Bus, answer, member, service, unknown};
    use std::collections::HashMap;
    type Notify = (String, u32, String, String, String, Vec<String>, HashMap<String, zbus::OwnedVariant>, i32);

    let Some(bus) = Bus::start() else { return };
    let (tx, shown) = std::sync::mpsc::channel();
    let _desktop = service(&bus, "org.freedesktop.Notifications", move |call| {
        Some(match member(call).as_str() {
            "GetCapabilities" => answer(call, &["body"].as_slice()),
            "Notify" => {
                let (app, _, _, summary, body, ..) = call.body().deserialize::<Notify>().unwrap();
                tx.send((app, summary, body)).unwrap();
                answer(call, &1u32)
            }
            _ => unknown(call),
        })
    });
    let inst = Instance::new("notify");
    let mut command = inst.command(&["--background"]);
    command.env("DBUS_SESSION_BUS_ADDRESS", bus.address()).stdout(Stdio::null()).stderr(Stdio::null());
    let _core = Core(command.spawn().expect("the core starts"));
    let mut client = Client::connect(&inst.socket()).await;
    // The one balloon that needs no headphones
    assert!(client.request(1, Method::AppHiddenToTray).await["error"].is_null());
    let (app, summary, body) = shown.recv_timeout(WAIT).expect("a notification");
    assert_eq!((app.as_str(), body.as_str()), ("BlueCaster", ""));
    assert!(summary.contains("BlueCaster"), "{summary}");
}
