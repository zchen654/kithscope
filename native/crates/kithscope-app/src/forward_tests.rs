//! Port forwards from the inspector against the owned loopback peer, which
//! announces the port and echoes data. Nothing here connects to a cluster.
use super::{Fixture, connect};
use crate::test_wait::StateWait;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};

fn pod(uid: &str) -> serde_json::Value {
    json!({
        "apiVersion":"v1","kind":"Pod",
        "metadata":{"name":"owned-legacy-resource","namespace":"test","uid":uid,"resourceVersion":"forward-rv"},
        "spec":{"containers":[{"name":"app","image":"fixture:owned","ports":[
            {"name":"http","containerPort":8080,"protocol":"TCP"},
            {"name":"metrics","containerPort":9090,"protocol":"TCP"},
            {"name":"dns","containerPort":53,"protocol":"UDP"}]}]},
        "status":{"phase":"Running","containerStatuses":[{"name":"app","image":"fixture:owned","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{"startedAt":"2026-11-14T00:00:00Z"}}}]}
    })
}

/// Each test binds 8080 or 9090 by preference and some expect to get the same
/// port again; parallel tests would take it from them.
static LOCAL_PORTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn ports() -> std::sync::MutexGuard<'static, ()> {
    LOCAL_PORTS.lock().unwrap_or_else(|e| e.into_inner())
}

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("pod-forward.json", &json!(true));
    fixture.control("legacy-object.json", &pod("owned-legacy-Pod"));
    fixture
}

fn inspect(app: &mut nsh_testing::Headless) {
    app.press("label:Pods").unwrap();
    app.wait_state("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Inspect resource").unwrap();
    app.wait_state("label:Forward port http").unwrap();
}

/// The local port a running forward shows.
fn local_port(app: &mut nsh_testing::Headless, label: &str) -> u16 {
    app.wait_until("forward listening", Duration::from_secs(5), |s| {
        s.matches(&format!("label:Stop forwarding port {label}"))
            .unwrap_or(false)
            && s.texts().iter().any(|t| {
                t.strip_prefix("localhost:")
                    .is_some_and(|p| p.parse::<u16>().is_ok())
            })
    })
    .unwrap();
    app.screen()
        .texts()
        .iter()
        .rev()
        .find_map(|t| t.strip_prefix("localhost:")?.parse::<u16>().ok())
        .unwrap()
}

fn round_trip(port: u16) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    const MESSAGE: &[u8] = b"kithscope-forward";
    stream.write_all(MESSAGE).unwrap();
    let mut echoed = [0u8; MESSAGE.len()];
    stream.read_exact(&mut echoed).unwrap();
    assert_eq!(&echoed[..], MESSAGE);
}

#[test]
fn context_picker_shows_last_used_while_sessions_keep_running() {
    let _ports = ports();
    let fixture = fixture();
    fixture.control("busy-logs", &json!(30));
    let other = fixture.config().with_file_name("other.kubeconfig");
    std::fs::copy(fixture.config(), &other).unwrap();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.wait_state("label:Owned resource workflows · Live")
        .unwrap();
    app.press("label:Settings").unwrap();
    app.press("label:Settings Connections").unwrap();
    crate::connections_ui::testing::add_context(
        &mut app,
        &other,
        "resource-fixture",
        Some("Other context"),
        Some("test"),
    );
    app.press("label:Close settings").unwrap();
    inspect(&mut app);
    app.press("label:Forward port http").unwrap();
    let port = local_port(&mut app, "http");
    app.press("label:Current logs for container app").unwrap();
    app.wait_until(
        "the original logs are streaming",
        Duration::from_secs(5),
        |_| {
            fixture.requests().iter().any(|r| {
                r["path"]
                    .as_str()
                    .is_some_and(|p| p.contains("/log?") && p.contains("follow=true"))
            })
        },
    )
    .unwrap();

    app.press("label:Owned resource workflows · Live").unwrap();
    let other_option = "role:option[/^Other context · /]";
    app.wait_state(other_option).unwrap();
    // Group labels are part of the switcher now, including the source
    // of a never-used context. No recent group until a second success.
    app.wait_state("text:Current").unwrap();
    app.wait_state("text:other.kubeconfig").unwrap();
    assert!(!app.screen().matches("text:Recent").unwrap());
    app.press(other_option).unwrap();
    let card = "label:Other context · Live";
    app.wait_state(card).unwrap();
    app.press(card).unwrap();
    app.wait_state("role:option[/^Owned resource workflows · .* · Last used just now$/]")
        .unwrap();
    app.wait_state("text:just now").unwrap();
    let current = "role:option[/^Other context · .* · Live$/]";
    assert_eq!(
        app.screen().accessibility_state(current).unwrap().checked,
        Some(nsh_core::Checked::True)
    );
    app.wait_state("text:Recent").unwrap();
    assert!(
        !app.screen()
            .matches("role:option[/^Owned resource workflows .* (log stream|port forward)/]")
            .unwrap(),
        "running sessions do not replace the picker timestamp"
    );
    app.press_key("escape").unwrap();
    round_trip(port);
    app.press("label:Work tab Logs · owned-legacy-resource")
        .unwrap();
    app.press("label:Stop log stream").unwrap();
    app.press("label:Forwards · 1 running").unwrap();
    app.press("label:Stop forwarding owned-legacy-resource · 8080")
        .unwrap();
}

