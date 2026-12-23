//! The actual workspace/native terminal path, against an owned TLS WebSocket peer.
use super::{Fixture, connect};
use crate::test_wait::StateWait;
use serde_json::{Value, json};
use std::time::Duration;

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control("pod-shell.json", &json!({"mode":"echo"}));
    fixture.control("legacy-object.json", &json!({
        "apiVersion":"v1","kind":"Pod",
        "metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"shell-rv"},
        "spec":{"containers":[{"name":"app","image":"fixture:owned"},{"name":"sidecar","image":"fixture:owned"}],"initContainers":[{"name":"setup","image":"fixture:owned"}]},
        "status":{"phase":"Running","containerStatuses":[{"name":"app","image":"fixture:owned","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{"startedAt":"2026-11-14T00:00:00Z"}}},{"name":"sidecar","image":"fixture:owned","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{}}}],"initContainerStatuses":[{"name":"setup","image":"fixture:owned","imageID":"fixture","ready":false,"restartCount":0,"state":{"terminated":{"exitCode":0,"reason":"Completed"}}}]}
    }));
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
/// Closing a running shell asks first; these tests answer End session.
/// Closing a running shell asks inside the app; this answers End session.
fn confirm_end(app: &mut nsh_testing::Headless) {
    app.wait_state("label:End session").unwrap();
    app.press("label:End session").unwrap();
}
fn open_row(app: &mut nsh_testing::Headless) {
    app.press("label:Pods").unwrap();
    app.wait_state("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.wait_state("label:Shell").unwrap();
    app.press("label:Shell").unwrap();
    app.wait_state("label:Close shell").unwrap();
}

#[test]
fn workspace_shell_uses_captured_target_native_keys_resize_and_explicit_lifecycle() {
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    assert!(
        app.screen()
            .matches("label:Resize shell pane with keyboard")
            .unwrap()
    );
    // Shell is a dock, so its original list stays visible.
    assert!(app.screen().matches("label:Search pods").unwrap());
    assert!(!app.screen().matches("label:Start shell").unwrap());
    app.press("label:Expand shell").unwrap();
    app.wait_until(
        "expanded shell hides list",
        Duration::from_secs(15),
        |screen| !screen.matches("label:Search pods").unwrap(),
    )
    .unwrap();
    assert!(
        !app.screen()
            .matches("label:Resize shell pane with keyboard")
            .unwrap()
    );
    app.press("label:Collapse shell").unwrap();
    app.wait_state("label:Search pods").unwrap();
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    let request = fixture
        .requests()
        .into_iter()
        .find(|r| r["path"].as_str().is_some_and(|p| p.contains("/exec?")))
        .unwrap();
    let path = request["path"].as_str().unwrap();
    assert!(
        path.contains("container=app") && path.contains("tty=true") && path.contains("stdin=true")
    );
    assert!(path.contains("command=%2Fbin%2Fsh") || path.contains("command=/bin/sh"));
    assert!(path.contains("command=-c") && path.contains("exec"));
    app.type_text("label:Pod shell terminal", "hello").unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:echo: hello").unwrap();
    app.press_key("ctrl+c").unwrap();
    app.wait_until("interrupt displayed", Duration::from_secs(15), |s| {
        s.texts().iter().any(|t| t.contains("^C"))
    })
    .unwrap();
    assert!(sent(&fixture).contains(&3));
    assert!(events(&fixture).iter().any(|e| e["channel"] == 4));
    app.press_key("mod+escape").unwrap();
    app.press("label:Pods").unwrap();
    app.wait_state("label:Search pods").unwrap();
    app.press("label:Work tab Shell · owned-legacy-resource")
        .unwrap();
    app.wait_state("text:echo: hello").unwrap();
    app.type_text("label:Pod shell terminal", "unicode")
        .unwrap();
    app.press_key("enter").unwrap();
    // The renderer may place the spaces in their own segments. Reassemble
    // the output up to the next prompt, independent of its segmentation.
    let line = |s: &nsh_testing::Screen| {
        let texts = s.texts();
        let at = texts.iter().position(|t| t.starts_with("中文"))?;
        Some(
            texts[at..]
                .iter()
                .take_while(|t| !t.starts_with("fixture $"))
                .copied()
                .collect::<String>(),
        )
    };
    app.wait_until(
        "Complete Unicode output arrives",
        // Generous for a loaded full-suite run; it returns as soon as it arrives.
        Duration::from_secs(15),
        |s| line(s).as_deref() == Some("中文 é 🙂"),
    )
    .unwrap();
    let unicode = line(app.screen()).unwrap();
    assert_eq!(
        unicode,
        "中文 é 🙂",
        "Unicode output scalar values: {:?}; resize frames: {:?}",
        unicode.chars().map(|c| c as u32).collect::<Vec<_>>(),
        events(&fixture)
            .iter()
            .filter(|e| e["channel"] == 4)
            .collect::<Vec<_>>()
    );
    app.press_key("ctrl+d").unwrap();
    // A clean exit closes the session and its tab, like Close.
    app.wait_for_gone("label:Pod shell terminal", Duration::from_secs(15))
        .unwrap();
    assert!(
        !app.screen()
            .matches("label:Close Shell · owned-legacy-resource")
            .unwrap()
    );
    assert!(
        !app.screen()
            .matches("label:Resize shell pane with keyboard")
            .unwrap()
    );
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|r| r["path"].as_str().is_some_and(|p| p.contains("/exec?")))
            .count(),
        1,
        "no reconnect or fallback"
    );
}

