use super::*;
use serde_json::json;

fn model_text(model: &Model) -> String {
    model
        .snapshot()
        .lines
        .iter()
        .map(TerminalLine::text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn raw_chunks_preserve_unicode_escapes_modes_and_only_protocol_replies() {
    let mut model = Model::new(TerminalSize::new(20, 3));
    assert!(model.event(TerminalEvent::Connected).is_empty());
    for byte in "中文🙂".as_bytes() {
        assert!(model.event(TerminalEvent::Stdout(vec![*byte])).is_empty());
    }
    for bytes in [b"\x1b[3".as_slice(), b"1mred\x1b[0m\x1b[?1h\x1b[?2004h"] {
        assert!(
            model
                .event(TerminalEvent::Stdout(bytes.to_vec()))
                .is_empty()
        );
    }
    assert!(model_text(&model).contains("中文🙂red"));
    assert!(model.snapshot().modes.application_cursor);
    assert!(model.snapshot().modes.bracketed_paste);
    assert!(
        model.snapshot().lines[0]
            .runs
            .iter()
            .any(|run| run.style.fg.is_some())
    );

    // Titles, OSC52, hyperlinks, DCS and bells never become local actions.
    let replies = model.event(TerminalEvent::Stdout(
        b"\x1b]2;untrusted title\x07\x1b]52;c;bmV2ZXI=\x07\x1b]8;;https://example.invalid\x1b\\\x1bPignored\x1b\\\x07\x1b[5n".to_vec(),
    ));
    assert_eq!(replies, [b"\x1b[0n".to_vec()]);
    assert!(!model_text(&model).contains("untrusted title"));
}

#[test]
fn snapshots_between_unicode_bytes_preserve_combining_and_spacing() {
    let mut model = Model::new(TerminalSize::new(80, 24));
    model.event(TerminalEvent::Connected);
    for byte in "中文 é 🙂".as_bytes() {
        model.event(TerminalEvent::Stdout(vec![*byte]));
        let _ = model.snapshot();
    }
    assert!(
        model_text(&model).contains("中文 é 🙂"),
        "{:?}",
        model_text(&model)
    );
}

#[test]
fn terminal_completion_preserves_output_and_does_not_infer_success_from_end() {
    let mut model = Model::new(TerminalSize::default());
    model.event(TerminalEvent::Connected);
    model.event(TerminalEvent::Stdout(b"last output".to_vec()));
    model.event(TerminalEvent::Exit {
        success: false,
        code: Some(139),
    });
    model.event(TerminalEvent::End);
    assert_eq!(
        model.status,
        Status::Exited {
            success: false,
            code: Some(139)
        }
    );
    assert!(model_text(&model).contains("last output"));
    assert!(model.snapshot().cursor.is_none());
    assert!(!model.status.is_active());

    let mut unknown = Model::new(TerminalSize::default());
    unknown.event(TerminalEvent::Connected);
    unknown.event(TerminalEvent::End);
    assert!(matches!(unknown.status, Status::Failed(ref message) if message.contains("unknown")));
}

#[test]
fn resize_and_history_keep_both_screens_within_cell_budget() {
    assert!(VtEmulator::cell_size_bytes() * MAX_CELLS <= 8 * 1024 * 1024);
    let mut model = Model::new(TerminalSize::new(1, 1));
    assert_eq!(model.size.cols, 1);
    model.event(TerminalEvent::Stdout("中文".as_bytes().to_vec()));
    assert!(model.resize(TerminalSize::new(u16::MAX, u16::MAX)));
    assert_eq!(model.size, TerminalSize::new(MAX_COLS, MAX_ROWS));
    for line in 0..700 {
        model.event(TerminalEvent::Stdout(
            format!("line-{line}\r\n").into_bytes(),
        ));
    }
    let snapshot = model.snapshot();
    assert!(snapshot.lines.len() <= HISTORY_ROWS + MAX_ROWS as usize);
    assert!((HISTORY_ROWS + 2 * MAX_ROWS as usize) * MAX_COLS as usize <= MAX_CELLS);
    let text = model_text(&model);
    assert!(text.contains("line-699"));
    assert!(!text.contains("line-0\n"));

    model.event(TerminalEvent::Stdout(
        b"\x1b[?1049h\x1b[2Jalternate".to_vec(),
    ));
    model.resize(TerminalSize::new(4, 2));
    model.event(TerminalEvent::Stdout(b"\x1b[?1049l".to_vec()));
    assert!(model.snapshot().lines.len() <= HISTORY_ROWS + MAX_ROWS as usize);
}

#[test]
fn snapshot_adapter_latches_all_reads_and_suppresses_pending_resize_cursor() {
    let shared = Arc::new(Shared::new());
    let (size, mut requested_size) = watch::channel(TerminalSize::default());
    let mut model = Model::new(TerminalSize::default());
    model.event(TerminalEvent::Connected);
    model.event(TerminalEvent::Stdout(b"old".to_vec()));
    shared.publish(model.snapshot());
    let mut adapter = SnapshotEmulator {
        latched: shared.snapshot(),
        shared: shared.clone(),
        size,
        requested: TerminalSize::default(),
    };
    let first = shared.snapshot();
    model.event(TerminalEvent::Stdout(b"new\x1b[?1h".to_vec()));
    shared.publish(model.snapshot());
    assert_eq!(adapter.line(0).text(), "old");
    assert!(!adapter.modes().application_cursor);
    assert!(adapter.cursor().is_some());
    assert!(Arc::ptr_eq(&first, &adapter.latched));
    assert!(!Arc::ptr_eq(&first, &shared.snapshot()));

    adapter.resize(TerminalSize::new(120, 60));
    assert!(adapter.cursor().is_none());
    assert!(adapter.line_count() >= 60);
    assert_eq!(
        *requested_size.borrow_and_update(),
        TerminalSize::new(120, 60)
    );
    // All read methods still use the first snapshot until a refresh is latched.
    assert_eq!(adapter.line(0).text(), "old");
    adapter.feed(b"");
    assert_eq!(adapter.line(0).text(), "oldnew");
    assert!(adapter.modes().application_cursor);
    assert!(adapter.cursor().is_none());
    model.resize(TerminalSize::new(120, 60));
    shared.publish(model.snapshot());
    adapter.feed(b"");
    assert!(adapter.cursor().is_some());
    // Even geometry outside the accepted cap cannot underflow NSH's row math.
    adapter.resize(TerminalSize::new(u16::MAX, u16::MAX));
    assert_eq!(adapter.line_count(), u16::MAX as usize);
    assert!(adapter.line(usize::MAX).runs.is_empty());
    assert!(adapter.cursor().is_none());
}

fn queued_worker(runtime: &tokio::runtime::Runtime) -> (ShellWorker, mpsc::Receiver<Vec<u8>>) {
    let shared = Arc::new(Shared::new());
    let mut model = Model::new(TerminalSize::default());
    model.event(TerminalEvent::Connected);
    shared.publish(model.snapshot());
    shared.0.lock().unwrap().accepting_input = true;
    let (input, incoming) = mpsc::channel(INPUT_ACTIONS);
    let (size, _) = watch::channel(TerminalSize::default());
    let (ending, _) = watch::channel(false);
    // The stand-in session never reports an outcome; it holds the sender for
    // its lifetime, as `run` would.
    let (exit_report, exit) = watch::channel(None::<bool>);
    let task = runtime.spawn(async move {
        let _report = exit_report;
        std::future::pending::<()>().await
    });
    (
        ShellWorker {
            shared,
            attach: false,
            input,
            size,
            ending,
            exit,
            runtime: runtime.handle().clone(),
            task,
        },
        incoming,
    )
}

#[test]
fn whole_input_action_admission_is_bounded_and_never_admits_a_paste_prefix() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (worker, mut incoming) = queued_worker(&runtime);
    let unicode = "界".repeat(MAX_INPUT / 3);
    worker.send(&unicode).unwrap();
    assert_eq!(incoming.try_recv().unwrap(), unicode.as_bytes());
    assert!(
        worker
            .send(&"x".repeat(MAX_INPUT + 1))
            .unwrap_err()
            .contains("none")
    );
    assert!(incoming.try_recv().is_err());
    assert!(worker.snapshot().status.is_running());
    for index in 0..INPUT_ACTIONS {
        worker.send(&format!("action-{index}")).unwrap();
    }
    assert!(
        worker
            .send("rejected-paste")
            .unwrap_err()
            .contains("not sent")
    );
    let retained: Vec<_> = std::iter::from_fn(|| incoming.try_recv().ok()).collect();
    assert_eq!(retained.len(), INPUT_ACTIONS);
    assert_eq!(retained[0], b"action-0");
    assert!(!retained.iter().any(|bytes| bytes == b"rejected-paste"));
    assert!(matches!(worker.snapshot().status, Status::Failed(_)));
    assert!(worker.send("stale").is_err());
    runtime.block_on(tokio::task::yield_now());
    assert!(worker.task.is_finished());
}

#[test]
fn stop_is_independent_of_full_input_queue_and_cannot_be_undone_by_late_publish() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (worker, _incoming) = queued_worker(&runtime);
    for _ in 0..INPUT_ACTIONS {
        worker.send("pending").unwrap();
    }
    let original = worker.snapshot();
    let mut outcome = worker.stop().expect("a running session ends gracefully");
    assert!(
        worker.stop().is_none(),
        "a second stop keeps the first ending"
    );
    let stopped = worker.snapshot();
    assert_eq!(stopped.status, Status::Stopped);
    assert!(stopped.revision > original.revision);
    assert!(worker.send("late").is_err());
    let mut late = Model::new(TerminalSize::default());
    late.event(TerminalEvent::Connected);
    late.event(TerminalEvent::Stdout(b"obsolete output".to_vec()));
    worker.shared.publish(late.snapshot());
    assert!(Arc::ptr_eq(&stopped, &worker.snapshot()));
    // A running session ends gracefully first; the transport is dropped no later
    // than the grace period, even when the session never answers.
    runtime.block_on(tokio::task::yield_now());
    assert!(
        !worker.task.is_finished(),
        "the session gets its grace period"
    );
    runtime.block_on(async { tokio::time::sleep(END_GRACE + Duration::from_millis(700)).await });
    assert!(worker.task.is_finished());
    // Aborted before confirming: the outcome never arrives, which the shell
    // controller reads as an unconfirmed exit.
    assert!(runtime.block_on(outcome.changed()).is_err());
    assert_eq!(*outcome.borrow(), None);
    let shared = worker.shared.clone();
    drop(worker);
    assert_eq!(shared.snapshot().status, Status::Stopped);
}