#[test]
fn inspector_ports_forward_echo_stop_and_start_again_from_recent() {
    let _ports = ports();
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    inspect(&mut app);
    // UDP cannot be forwarded by Kubernetes; only TCP ports are offered.
    assert!(!app.screen().matches("label:Forward port dns").unwrap());
    app.press("label:Forward port http").unwrap();
    let port = local_port(&mut app, "http");
    round_trip(port);
    // The sidebar lists running forwards; the page manages them.
    app.wait_state("label:Forwards · 1 running").unwrap();
    app.press("label:Stop forwarding port http").unwrap();
    app.wait_for_gone("label:Stop forwarding port http", Duration::from_secs(2))
        .unwrap();
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "stopping releases the local port"
    );
    app.press("label:Forwards · 0 running").unwrap();
    app.wait_state("text:Recent").unwrap();
    app.press("label:Start forwarding owned-legacy-resource · 8080")
        .unwrap();
    app.wait_state("label:Stop forwarding owned-legacy-resource · 8080")
        .unwrap();
    app.wait_state(&format!("text:localhost:{port}")).unwrap();
    round_trip(port);
}

#[test]
fn busy_local_ports_fall_back_unless_chosen() {
    let _ports = ports();
    let fixture = fixture();
    let busy = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let taken = busy.local_addr().unwrap().port();
    let mut target = pod("owned-legacy-Pod");
    target["spec"]["containers"][0]["ports"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"admin","containerPort":9081,"protocol":"TCP"}));
    fixture.control("legacy-object.json", &target);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    inspect(&mut app);
    // A chosen port that is taken is refused, never silently replaced.
    app.press("label:Forward port http to a chosen local port")
        .unwrap();
    app.clear("label:Local port for 8080").unwrap();
    app.type_text("label:Local port for 8080", &taken.to_string())
        .unwrap();
    app.submit("label:Local port for 8080").unwrap();
    app.wait_state("text:That local port is in use on this Mac. Choose another.")
        .unwrap();
    // Forward (the same port as the remote one) falls back to a free one.
    app.press("label:Forward port metrics").unwrap();
    let port = local_port(&mut app, "metrics");
    round_trip(port);
    app.press("label:Forward port admin").unwrap();
    let admin = local_port(&mut app, "admin");
    app.press("label:Forwards · 2 running").unwrap();
    app.press("label:Stop all").unwrap();
    app.wait_state("label:Forwards · 0 running").unwrap();
    app.wait_state("label:Forward owned-legacy-resource · 8080 again")
        .unwrap();
    assert!(
        app.screen()
            .shows("That local port is in use on this Mac. Choose another.")
    );
    for p in [port, admin] {
        assert!(TcpStream::connect(("127.0.0.1", p)).is_err());
    }
    drop(busy);
}

#[test]
fn a_replaced_pod_stops_the_forward_and_says_so() {
    let _ports = ports();
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    inspect(&mut app);
    app.press("label:Forward port http").unwrap();
    let port = local_port(&mut app, "http");
    round_trip(port);
    fixture.control("legacy-object.json", &pod("replacement-Pod"));
    app.wait_until("forward stopped", Duration::from_secs(8), |s| {
        s.shows("The Pod was replaced; forwarding stopped.")
    })
    .unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
}

#[test]
fn option_command_f_forwards_a_port_from_the_keyboard() {
    let _ports = ports();
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    inspect(&mut app);
    app.press_key("mod+alt+f").unwrap();
    app.wait_state("text:↑↓ choose · ↩ forward · esc").unwrap();
    app.press_key("down").unwrap();
    app.press_key("enter").unwrap();
    let port = local_port(&mut app, "metrics");
    round_trip(port);
    assert!(app.screen().matches("label:Forward port http").unwrap());
}

#[test]
fn a_service_offers_its_ports_and_reports_resolution_in_place() {
    let _ports = ports();
    let fixture = Fixture::new();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    app.wait_state("text:web-service").unwrap();
    app.press("text:web-service").unwrap();
    // The Service's own port (80, named web) is forwardable in its inspector.
    app.wait_state("label:Forward port web").unwrap();
    app.press("label:Forward port web").unwrap();
    // The fixture serves no Pod behind it: resolution fails in place, and
    // nothing binds a local port.
    app.wait_state(
        "text:No running Pod is available; choose a new target explicitly after workload changes.",
    )
    .unwrap();
    assert!(app.screen().matches("label:Forward port web").unwrap());
}

#[test]
fn the_row_menu_forwards_a_port_through_the_inspector() {
    let _ports = ports();
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Forward port").unwrap();
    app.wait_state("text:↑↓ choose · ↩ forward · esc").unwrap();
    app.press_key("enter").unwrap();
    let port = local_port(&mut app, "http");
    round_trip(port);
}