#[test]
fn workspace_shell_failed_start_never_replays_or_falls_back() {
    let fixture = fixture();
    fixture.control("pod-shell.json", &json!({"mode":"no-shell"}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_state("text:Exited · code 127").unwrap();
    app.wait_until("shell-less image error", Duration::from_secs(15), |s| {
        s.texts()
            .iter()
            .any(|t| t.contains("executable not found in container image"))
    })
    .unwrap();
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|r| r["path"].as_str().is_some_and(|p| p.contains("/exec?")))
            .count(),
        1
    );
    assert!(sent(&fixture).is_empty());
    app.press("label:Retry").unwrap();
    app.wait_until(
        "explicit retry starts a separate session",
        Duration::from_secs(15),
        |_| {
            fixture
                .requests()
                .iter()
                .filter(|r| r["path"].as_str().is_some_and(|p| p.contains("/exec?")))
                .count()
                == 2
        },
    )
    .unwrap();
    app.idle(Duration::from_millis(100)).unwrap();
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|r| r["path"].as_str().is_some_and(|p| p.contains("/exec?")))
            .count(),
        2
    );
}

#[test]
fn shell_retains_transport_after_disconnect_and_final_tab_close_stops_it() {
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    app.press("label:Settings").unwrap();
    app.press("label:Settings Connections").unwrap();
    app.wait_state("label:Disconnect").unwrap();
    app.press("label:Disconnect").unwrap();
    app.press("label:Return to workspace").unwrap();
    app.press("label:Work tab Shell · owned-legacy-resource")
        .unwrap();
    app.type_text("label:Pod shell terminal", "original")
        .unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:echo: original").unwrap();
    app.press("label:Close pods").unwrap();
    app.press_key("mod+w").unwrap();
    confirm_end(&mut app);
    app.wait_until("last shell closed", Duration::from_secs(15), |s| {
        !s.matches("label:Pod shell terminal").unwrap()
    })
    .unwrap();
    app.wait_until("owned WebSocket closed", Duration::from_secs(15), |_| {
        events(&fixture).iter().any(|e| e["channel"] == -1)
    })
    .unwrap();
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|r| r["path"].as_str().is_some_and(|p| p.contains("/exec?")))
            .count(),
        1
    );
}

#[test]
fn replaced_pod_before_start_is_rejected_without_exec() {
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    app.wait_state("label:Actions for owned-legacy-resource")
        .unwrap();
    let mut object: Value =
        serde_json::from_slice(&std::fs::read(fixture.state.join("legacy-object.json")).unwrap())
            .unwrap();
    object["metadata"]["uid"] = json!("replacement-pod");
    fixture.control("legacy-object.json", &object);
    open_row(&mut app);
    app.wait_until("replacement rejected", Duration::from_secs(15), |s| {
        s.texts()
            .iter()
            .any(|t| t.contains("original") || t.contains("replaced") || t.starts_with("Failed ·"))
    })
    .unwrap();
    assert!(
        !fixture
            .requests()
            .iter()
            .any(|r| r["path"].as_str().is_some_and(|p| p.contains("/exec?")))
    );
}