#[test]
fn fresh_preflight_uses_the_correct_container_status_inventory() {
    let mut pod: Pod = serde_json::from_value(json!({
        "apiVersion":"v1", "kind":"Pod", "metadata":{"name":"pod","uid":"original"},
        "spec":{
            "containers":[{"name":"main","image":"fixture"}],
            "initContainers":[{"name":"init","image":"fixture"}],
            "ephemeralContainers":[{"name":"debug","image":"fixture"}]
        },
        "status":{
            "containerStatuses":[{"name":"main","image":"fixture","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{}}}],
            "initContainerStatuses":[{"name":"init","image":"fixture","imageID":"fixture","ready":false,"restartCount":0,"state":{"terminated":{"exitCode":0}}}],
            "ephemeralContainerStatuses":[{"name":"debug","image":"fixture","imageID":"fixture","ready":true,"restartCount":0,"state":{"running":{}}}]
        }
    })).unwrap();
    assert!(require_running(&pod, "main").is_ok());
    assert!(require_running(&pod, "debug").is_ok());
    assert!(
        require_running(&pod, "init")
            .unwrap_err()
            .contains("not running")
    );
    assert!(
        require_running(&pod, "missing")
            .unwrap_err()
            .contains("no longer belongs")
    );
    pod.status.as_mut().unwrap().container_statuses = None;
    assert!(
        require_running(&pod, "main")
            .unwrap_err()
            .contains("unavailable")
    );
    pod.status = None;
    assert!(
        require_running(&pod, "debug")
            .unwrap_err()
            .contains("unavailable")
    );
}

#[test]
fn a_line_stream_edits_locally_and_never_closes_stdin() {
    let mut line = LineInput::default();
    assert_eq!(line.input(b"hi"), (Vec::new(), b"hi".to_vec()));
    assert_eq!(line.input(b"\x1b[D"), (Vec::new(), Vec::new()));
    assert_eq!(
        line.input("é".as_bytes()),
        (Vec::new(), "é".as_bytes().to_vec())
    );
    // Backspace removes the whole character, continuation bytes included.
    assert_eq!(line.input(b"\x7f"), (Vec::new(), b"\x08 \x08".to_vec()));
    assert_eq!(line.input(b"\r"), (b"hi\n".to_vec(), b"\r\n".to_vec()));
    assert_eq!(line.input(b"x\x03"), (vec![3], b"x^C\r\n".to_vec()));
    assert_eq!(line.input(b"y\x04"), (b"y".to_vec(), b"y".to_vec()));
    assert_eq!(line.input(b"\x04"), (Vec::new(), Vec::new()));
}

#[test]
fn attach_output_and_endings_detach_without_inferring_failure() {
    let stream = Stream {
        attach: true,
        tty: false,
    };
    let mut model = Model::new(TerminalSize::new(20, 4)).with_stream(stream);
    model.event(TerminalEvent::Connected);
    assert_eq!(model.status.label(true), "Attached");
    model.event(TerminalEvent::Stdout(b"one\ntwo\r\nthree".to_vec()));
    let text = model_text(&model);
    assert!(text.starts_with("one\ntwo\nthree"), "{text:?}");
    model.event(TerminalEvent::End);
    assert_eq!(model.status, Status::Detached);
    assert_eq!(model.status.label(true), "Detached");

    let mut replaced = Model::new(TerminalSize::default()).with_stream(stream);
    replaced.event(TerminalEvent::Connected);
    replaced.event(TerminalEvent::Error(kithscope_kube::Error {
        kind: ErrorKind::Replaced,
        message: "The resource was deleted or replaced.".into(),
        retry_after: None,
    }));
    assert_eq!(replaced.status.text(), "Pod replaced");
}

#[test]
fn attach_requires_a_container_that_keeps_stdin_open() {
    let pod: Pod = serde_json::from_value(json!({"spec":{"containers":[
        {"name":"repl","stdin":true,"tty":true},{"name":"stream","stdin":true},{"name":"plain"}]}}))
    .unwrap();
    assert_eq!(require_stdin(&pod, "repl"), Ok(true));
    assert_eq!(require_stdin(&pod, "stream"), Ok(false));
    assert!(require_stdin(&pod, "plain").is_err());
    assert!(require_stdin(&pod, "missing").is_err());
}

#[test]
fn a_cut_character_is_only_its_incomplete_tail() {
    assert_eq!(cut_character(b"ab"), 0);
    assert_eq!(cut_character("é".as_bytes()), 0);
    assert_eq!(cut_character(&"é".as_bytes()[..1]), 1);
    assert_eq!(cut_character(&"中".as_bytes()[..2]), 2);
    assert_eq!(cut_character(&"🙂".as_bytes()[..3]), 3);
    assert_eq!(cut_character("x🙂".as_bytes()), 0);
    // Stray continuation bytes and invalid leads pass on to be replaced.
    assert_eq!(cut_character(&[0x80, 0x80]), 0);
    assert_eq!(cut_character(&[0xff]), 0);
}

#[test]
fn output_that_ends_mid_character_shows_a_replacement() {
    for end in [
        TerminalEvent::Exit {
            success: true,
            code: Some(0),
        },
        TerminalEvent::End,
    ] {
        let mut model = Model::new(TerminalSize::new(80, 24));
        model.event(TerminalEvent::Connected);
        model.event(TerminalEvent::Stdout(
            [b"done ".as_slice(), &"🙂".as_bytes()[..2]].concat(),
        ));
        assert!(
            !model_text(&model).contains('\u{fffd}'),
            "it waits for the rest"
        );
        model.event(end);
        assert!(
            model_text(&model).contains("done \u{fffd}"),
            "{}",
            model_text(&model)
        );
    }
}

#[test]
fn any_split_of_unicode_output_keeps_every_character() {
    let text = "中文 e\u{301} 🙂\r\nfixture $ ";
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut bad = Vec::new();
    // Every split into at most three reads. vte 0.15 dropped the space after
    // "é" when the read ended inside its accent and the emoji had begun.
    for a in 0..=n {
        for b in a..=n {
            let mut model = Model::new(TerminalSize::new(80, 24));
            model.event(TerminalEvent::Connected);
            for chunk in [&bytes[..a], &bytes[a..b], &bytes[b..]] {
                if !chunk.is_empty() {
                    model.event(TerminalEvent::Stdout(chunk.to_vec()));
                    let _ = model.snapshot();
                }
            }
            let line = model.snapshot().lines[0]
                .runs
                .iter()
                .map(|r| r.text.to_string())
                .collect::<Vec<_>>();
            if !model_text(&model).contains("中文 e\u{301} 🙂") {
                bad.push((a, b, line));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} of the splits lost text: {:?}",
        bad.len(),
        &bad[..bad.len().min(4)]
    );
}
