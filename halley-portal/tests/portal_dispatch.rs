//! Exercise the real backend on a private bus/runtime, never the user's desktop.
use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zbus::blocking::{Connection, Proxy};
use zbus::names::BusName;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

type Vardict = HashMap<String, OwnedValue>;
const BACKEND: &str = "org.freedesktop.impl.portal.desktop.halley";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SESSION: &str = "/org/freedesktop/portal/desktop/session/test/one";
const REQUEST: &str = "/org/freedesktop/portal/desktop/request/test/one";

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct Runtime(PathBuf);
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn connection(address: &str) -> Connection {
    zbus::blocking::connection::Builder::address(address)
        .unwrap()
        .method_timeout(Duration::from_secs(2))
        .build()
        .unwrap()
}
fn path(value: &str) -> OwnedObjectPath {
    value.try_into().unwrap()
}
fn options(key: &str, value: u32) -> Vardict {
    HashMap::from([(key.into(), value.into())])
}
fn read_request(stream: &std::os::unix::net::UnixStream) -> halley_ipc::Request {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (bytes, fds) = halley_ipc::read_frame_with_fds(stream, 0).unwrap();
    assert!(fds.is_empty());
    halley_ipc::decode_request(&bytes).unwrap()
}
fn reply(stream: &std::os::unix::net::UnixStream, response: halley_ipc::Response) {
    let bytes = halley_ipc::encode_response(&response).unwrap();
    halley_ipc::write_frame_with_fds(stream, &bytes, &[]).unwrap();
}