#[test]
fn switching_shell_tabs_does_not_rewrite_the_native_input_buffer() {
    use nsh_core::{MountItem, NodeId};
    use std::sync::{Arc, Mutex};
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    let input = Arc::new(Mutex::new(None::<NodeId>));
    let rewrites = Arc::new(Mutex::new(Vec::<String>::new()));
    let (observed_input, observed_rewrites) = (input.clone(), rewrites.clone());
    app.observe(move |_, batch| {
        for item in &batch.items {
            match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some("Pod shell terminal") =>
                {
                    *observed_input.lock().unwrap() = Some(*id);
                }
                MountItem::InputValue { id, text, .. }
                    if Some(*id) == *observed_input.lock().unwrap() =>
                {
                    observed_rewrites.lock().unwrap().push(text.to_string());
                }
                _ => {}
            }
        }
    });
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    app.type_text("label:Pod shell terminal", "before").unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:echo: before").unwrap();
    rewrites.lock().unwrap().clear();
    app.press("label:Settings").unwrap();
    app.press("label:Close settings").unwrap();
    app.press("label:Work tab Shell · owned-legacy-resource")
        .unwrap();
    assert!(
        rewrites.lock().unwrap().is_empty(),
        "tab activation must not schedule a native value rewrite that can erase fresh keystrokes"
    );
    app.type_text("label:Pod shell terminal", "after-return")
        .unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:echo: after-return").unwrap();
    assert_eq!(sent(&fixture), b"before\rafter-return\r");
}

#[test]
fn shell_composition_sends_only_commit_and_paste_uses_terminal_modes() {
    use nsh_core::{EventKind, EventPayload, MountItem, NodeId, PasteEvent, PayloadValue};
    use std::sync::{Arc, Mutex};
    let fixture = fixture();
    fixture.control("pod-shell.json", &json!({"mode":"bracketed"}));
    let mut app = crate::tsx::tests::start();
    let input = Arc::new(Mutex::new(None::<NodeId>));
    let observed = input.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::ViewProps { id, props } = item
                && props.accessibility.label.as_deref() == Some("Pod shell terminal")
            {
                *observed.lock().unwrap() = Some(*id);
            }
        }
    });
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    let id = input.lock().unwrap().expect("native terminal sink");
    let composition = |composing| {
        EventPayload::Map(vec![
            ("composing", PayloadValue::Bool(composing)),
            ("text", PayloadValue::Str(String::new())),
        ])
    };
    app.engine()
        .control()
        .dispatch_event(id, EventKind::CompositionChange, composition(true));
    app.settle();
    app.type_text("label:Pod shell terminal", "ni").unwrap();
    app.press_key("ctrl+c").unwrap();
    app.idle(Duration::from_millis(80)).unwrap();
    assert!(
        sent(&fixture).is_empty(),
        "preedit and composing control keys must remain local"
    );
    app.engine().control().dispatch_event(
        id,
        EventKind::ChangeText,
        EventPayload::Text {
            text: "你".into(),
            count: 2,
        },
    );
    app.engine()
        .control()
        .dispatch_event(id, EventKind::CompositionChange, composition(false));
    app.settle();
    app.wait_until("committed character sent", Duration::from_secs(15), |_| {
        sent(&fixture) == "你".as_bytes()
    })
    .unwrap();
    app.paste("label:Pod shell terminal", &PasteEvent::new("界\nsecond"))
        .unwrap();
    app.wait_until("bracketed paste sent", Duration::from_secs(15), |_| {
        sent(&fixture).ends_with("\x1b[200~界\rsecond\x1b[201~".as_bytes())
    })
    .unwrap();
    app.press_key("ctrl+d").unwrap();
    app.wait_for_gone("label:Pod shell terminal", Duration::from_secs(15))
        .unwrap();
    let before = sent(&fixture);
    app.engine().control().dispatch_event(
        id,
        EventKind::ChangeText,
        EventPayload::Text {
            text: "late".into(),
            count: 3,
        },
    );
    app.idle(Duration::from_millis(50)).unwrap();
    assert_eq!(sent(&fixture), before, "ended terminal rejects input");
}

