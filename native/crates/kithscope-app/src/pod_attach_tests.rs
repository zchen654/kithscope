//! Attach (`kubectl attach -i`) through the actual workspace and native terminal,
//! against the owned TLS WebSocket peer that also answers the shell.
use super::{Fixture, connect};
use crate::test_wait::StateWait;
use serde_json::{Value, json};
use std::time::Duration;

const POD: &str = "owned-legacy-resource";

/// `app` keeps stdin open with a TTY, `stream` keeps stdin open without one, and
/// `plain` is an ordinary container that Attach must not offer.
fn object(stdin: bool) -> Value {
    let flag = |tty: bool| {
        if stdin {
            json!({"stdin":true,"tty":tty})
        } else {
            json!({})
        }
    };
    let container = |name: &str, extra: Value| {
        let mut value = json!({"name":name,"image":"fixture:owned"});
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        value
    };
    let running = |name: &str| json!({"name":name,"image":"fixture:owned","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{"startedAt":"2026-11-14T00:00:00Z"}}});
    json!({
        "apiVersion":"v1","kind":"Pod",
        "metadata":{"name":POD,"namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"attach-rv"},
        "spec":{"containers":[container("app",flag(true)),container("stream",flag(false)),container("plain",json!({}))]},
        "status":{"phase":"Running","containerStatuses":[running("app"),running("stream"),running("plain")]}
    })
}
fn fixture(stdin: bool) -> Fixture {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("pod-shell.json", &json!({"mode":"echo"}));
    fixture.control("legacy-object.json", &object(stdin));
    fixture
}
fn events(fixture: &Fixture) -> Vec<Value> {
    std::fs::read_to_string(fixture.state.join("shell-events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}
fn sent(fixture: &Fixture) -> Vec<u8> {
    events(fixture)
        .iter()
        .filter(|e| e["channel"] == 0)
        .flat_map(|e| {
            e["bytes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as u8)
        })
        .collect()
}
fn paths(fixture: &Fixture, route: &str) -> Vec<String> {
    fixture
        .requests()
        .iter()
        .filter_map(|r| r["path"].as_str().map(str::to_owned))
        .filter(|p| p.contains(route))
        .collect()
}
fn menu(app: &mut nsh_testing::Headless) {
    app.press("label:Pods").unwrap();
    app.wait_state(&format!("label:Actions for {POD}")).unwrap();
    app.press(&format!("label:Actions for {POD}")).unwrap();
    app.wait_state("label:Shell").unwrap();
}
fn attach_from_menu(app: &mut nsh_testing::Headless) {
    menu(app);
    app.press("label:Attach").unwrap();
    app.wait_state("label:Close shell").unwrap();
}
fn inspect(app: &mut nsh_testing::Headless) {
    menu(app);
    app.press_key("escape").unwrap();
    app.press(&format!("label:Actions for {POD}")).unwrap();
    app.press("label:Inspect resource").unwrap();
    app.wait_state("label:Shell for container app").unwrap();
}

#[test]
fn attach_is_offered_only_for_containers_that_keep_stdin_open() {
    {
        let fixture = fixture(false);
        let mut app = crate::tsx::tests::start();
        connect(&mut app, &fixture);
        menu(&mut app);
        assert!(
            !app.screen().matches("label:Attach").unwrap(),
            "no container keeps stdin open"
        );
        app.press_key("escape").unwrap();
        app.press(&format!("label:Actions for {POD}")).unwrap();
        app.press("label:Inspect resource").unwrap();
        app.wait_state("label:Shell for container plain").unwrap();
        for name in ["app", "stream", "plain"] {
            assert!(
                !app.screen()
                    .matches(&format!("label:Attach to container {name}"))
                    .unwrap()
            );
        }
    }
    let fixture = fixture(true);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    menu(&mut app);
    assert!(app.screen().matches("label:Attach").unwrap());
    app.press_key("escape").unwrap();
    app.press(&format!("label:Actions for {POD}")).unwrap();
    app.press("label:Inspect resource").unwrap();
    app.wait_state("label:Attach to container app").unwrap();
    assert!(
        app.screen()
            .matches("label:Attach to container stream")
            .unwrap()
    );
    assert!(
        !app.screen()
            .matches("label:Attach to container plain")
            .unwrap()
    );
    assert!(
        app.screen()
            .matches("label:Shell for container plain")
            .unwrap()
    );
    // The resource tab offers it the same way, on its captured target.
    app.press("label:Open resource in tab").unwrap();
    app.wait_until("resource tab containers", Duration::from_secs(10), |s| {
        s.matches(&format!("label:Work tab Pod · {POD}")).unwrap()
            && s.count("label:Attach to container app").unwrap() >= 1
    })
    .unwrap();
    assert!(
        !app.screen()
            .matches("label:Attach to container plain")
            .unwrap()
    );
    app.press("label:Attach to container app").unwrap();
    app.wait_state(&format!("label:Work tab Attach · {POD}"))
        .unwrap();
    app.wait_state("text:Attached").unwrap();
    assert!(
        paths(&fixture, "/exec?").is_empty(),
        "attach runs no command"
    );
    assert_eq!(paths(&fixture, "/attach?").len(), 1);
}

#[test]
fn attach_sends_keys_and_resize_and_stop_only_detaches() {
    let fixture = fixture(true);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    attach_from_menu(&mut app);
    app.wait_state("text:Attached").unwrap();
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    assert!(app.screen().matches("label:Attached terminal").unwrap());
    assert!(
        !app.screen().matches("label:Shell executable").unwrap(),
        "attach runs no shell"
    );
    let attach = paths(&fixture, "/attach?");
    assert_eq!(attach.len(), 1);
    let path = &attach[0];
    assert!(
        path.contains("container=app") && path.contains("tty=true") && path.contains("stdin=true"),
        "{path}"
    );
    assert!(!path.contains("command="), "{path}");
    assert!(paths(&fixture, "/exec?").is_empty());

    app.type_text("label:Attached terminal", "hello").unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:echo: hello").unwrap();
    // Ctrl-C goes to the process; the session stays attached.
    app.press_key("ctrl+c").unwrap();
    app.wait_until(
        "interrupt reaches the process",
        Duration::from_secs(5),
        |_| sent(&fixture).contains(&3),
    )
    .unwrap();
    assert!(app.shows("Attached"));
    assert!(
        events(&fixture).iter().any(|e| e["channel"] == 4),
        "the TTY's size reaches the container"
    );

    // Stop detaches: the stream closes and nothing ends the process.
    let before = sent(&fixture);
    app.press("label:Stop attach").unwrap();
    app.wait_state("text:Detached").unwrap();
    app.wait_until("peer sees the stream close", Duration::from_secs(5), |_| {
        events(&fixture).iter().any(|e| e["channel"] == -1)
    })
    .unwrap();
    assert_eq!(
        sent(&fixture),
        before,
        "no interrupt or end of input on Stop"
    );
    assert!(
        !fixture.requests().iter().any(|r| r["method"] != "GET"),
        "detaching changes nothing in the cluster"
    );
    assert!(app.screen().enabled("label:Reattach").unwrap());
    assert!(
        app.screen()
            .matches(&format!("label:Work tab Attach · {POD}"))
            .unwrap(),
        "the session keeps its tab"
    );
    // Closing never asks: detaching cannot stop anything.
    app.press("label:Close shell").unwrap();
    assert!(!app.screen().matches("text:End shell session?").unwrap());
    app.wait_until("attach tab closed", Duration::from_secs(5), |s| {
        !s.matches("label:Attached terminal").unwrap()
    })
    .unwrap();
}

#[test]
fn attach_without_a_tty_is_a_line_stream_without_resize() {
    let fixture = fixture(true);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    inspect(&mut app);
    app.press("label:Attach to container stream").unwrap();
    app.wait_state("text:Attached").unwrap();
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    let attach = paths(&fixture, "/attach?");
    assert_eq!(attach.len(), 1);
    assert!(attach[0].contains("container=stream"), "{}", attach[0]);
    assert!(!attach[0].contains("tty=true"), "{}", attach[0]);
    app.type_text("label:Attached terminal", "hi").unwrap();
    app.idle(Duration::from_millis(80)).unwrap();
    assert!(sent(&fixture).is_empty(), "a line is sent whole");
    app.press_key("enter").unwrap();
    app.wait_state("text:echo: hi").unwrap();
    assert_eq!(sent(&fixture), b"hi\n");
    app.press_key("left").unwrap();
    app.idle(Duration::from_millis(80)).unwrap();
    assert_eq!(sent(&fixture), b"hi\n", "escape sequences stay local");
    assert!(
        !events(&fixture).iter().any(|e| e["channel"] == 4),
        "no TTY, so no window size"
    );
}

#[test]
fn a_replaced_pod_ends_the_attach_session() {
    let fixture = fixture(true);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    attach_from_menu(&mut app);
    app.wait_state("text:Attached").unwrap();
    let mut replaced = object(true);
    replaced["metadata"]["uid"] = json!("replacement-pod");
    fixture.control("legacy-object.json", &replaced);
    app.wait_until("replacement ends it", Duration::from_secs(15), |s| {
        s.shows("Pod replaced")
    })
    .unwrap();
    assert!(!app.screen().matches("label:Stop attach").unwrap());
    assert_eq!(paths(&fixture, "/attach?").len(), 1, "never retargets");
}

#[test]
fn two_attaches_are_two_sessions() {
    let fixture = fixture(true);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    attach_from_menu(&mut app);
    app.wait_state("text:Attached").unwrap();
    attach_from_menu(&mut app);
    app.wait_until("second attach", Duration::from_secs(5), |s| {
        s.count(&format!("label:Work tab Attach · {POD}")).unwrap() == 2
    })
    .unwrap();
    app.wait_until("two streams", Duration::from_secs(5), |_| {
        paths(&fixture, "/attach?").len() == 2
    })
    .unwrap();
    app.wait_state("text:Attached").unwrap();
    app.type_text("label:Attached terminal", "second").unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:echo: second").unwrap();
}