#[test]
fn nightfall_broker_selects_only_the_authorized_monitor_once() {
    // Re-execute a copy of this test to get a real D-Bus peer with a different
    // /proc/PID/exe, even though it sends the same messages as the approved one.
    if let Ok(address) = std::env::var("HALLEY_TEST_NIGHTFALL_UNAPPROVED_PEER") {
        let peer = connection(&address);
        let name = peer.unique_name().unwrap().as_str();
        println!("peer-name:{name}");
        let mut ready = String::new();
        std::io::stdin().read_line(&mut ready).unwrap();
        assert_eq!(ready.trim_end(), "ready");
        let session = portal_path("session", name, "unapproved");
        denied(cast(&peer).call("AuthorizeNightfallMonitor", &(&session, "DP-2")));
        return;
    }
    let mut bus = Process(
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut address = String::new();
    std::io::BufReader::new(bus.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim();
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let runtime = Runtime(std::env::temp_dir().join(format!(
        "halley-portal-nightfall-{}-{unique}",
        std::process::id()
    )));
    std::fs::create_dir_all(runtime.0.join("halley")).unwrap();
    let listener = UnixListener::bind(runtime.0.join("halley/halley.sock")).unwrap();
    let _backend = Process(
        Command::new(env!("CARGO_BIN_EXE_xdg-desktop-portal-halley"))
            .env("DBUS_SESSION_BUS_ADDRESS", address)
            .env("XDG_RUNTIME_DIR", &runtime.0)
            .env("PIPEWIRE_REMOTE", "nonexistent-test-pipewire")
            .env(
                "HALLEY_NIGHTFALL_CAPTURE_EXE",
                std::env::current_exe().unwrap(),
            )
            .env(
                "HALLEY_NIGHTFALL_CAPTURE_OUTPUTS",
                "DP-2, HDMI-A-1, DP-3, DP-4",
            )
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let app = connection(address);
    let other = connection(address);
    let broker = connection(address);
    broker
        .request_name("org.freedesktop.portal.Desktop")
        .unwrap();
    let bus_proxy = zbus::blocking::fdo::DBusProxy::new(&app).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !bus_proxy
        .name_has_owner(BusName::try_from(BACKEND).unwrap())
        .unwrap()
    {
        assert!(Instant::now() < deadline, "backend did not start");
        std::thread::sleep(Duration::from_millis(10));
    }

    fn cast(connection: &Connection) -> Proxy<'_> {
        Proxy::new(
            connection,
            BACKEND,
            PATH,
            "org.freedesktop.impl.portal.ScreenCast",
        )
        .unwrap()
    }
    fn portal_path(kind: &str, name: &str, token: &str) -> OwnedObjectPath {
        path(&format!(
            "{PATH}/{kind}/{}/{token}",
            name[1..].replace('.', "_")
        ))
    }
    fn denied(result: zbus::Result<()>) {
        assert!(
            matches!(&result, Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == "org.freedesktop.DBus.Error.AccessDenied"),
            "expected AccessDenied, got {result:?}"
        );
    }

    let proxy = cast(&broker);
    let app_proxy = cast(&app);
    let create = |proxy: &Proxy<'_>, name, token| {
        let request = portal_path("request", name, token);
        let session = portal_path("session", name, token);
        let (code, _): (u32, Vardict) = proxy
            .call("CreateSession", &(&request, &session, "", Vardict::new()))
            .unwrap();
        assert_eq!(code, 0);
        (request, session)
    };
    let select = |request: &OwnedObjectPath, session: &OwnedObjectPath, opts| {
        let (code, _): (u32, Vardict) = proxy
            .call("SelectSources", &(request, session, "", opts))
            .unwrap();
        code
    };
    let auth = |session: &OwnedObjectPath, connector: &str| {
        app_proxy.call::<_, _, ()>("AuthorizeNightfallMonitor", &(session, connector))
    };
    let unapproved_exe = runtime.0.join("unapproved-peer");
    std::fs::copy(std::env::current_exe().unwrap(), &unapproved_exe).unwrap();
    let mut unapproved = Process(
        Command::new(unapproved_exe)
            .args([
                "--exact",
                "nightfall_broker_selects_only_the_authorized_monitor_once",
                "--nocapture",
            ])
            .env("HALLEY_TEST_NIGHTFALL_UNAPPROVED_PEER", address)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut peer_output = std::io::BufReader::new(unapproved.0.stdout.take().unwrap());
    let peer_name = peer_output
        .by_ref()
        .lines()
        .find_map(|line| {
            let line = line.unwrap();
            line.split_once("peer-name:")
                .map(|(_, name)| name.to_owned())
        })
        .expect("unapproved peer never connected");
    create(&proxy, peer_name.as_str(), "unapproved");
    writeln!(unapproved.0.stdin.take().unwrap(), "ready").unwrap();
    assert!(unapproved.0.wait().unwrap().success());

    let app_name = app.unique_name().unwrap().as_str();
    let (request, session) = create(&proxy, app_name, "first");
    denied(cast(&other).call("AuthorizeNightfallMonitor", &(&session, "DP-2")));
    denied(auth(&session, "DP-20"));
    let (_, direct_session) = create(&app_proxy, app_name, "direct");
    denied(auth(&direct_session, "DP-2"));
    auth(&session, "DP-2").unwrap();
    denied(auth(&session, "HDMI-A-1"));

    let compositor = std::thread::spawn(move || {
        for connector in [
            Some("DP-2"),
            None,
            None,
            None,
            Some("HDMI-A-1"),
            Some("DP-3"),
            Some("DP-4"),
        ] {
            let (stream, _) = listener.accept().unwrap();
            let request = read_request(&stream);
            if let Some(connector) = connector {
                assert!(
                    matches!(&request, halley_ipc::Request::ResolvePhysicalMonitor { connector: actual } if actual == connector),
                    "unexpected chooser: {request:?}"
                );
                let result = if connector == "DP-3" {
                    halley_ipc::SourceChooserResponse::Failed {
                        message: "disconnected".into(),
                    }
                } else {
                    halley_ipc::SourceChooserResponse::Selected(
                        halley_ipc::CaptureSource::Monitor {
                            name: if connector == "DP-4" {
                                "DP-2"
                            } else {
                                connector
                            }
                            .into(),
                            x: -123,
                            y: 34,
                            width: 1920,
                            height: 1080,
                        },
                    )
                };
                reply(&stream, halley_ipc::Response::Source(result));
            } else {
                assert!(matches!(request, halley_ipc::Request::ChooseSource(_)));
                reply(
                    &stream,
                    halley_ipc::Response::Source(halley_ipc::SourceChooserResponse::Cancelled),
                );
            }
        }
    });
    assert_eq!(select(&request, &session, Vardict::new()), 0);
    denied(auth(&session, "DP-2"));
    assert_eq!(select(&request, &session, Vardict::new()), 1);

    let (_, session) = create(&proxy, app_name, "mismatch");
    auth(&session, "DP-2").unwrap();
    let other_request = portal_path("request", other.unique_name().unwrap().as_str(), "mismatch");
    assert_eq!(select(&other_request, &session, Vardict::new()), 2);

    let (request, session) = create(&proxy, app_name, "mixed");
    auth(&session, "DP-2").unwrap();
    assert_eq!(
        select(
            &request,
            &session,
            options(
                "types",
                halley_ipc::SOURCE_MONITOR | halley_ipc::SOURCE_WINDOW
            )
        ),
        1
    );

    let (request, session) = create(&proxy, app_name, "multiple");
    auth(&session, "DP-2").unwrap();
    let multiple = Vardict::from([("multiple".into(), true.into())]);
    assert_eq!(select(&request, &session, multiple), 1);

    let (request, session) = create(&proxy, app_name, "chosen");
    auth(&session, "HDMI-A-1").unwrap();
    assert_eq!(
        select(
            &request,
            &session,
            options("types", halley_ipc::SOURCE_MONITOR)
        ),
        0
    );

    let (request, session) = create(&proxy, app_name, "disconnected");
    auth(&session, "DP-3").unwrap();
    assert_eq!(select(&request, &session, Vardict::new()), 2);

    let (request, session) = create(&proxy, app_name, "different");
    auth(&session, "DP-4").unwrap();
    assert_eq!(select(&request, &session, Vardict::new()), 2);
    compositor.join().unwrap();
}

#[test]
fn capture_dispatch_keeps_consent_ownership_and_cancellation_responsive() {
    let mut bus = Process(
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut address = String::new();
    std::io::BufReader::new(bus.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim();
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let runtime = Runtime(std::env::temp_dir().join(format!(
        "halley-portal-dispatch-{}-{unique}",
        std::process::id()
    )));
    std::fs::create_dir_all(runtime.0.join("halley")).unwrap();
    let listener = UnixListener::bind(runtime.0.join("halley/halley.sock")).unwrap();
    let _backend = Process(
        Command::new(env!("CARGO_BIN_EXE_xdg-desktop-portal-halley"))
            .env("DBUS_SESSION_BUS_ADDRESS", address)
            .env("XDG_RUNTIME_DIR", &runtime.0)
            .env("PIPEWIRE_REMOTE", "nonexistent-test-pipewire")
            .env_remove("HALLEY_PORTAL_FRONTEND")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = connection(address);
    let other = connection(address);
    let bus_proxy = zbus::blocking::fdo::DBusProxy::new(&client).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !bus_proxy
        .name_has_owner(BusName::try_from(BACKEND).unwrap())
        .unwrap()
    {
        assert!(Instant::now() < deadline, "backend did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    // No trusted frontend name exists; ordinary callers still reach the chooser.
    assert!(
        !bus_proxy
            .name_has_owner(BusName::try_from("org.freedesktop.portal.Desktop").unwrap())
            .unwrap()
    );
    let cast = Proxy::new(
        &client,
        BACKEND,
        PATH,
        "org.freedesktop.impl.portal.ScreenCast",
    )
    .unwrap();
    let (code, _): (u32, Vardict) = cast
        .call(
            "CreateSession",
            &(path(REQUEST), path(SESSION), "test.app", Vardict::new()),
        )
        .unwrap();
    assert_eq!(code, 0);
    // Starting before consent/source selection must not create a stream.
    let (code, _): (u32, Vardict) = cast
        .call(
            "Start",
            &(path(REQUEST), path(SESSION), "test.app", "", Vardict::new()),
        )
        .unwrap();
    assert_eq!(code, 2);
    let foreign = Proxy::new(
        &other,
        BACKEND,
        PATH,
        "org.freedesktop.impl.portal.ScreenCast",
    )
    .unwrap();
    let denied: zbus::Result<(u32, Vardict)> = foreign.call(
        "SelectSources",
        &(
            path(REQUEST),
            path(SESSION),
            "test.app",
            options("types", 0),
        ),
    );
    assert!(
        matches!(denied, Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == "org.freedesktop.DBus.Error.AccessDenied")
    );
    let wrong_app: zbus::Result<(u32, Vardict)> = cast.call(
        "Start",
        &(
            path(REQUEST),
            path(SESSION),
            "other.app",
            "",
            Vardict::new(),
        ),
    );
    assert!(
        matches!(wrong_app, Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == "org.freedesktop.DBus.Error.AccessDenied")
    );

    let (entered_tx, entered_rx) = mpsc::channel();
    let compositor = std::thread::spawn(move || {
        let (pending, _) = listener.accept().unwrap();
        assert!(
            matches!(read_request(&pending), halley_ipc::Request::ChooseSource(request) if request.request_handle == REQUEST)
        );
        entered_tx.send(()).unwrap();
        let (cancel, _) = listener.accept().unwrap();
        assert!(
            matches!(read_request(&cancel), halley_ipc::Request::CancelSourceChooser { request_handle } if request_handle == REQUEST)
        );
        reply(&cancel, halley_ipc::Response::Ack);
        reply(
            &pending,
            halley_ipc::Response::Source(halley_ipc::SourceChooserResponse::Cancelled),
        );
        let (screenshot, _) = listener.accept().unwrap();
        assert!(matches!(
            read_request(&screenshot),
            halley_ipc::Request::Screenshot(_)
        ));
        reply(
            &screenshot,
            halley_ipc::Response::Screenshot(halley_ipc::ScreenshotResponse::Saved {
                path: "/tmp/test screenshot.png".into(),
            }),
        );
    });
    let selecting_client = client.clone();
    let selecting = std::thread::spawn(move || {
        let cast = Proxy::new(
            &selecting_client,
            BACKEND,
            PATH,
            "org.freedesktop.impl.portal.ScreenCast",
        )
        .unwrap();
        let result: (u32, Vardict) = cast
            .call(
                "SelectSources",
                &(
                    path(REQUEST),
                    path(SESSION),
                    "test.app",
                    options("types", halley_ipc::SOURCE_MONITOR),
                ),
            )
            .unwrap();
        result.0
    });
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("chooser request never reached compositor");
    // Call Properties.Get directly so the regression fails with a bounded timeout,
    // rather than waiting indefinitely on the client's property-cache initialization.
    let properties = Proxy::new(&client, BACKEND, PATH, "org.freedesktop.DBus.Properties").unwrap();
    let version: OwnedValue = properties
        .call(
            "Get",
            &("org.freedesktop.impl.portal.ScreenCast", "version"),
        )
        .unwrap();
    assert_eq!(u32::try_from(version).unwrap(), 6);
    let foreign_request = Proxy::new(
        &other,
        BACKEND,
        REQUEST,
        "org.freedesktop.impl.portal.Request",
    )
    .unwrap();
    let denied: zbus::Result<()> = foreign_request.call("Close", &());
    assert!(
        matches!(denied, Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == "org.freedesktop.DBus.Error.AccessDenied")
    );
    let request = Proxy::new(
        &client,
        BACKEND,
        REQUEST,
        "org.freedesktop.impl.portal.Request",
    )
    .unwrap();
    request.call::<_, _, ()>("Close", &()).unwrap();
    assert_eq!(selecting.join().unwrap(), 1);

    let shot = Proxy::new(
        &client,
        BACKEND,
        PATH,
        "org.freedesktop.impl.portal.Screenshot",
    )
    .unwrap();
    let (code, results): (u32, Vardict) = shot
        .call(
            "Screenshot",
            &(path(REQUEST), "test.app", "", options("target", 1)),
        )
        .unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        <&str>::try_from(&results["uri"]).unwrap(),
        "file:///tmp/test%20screenshot.png"
    );
    compositor.join().unwrap();
    let session = Proxy::new(
        &client,
        BACKEND,
        SESSION,
        "org.freedesktop.impl.portal.Session",
    )
    .unwrap();
    let foreign_session = Proxy::new(
        &other,
        BACKEND,
        SESSION,
        "org.freedesktop.impl.portal.Session",
    )
    .unwrap();
    let denied: zbus::Result<()> = foreign_session.call("Close", &());
    assert!(
        matches!(denied, Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == "org.freedesktop.DBus.Error.AccessDenied")
    );
    session.call::<_, _, ()>("Close", &()).unwrap();
    let (code, _): (u32, Vardict) = cast
        .call(
            "CreateSession",
            &(path(REQUEST), path(SESSION), "test.app", Vardict::new()),
        )
        .unwrap();
    assert_eq!(code, 0, "closed session was not removed");
    session.call::<_, _, ()>("Close", &()).unwrap();
}

#[test]
fn closing_a_session_cancels_its_pending_source_chooser() {
    let mut bus = Process(
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut address = String::new();
    std::io::BufReader::new(bus.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim();
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let runtime = Runtime(std::env::temp_dir().join(format!(
        "halley-portal-session-close-{}-{unique}",
        std::process::id()
    )));
    std::fs::create_dir_all(runtime.0.join("halley")).unwrap();
    let listener = UnixListener::bind(runtime.0.join("halley/halley.sock")).unwrap();
    let _backend = Process(
        Command::new(env!("CARGO_BIN_EXE_xdg-desktop-portal-halley"))
            .env("DBUS_SESSION_BUS_ADDRESS", address)
            .env("XDG_RUNTIME_DIR", &runtime.0)
            .env("PIPEWIRE_REMOTE", "nonexistent-test-pipewire")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = connection(address);
    let bus_proxy = zbus::blocking::fdo::DBusProxy::new(&client).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !bus_proxy
        .name_has_owner(BusName::try_from(BACKEND).unwrap())
        .unwrap()
    {
        assert!(Instant::now() < deadline, "backend did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    let cast = Proxy::new(
        &client,
        BACKEND,
        PATH,
        "org.freedesktop.impl.portal.ScreenCast",
    )
    .unwrap();
    let (code, _): (u32, Vardict) = cast
        .call(
            "CreateSession",
            &(path(REQUEST), path(SESSION), "test.app", Vardict::new()),
        )
        .unwrap();
    assert_eq!(code, 0);
    let (entered_tx, entered_rx) = mpsc::channel();
    let compositor = std::thread::spawn(move || {
        let (pending, _) = listener.accept().unwrap();
        assert!(matches!(
            read_request(&pending),
            halley_ipc::Request::ChooseSource(_)
        ));
        listener.set_nonblocking(true).unwrap();
        entered_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut cancelled = false;
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((cancel, _)) => {
                    assert!(matches!(read_request(&cancel),
                        halley_ipc::Request::CancelSourceChooser { request_handle } if request_handle == REQUEST));
                    reply(&cancel, halley_ipc::Response::Ack);
                    cancelled = true;
                    break;
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(err) => panic!("accept cancel request: {err}"),
            }
        }
        reply(
            &pending,
            halley_ipc::Response::Source(halley_ipc::SourceChooserResponse::Cancelled),
        );
        cancelled
    });
    let selecting_client = client.clone();
    let selecting = std::thread::spawn(move || {
        let cast = Proxy::new(
            &selecting_client,
            BACKEND,
            PATH,
            "org.freedesktop.impl.portal.ScreenCast",
        )
        .unwrap();
        let (code, _): (u32, Vardict) = cast
            .call(
                "SelectSources",
                &(
                    path(REQUEST),
                    path(SESSION),
                    "test.app",
                    options("types", halley_ipc::SOURCE_MONITOR),
                ),
            )
            .unwrap();
        code
    });
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let session = Proxy::new(
        &client,
        BACKEND,
        SESSION,
        "org.freedesktop.impl.portal.Session",
    )
    .unwrap();
    session.call::<_, _, ()>("Close", &()).unwrap();
    let cancelled = compositor.join().unwrap();
    assert_eq!(selecting.join().unwrap(), 1);
    assert!(
        cancelled,
        "Session.Close left its source chooser active in the compositor"
    );
}