#[test]
fn shell_defaults_use_fresh_annotation_and_explicit_choice_keeps_original_worker() {
    let fixture = fixture();
    let mut object: Value =
        serde_json::from_slice(&std::fs::read(fixture.state.join("legacy-object.json")).unwrap())
            .unwrap();
    object["metadata"]["annotations"] =
        json!({"kubectl.kubernetes.io/default-container":"sidecar"});
    fixture.control("legacy-object.json", &object);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    let count = || {
        fixture
            .requests()
            .into_iter()
            .filter(|r| r["path"].as_str().is_some_and(|p| p.contains("/exec?")))
            .collect::<Vec<_>>()
    };
    assert!(
        count()[0]["path"]
            .as_str()
            .unwrap()
            .contains("container=sidecar")
    );
    app.press("label:Shell executable").unwrap();
    app.press("role:option[Bash]").unwrap();
    app.wait_until(
        "explicit Bash session starts",
        Duration::from_secs(15),
        |_| count().len() == 2,
    )
    .unwrap();
    assert!(
        count()[1]["path"]
            .as_str()
            .unwrap()
            .contains("command=%2Fbin%2Fbash")
    );
    assert!(!count()[1]["path"].as_str().unwrap().contains("command=-c"));
    app.press("label:Close shell").unwrap();
    confirm_end(&mut app);
    app.wait_until(
        "closed shell left focus tree",
        Duration::from_secs(15),
        |s| !s.matches("label:Pod shell terminal").unwrap(),
    )
    .unwrap();
    app.wait_until("closed shell cancels peer", Duration::from_secs(15), |_| {
        events(&fixture).iter().any(|e| e["channel"] == -1)
    })
    .unwrap();
    app.press("label:Work tab Shell · owned-legacy-resource")
        .unwrap();
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    app.type_text("label:Pod shell terminal", "original-is-retained")
        .unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:echo: original-is-retained").unwrap();
    assert_eq!(count().len(), 2);
}

#[test]
fn shell_and_logs_share_one_utility_position_without_restarting_shell() {
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    app.press("label:Actions for owned-legacy-resource")
        .unwrap();
    app.press("label:Current logs").unwrap();
    app.wait_until("logs take dock", Duration::from_secs(15), |s| {
        !s.matches("label:Pod shell terminal").unwrap()
    })
    .unwrap();
    app.press("label:Work tab Shell · owned-legacy-resource")
        .unwrap();
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    app.type_text("label:Pod shell terminal", "retained")
        .unwrap();
    app.press_key("enter").unwrap();
    app.wait_state("text:echo: retained").unwrap();
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|r| r["path"].as_str().is_some_and(|p| p.contains("/exec?")))
            .count(),
        1
    );
}

#[test]
fn native_terminal_opt_in_and_repeated_special_key_bindings_reach_the_owned_peer() {
    use nsh_core::{
        EventKind, EventPayload, MountItem, PayloadValue, ROOT_ID, keymap::Keystroke, platform::Os,
    };
    use std::sync::{Arc, Mutex};
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    let configs = Arc::new(Mutex::new(Vec::new()));
    let observed = configs.clone();
    let keymap = Arc::new(Mutex::new(None::<Arc<nsh_core::keymap::Keymap>>));
    let observed_keymap = keymap.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::Keymap(map) = item {
                *observed_keymap.lock().unwrap() = Some(map.clone());
            }
            if let MountItem::Input { config, .. } = item {
                observed.lock().unwrap().push((
                    config.raw_key_repeat,
                    config.multiline,
                    config.clear_on_commit,
                ));
            }
        }
    });
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_state("text:Kithscope owned shell fixture")
        .unwrap();
    app.type_text("label:Pod shell terminal", "x").unwrap();
    assert!(
        configs.lock().unwrap().contains(&(true, true, true)),
        "terminal uses the clear-on-commit raw-repeat NSTextView path"
    );
    assert!(
        configs
            .lock()
            .unwrap()
            .iter()
            .any(|(raw, _, clear)| !raw && !clear),
        "ordinary inputs keep system behavior"
    );
    let mut expected = vec![b'x'];
    for (key, bytes) in [
        ("left", b"\x1b[D".as_slice()),
        ("backspace", b"\x7f".as_slice()),
    ] {
        for _ in 0..20 {
            let stroke = Keystroke::parse(key, Os::MacOs).unwrap();
            let guard = keymap.lock().unwrap();
            let map = guard.as_ref().unwrap();
            // The TSX root's bindings belong to its implicit main window.
            let window = map
                .bindings()
                .iter()
                .find_map(|b| b.window)
                .unwrap_or(ROOT_ID);
            let found = map.find_in(window, stroke, true, true);
            drop(guard);
            let binding = found.fired().expect("native repeat event must fire");
            app.engine().control().dispatch_event(
                ROOT_ID,
                EventKind::KeyCommand,
                EventPayload::Value(PayloadValue::Number(binding as f64)),
            );
            app.settle();
            expected.extend_from_slice(bytes);
        }
    }
    app.wait_until(
        "every repeated key reaches peer",
        Duration::from_secs(15),
        |_| sent(&fixture) == expected,
    )
    .unwrap();
    // This checks repeat dispatch, not macOS hardware-generated repeat timing.
}