#[test]
fn a_resource_tab_forwards_its_ports_and_keeps_them_while_browsing() {
    let _ports = ports();
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Open in tab").unwrap();
    app.wait_state("label:Close Pod · owned-legacy-resource")
        .unwrap();
    // The page's own Ports, from its retained connection and target.
    app.wait_state("label:Forward port http").unwrap();
    assert!(!app.screen().matches("label:Forward port dns").unwrap());
    app.press("label:Forward port http").unwrap();
    let port = local_port(&mut app, "http");
    round_trip(port);
    app.press("label:Deployments").unwrap();
    app.wait_state("label:Search deployments").unwrap();
    round_trip(port);
    app.wait_state("label:Forwards · 1 running").unwrap();
}

#[test]
fn recent_forwards_are_kept_between_launches_and_start_on_their_own_connection() {
    let _ports = ports();
    let fixture = fixture();
    let store = fixture.config().with_file_name("forwards.json");
    let mut app = crate::tsx::tests::start_with_forward_store(store.clone());
    connect(&mut app, &fixture);
    inspect(&mut app);
    app.press("label:Forward port http").unwrap();
    let port = local_port(&mut app, "http");
    // A running forward is saved too, so quitting keeps it.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !std::fs::read_to_string(&store).is_ok_and(|s| s.contains("owned-legacy-resource")) {
        assert!(
            std::time::Instant::now() < deadline,
            "a running forward is saved"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    app.press("label:Stop forwarding port http").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !std::fs::read_to_string(&store).is_ok_and(|s| s.contains("owned-legacy-resource")) {
        assert!(std::time::Instant::now() < deadline, "Recent is saved");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(app);

    // The next launch: the Pod was replaced meanwhile, so it is found by name.
    fixture.control("legacy-object.json", &pod("owned-legacy-Pod-2"));
    let mut app = crate::tsx::tests::start_with_forward_store(store.clone());
    let start = "label:Start forwarding owned-legacy-resource · 8080";
    app.press("label:Forwards · 0 running").unwrap();
    app.wait_state(start).unwrap();
    assert!(
        !app.screen().enabled(start).unwrap(),
        "a saved forward waits for its own connection"
    );
    connect(&mut app, &fixture);
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("label:Forwards · 0 running").unwrap();
    app.wait_until("its connection is live", Duration::from_secs(5), |s| {
        s.enabled(start).unwrap_or(false)
    })
    .unwrap();
    app.press(start).unwrap();
    app.wait_state("label:Stop forwarding owned-legacy-resource · 8080")
        .unwrap();
    app.wait_state(&format!("text:localhost:{port}")).unwrap();
    round_trip(port);
    // Started again, it leaves Recent; on disk it stays, as a running forward.
    assert!(!app.screen().matches(start).unwrap());
    assert!(std::fs::read_to_string(&store).is_ok_and(|s| s.contains("owned-legacy-resource")));
}

#[test]
fn same_pod_and_port_open_independent_tunnels_on_two_connections() {
    let _ports = ports();
    let first = fixture();
    let second = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &first);
    inspect(&mut app);
    app.press("label:Forward port http").unwrap();
    let original = local_port(&mut app, "http");
    app.press("label:Settings").unwrap();
    app.press("label:Settings Connections").unwrap();
    crate::connections_ui::testing::add_context(
        &mut app,
        &second.config(),
        "resource-fixture",
        Some("Second origin"),
        Some("test"),
    );
    app.press("label:Connect Second origin").unwrap();
    inspect(&mut app);
    app.press("label:Forward port http").unwrap();
    let other = local_port(&mut app, "http");
    assert_ne!(other, original);
    round_trip(original);
    round_trip(other);
    app.press("label:Stop forwarding port http").unwrap();
    round_trip(original);
}

#[test]
fn repeated_attempts_at_capacity_leave_only_the_eight_running_forwards() {
    let _ports = ports();
    let fixture = fixture();
    let mut object = pod("owned-legacy-Pod");
    object["spec"]["containers"][0]["ports"] = json!(
        (0..9)
            .map(|i| json!({
                "name":format!("p{i}"),"containerPort":31000+i,"protocol":"TCP"
            }))
            .collect::<Vec<_>>()
    );
    fixture.control("legacy-object.json", &object);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Inspect resource").unwrap();
    for i in 0..8 {
        let label = format!("label:Forward port p{i}");
        app.wait_state(&label).unwrap();
        app.press(&label).unwrap();
        app.wait_state(&format!("label:Stop forwarding port p{i}"))
            .unwrap();
    }
    for _ in 0..12 {
        app.press("label:Forward port p8").unwrap();
    }
    app.wait_state("text:Stop a forward first (8 running).")
        .unwrap();
    app.press("label:Forwards · 8 running").unwrap();
    app.wait_state("label:Stop forwarding owned-legacy-resource · 31000")
        .unwrap();
    assert!(
        !app.screen()
            .matches("label:Forward owned-legacy-resource · 31008 again")
            .unwrap()
    );
    assert!(
        !app.screen()
            .matches("label:Stop forwarding owned-legacy-resource · 31008")
            .unwrap()
    );
}