/// A shell whose remote side never confirms its exit is still closed, and the
/// workspace says so.
#[test]
fn an_unconfirmed_shell_exit_is_reported_after_close() {
    let fixture = fixture();
    fixture.control("pod-shell.json", &json!({"mode":"stubborn"}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_until("shell running", Duration::from_secs(15), |s| {
        s.matches("label:Shell running").unwrap_or(false)
    })
    .unwrap();
    app.press("label:Close shell").unwrap();
    // Return answers End session.
    app.wait_state("text:End shell session?").unwrap();
    app.press_key("enter").unwrap();
    app.wait_until("shell closed", Duration::from_secs(2), |s| {
        !s.matches("label:Pod shell terminal").unwrap()
    })
    .unwrap();
    app.wait_state(
        "text:The shell on owned-legacy-resource closed without confirming its exit. Anything it started may still be running.",
    )
    .unwrap();
    assert!(
        events(&fixture).iter().any(|e| e["channel"] == -1),
        "the connection is dropped regardless"
    );
}

/// Closing a running shell asks first, inside the app and at once; Escape and
/// Cancel keep it, ⌘W again ends it as a person would (Ctrl-C, then Ctrl-D)
/// before the connection is dropped.
#[test]
fn closing_a_running_shell_asks_then_ends_it_gracefully() {
    let fixture = fixture();
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_row(&mut app);
    app.wait_until("shell running", Duration::from_secs(15), |s| {
        s.matches("label:Shell running").unwrap_or(false)
    })
    .unwrap();
    // The confirmation is the app's own, drawn in the frame of the key or press.
    app.press("label:Pod shell terminal").unwrap();
    app.press_key("mod+w").unwrap();
    assert!(app.screen().matches("text:End shell session?").unwrap());
    assert!(app.shows("Anything still running in it will be stopped."));
    app.press_key("escape").unwrap();
    app.wait_for_gone("text:End shell session?", Duration::from_secs(1))
        .unwrap();
    app.press("label:Close shell").unwrap();
    assert!(app.screen().matches("text:End shell session?").unwrap());
    app.press("label:Cancel").unwrap();
    app.wait_for_gone("text:End shell session?", Duration::from_secs(1))
        .unwrap();
    assert!(
        app.screen().matches("label:Pod shell terminal").unwrap(),
        "Escape and Cancel keep it"
    );
    app.press_button(
        "label:Work tab Shell · owned-legacy-resource",
        None,
        nsh_core::MouseButton::Middle,
    )
    .unwrap();
    app.wait_state("label:End session").unwrap();
    app.press("label:Cancel").unwrap();
    app.wait_state("label:Shell running").unwrap();
    // Going elsewhere keeps the session and drops the question.
    app.press("label:Close shell").unwrap();
    app.press("label:Settings").unwrap();
    app.wait_for_gone("text:End shell session?", Duration::from_secs(1))
        .unwrap();
    app.press("label:Close settings").unwrap();
    assert!(!events(&fixture).iter().any(|e| e["channel"] == -1));
    // ⌘W asks, and ⌘W again ends it.
    app.press("label:Pod shell terminal").unwrap();
    app.press_key("mod+w").unwrap();
    app.wait_state("text:End shell session?").unwrap();
    app.press_key("mod+w").unwrap();
    app.wait_until("session ended", Duration::from_secs(15), |_| {
        events(&fixture).iter().any(|e| e["channel"] == -1)
    })
    .unwrap();
    let bytes = sent(&fixture);
    let interrupt = bytes.iter().position(|b| *b == 0x03).expect("Ctrl-C sent");
    assert!(
        bytes[interrupt..].contains(&0x04),
        "end of input follows the interrupt: {bytes:?}"
    );
}
