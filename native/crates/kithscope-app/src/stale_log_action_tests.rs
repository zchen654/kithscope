//! Actual NSH callback + State + Worker regression with a synthetic in-memory
//! Service. Registered under live.rs to seed its private state without a runtime,
//! API connection, kubeconfig read, UI polling timer, or native window.
use super::{Config, LogView, Request, Service, Shared, View};
use crate::test_wait::StateWait;
use crate::{
    worker::{self, Snapshot, Worker},
    workspace::State,
};
use kithscope_core::PodRow;
use kithscope_kube::{Kind, Stamp, Target};
use nsh_base::button;
use nsh_core::{Size, element::Root, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const EPOCH: u64 = 41;
const GENERATION: u64 = 7;

fn seeded_service(rows: Arc<Vec<PodRow>>) -> Service {
    let targets = rows
        .iter()
        .map(|pod| Target {
            stamp: Stamp {
                connection: "synthetic-pre-poll".into(),
                epoch: EPOCH,
                generation: GENERATION,
            },
            kind: Kind::Pods,
            namespace: pod.namespace.clone(),
            name: pod.name.clone(),
            uid: pod.uid.clone(),
        })
        .collect();
    let containers = rows
        .iter()
        .map(|pod| (pod.uid.clone(), vec![String::from("app")]))
        .collect::<BTreeMap<_, _>>();
    Service {
        runtime: super::synthetic_runtime_handle(),
        shared: Arc::new(Shared {
            active_connection: Mutex::new(None),
            authentication: Mutex::new(None),
            signed_in: Mutex::new(None),
            request: Mutex::new(Request {
                config: Some(Config {
                    // In-memory metadata only: thread=None means this path is never read.
                    path: PathBuf::from("/kithscope-synthetic-pre-poll/not-read.kubeconfig"),
                    context: String::from("synthetic-pre-poll"),
                    epoch: EPOCH,
                    trust: None,
                }),
                epoch: EPOCH,
                kind: Kind::Pods,
                namespaces: vec![String::from("payments")],
                generation: GENERATION,
                lists: 0,
                detail: None,
                detail_generation: 0,
                logs: Vec::new(),
                selected_log: None,
                log_generation: 0,
                log_serial: 0,
                quit: false,
            }),
            view: Mutex::new(Arc::new(View {
                revision: 1,
                epoch: EPOCH,
                generation: GENERATION,
                connected: true,
                context: String::from("synthetic-pre-poll"),
                endpoint: String::from("synthetic-no-transport"),
                rows: worker::share_rows(Arc::unwrap_or_clone(rows)),
                targets: Arc::new(targets),
                container_choices: Arc::new(containers),
                ..Default::default()
            })),
            log: Mutex::new(Vec::new()),
            log_view: Mutex::new(Vec::new()),
            export: Mutex::new(None),
            wake: tokio::sync::Notify::new(),
            presentation_wake: Arc::default(),
        }),
        thread: None,
    }
}

fn ready_snapshot(worker: &Worker) -> Arc<Snapshot> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(shown) = worker.snapshot()
            && shown.ready
            && shown.source_epoch == EPOCH
            && shown.page.len() == 2
        {
            return shown;
        }
        assert!(
            Instant::now() < deadline,
            "bounded synthetic Worker initialization"
        );
        // Only fixture bootstrap waits for the real worker. The stale action
        // below mutates and invokes State synchronously in one callback.
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn component_state(worker: Worker, service: Service, shown: Arc<Snapshot>) -> State {
    let cached = service.view();
    let history = crate::usage_history::Controller::new(service.edit_runtime());
    State {
        shell_open: signal(false),
        overview_open: signal(false),
        ports_keyboard: signal(false),
        generic_route: signal(false),
        edit: crate::editing::Controller::new(),
        developer_fixtures: true,
        connections: signal(crate::connections::Catalog::default()),
        connection_message: signal(String::new()),
        connect_intent: stored(0),
        cloud: crate::cloud_ui::Controller::new(),
        import: crate::import_ui::Controller::new(),
        identity: signal(Default::default()),
        auth_review: signal(None),
        auth_approvals: stored(Vec::new()),
        remembered_approvals: signal(vec![]),
        kubeconfigs: signal(Default::default()),
        sign_in: crate::sign_in::Controller::new(),
        terminal_notice: signal(None),
        connections_open: signal(false),
        owner: Owner::current(),
        export_busy: signal(false),
        export_status: signal(String::new()),
        export_write: stored(None),
        log_live: signal(false),
        log_origin_name: signal(String::new()),
        log_kind: signal(String::new()),
        log_session: signal(0),
        log_tabs: signal(Vec::new()),
        log_view: signal(Arc::new(LogView::default())),
        logs_expanded: signal(false),
        log_height: signal(250.),
        workspace_height: signal(800.),
        log_containers: signal(Vec::new()),
        log_container: signal(String::new()),
        log_previous: signal(false),
        log_search: signal(String::new()),
        log_search_ref: element_ref(),
        log_follow: signal(true),
        log_wrap: signal(true),
        kube_service: stored(service),
        kube_view: signal(cached),
        live_mode: signal(true),
        namespace_catalog: signal(Vec::new()),
        resource_kind: signal(Kind::Pods),
        service: stored(worker),
        snapshot: signal(shown),
        query_text: signal(String::new()),
        status_filter: signal(String::new()),
        spaces: signal(Vec::new()),
        attention: signal(false),
        details: signal(false),
        workspace_width: signal(900.),
        inspector_width: signal(410.),
        drag_width: stored(410.),
        logs_open: signal(false),
        live: signal(false),
        session: signal(String::new()),
        sort: signal(None),
        search_ref: element_ref(),
        table_ref: component_ref(),
        table_region_ref: element_ref(),
        table_shortcuts: computed(|| false),
        settings: signal(crate::appearance::Settings::default()),
        settings_warning: signal(String::new()),
        detail_tab: signal(0),
        session_target: signal(None),
        settings_page_ref: element_ref(),
        route_focus_pending: signal(0),
        settings_open: signal(false),
        detail_full: signal(false),
        history,
        clock: crate::clock::Clock::new(),
        list_shown: signal(true),
        list_events: signal(false),
    }
}

#[derive(Debug, PartialEq)]
struct SessionState {
    opened: bool,
    live: bool,
    title: String,
    target: Option<PodRow>,
    containers: Vec<String>,
    container: String,
    previous: bool,
    follow: bool,
    search: String,
    expanded: bool,
    wrap: bool,
    fixture_log_epoch: u64,
}
fn session_state(state: State) -> SessionState {
    SessionState {
        opened: state.logs_open.get(),
        live: state.log_live.get(),
        title: state.session.get(),
        target: state.session_target.get(),
        containers: state.log_containers.get(),
        container: state.log_container.get(),
        previous: state.log_previous.get(),
        follow: state.log_follow.get(),
        search: state.log_search.get(),
        expanded: state.logs_expanded.get(),
        wrap: state.log_wrap.get(),
        fixture_log_epoch: state.service.with(|worker| worker.log_epoch()),
    }
}
fn queued_log(service: &Service) -> (u64, Option<(String, String, bool)>) {
    let request = service.shared.request.lock().unwrap();
    (
        request.log_generation,
        request.log().map(|(target, container, previous)| {
            (target.uid.clone(), container.clone(), *previous)
        }),
    )
}

#[component]
fn StaleActionHarness() -> impl IntoElement {
    let mut pods = kithscope_core::fixtures(2, 1, worker::now());
    pods[0].uid = String::from("original-session-uid");
    pods[0].name = String::from("original-session-pod");
    pods[1].uid = String::from("stale-action-uid");
    pods[1].name = String::from("stale-action-pod");
    let original = pods[0].clone();
    let attempted = pods[1].clone();
    let rows = Arc::new(pods.clone());
    let worker = Worker::with_rows(pods);
    worker.replace_rows(EPOCH, rows.clone(), Default::default());
    let shown = ready_snapshot(&worker);
    let state = component_state(worker, seeded_service(rows), shown);
    let result = signal(String::from("Ready without UI polling"));
    view()
        .w_full()
        .h_full()
        .child(
            button()
                .accessibility_label("Open valid original session")
                .on_press(move || {
                    // Restore the displayed query after the first rejection. The
                    // cached snapshot stays mounted; no polling hook is involved.
                    let query = state.snapshot.with(|s| s.query.clone());
                    state
                        .service
                        .with(|s| s.change(|request| request.query = query));
                    state.open_logs(original.clone());
                    assert!(state.logs_open.get());
                    assert!(state.log_live.get());
                    assert_eq!(
                        state
                            .session_target
                            .with(|p| p.as_ref().map(|p| p.uid.clone())),
                        Some(String::from("original-session-uid"))
                    );
                    assert_eq!(
                        state
                            .kube_service
                            .with(|service| queued_log(service))
                            .1
                            .unwrap()
                            .0,
                        "original-session-uid"
                    );
                    state.log_search.set(String::from("retained search"));
                    state.log_follow.set(false);
                    result.set(String::from("Valid current action opened original session"));
                })
                .child(text("Open valid original session")),
        )
        .child(
            button()
                .accessibility_label("Deliver stale query action")
                .on_press(move || {
                    let old_snapshot = state.snapshot.get();
                    let old_view = state.kube_view.get();
                    // The service remains valid for this UID: only the local
                    // worker query becomes obsolete before the cached UI can poll.
                    assert!(state.kube_service.with(|service| {
                        service
                            .view()
                            .targets
                            .iter()
                            .any(|target| target.uid == attempted.uid)
                    }));
                    let before = session_state(state);
                    let before_queue = state.kube_service.with(|service| queued_log(service));
                    state
                        .query_text
                        .set(String::from("does-not-match-either-pod"));
                    state.service.with(|s| {
                        s.change(|request| {
                            request.query.text = String::from("does-not-match-either-pod");
                        })
                    });
                    assert!(
                        !state
                            .service
                            .with(|s| s.allows_target(&old_snapshot, &attempted.uid))
                    );
                    let displayed_index = old_snapshot
                        .page
                        .iter()
                        .position(|p| p.uid == attempted.uid)
                        .unwrap();
                    assert!(!state.service.with(|s| {
                        s.select_row(old_snapshot.start + displayed_index, &old_snapshot)
                    }));
                    state.open_logs(attempted.clone());
                    assert!(Arc::ptr_eq(&old_snapshot, &state.snapshot.get()));
                    assert!(Arc::ptr_eq(&old_view, &state.kube_view.get()));
                    assert_eq!(session_state(state), before);
                    assert_eq!(
                        state.kube_service.with(|service| queued_log(service)),
                        before_queue,
                        "rejection must not enqueue, replace or cancel a service log request"
                    );
                    result.set(format!(
                        "Rejected stale query; original open={}",
                        before.opened
                    ));
                })
                .child(text("Deliver stale query action")),
        )
        .child(text(move || result.get()))
        .child(text(move || {
            format!(
                "Logs open={} session={}",
                state.logs_open.get(),
                state.session.get()
            )
        }))
}

#[test]
fn local_query_change_rejects_cached_live_log_action_before_ui_poll() {
    let mut app = Headless::start(EngineConfig {
        viewport: Size::new(px(900.), px(500.)),
        ..EngineConfig::new(Root::of::<StaleActionHarness>())
    })
    .unwrap();
    app.first_render().unwrap();
    app.wait_state("text:Ready without UI polling").unwrap();
    app.press("label:Deliver stale query action").unwrap();
    app.wait_state("text:Rejected stale query; original open=false")
        .unwrap();
    app.press("label:Open valid original session").unwrap();
    app.wait_state("text:Valid current action opened original session")
        .unwrap();
    app.press("label:Deliver stale query action").unwrap();
    app.wait_state("text:Rejected stale query; original open=true")
        .unwrap();
    assert!(app.shows("Logs open=true session=original-session-pod"));
}

#[component]
fn ConnectIntentHarness() -> impl IntoElement {
    let pods = kithscope_core::fixtures(2, 1, worker::now());
    let rows = Arc::new(pods.clone());
    let worker = Worker::with_rows(pods);
    worker.replace_rows(EPOCH, rows.clone(), Default::default());
    let shown = ready_snapshot(&worker);
    let state = component_state(worker, seeded_service(rows), shown);
    view().w_full().h_full().child(
        button()
            .accessibility_label("Complete inspections out of order")
            .on_press(move || {
                use crate::connections::{Entry, cancel_connect, disconnect, finish_inspection};
                let production = Entry {
                    context: "production".into(),
                    ..Default::default()
                };
                let stale = cancel_connect(state);
                let latest = cancel_connect(state);
                finish_inspection(
                    state,
                    latest,
                    Entry {
                        context: "staging".into(),
                        ..Default::default()
                    },
                    Ok((None, None)),
                );
                finish_inspection(state, stale, production.clone(), Ok((None, None)));
                assert_eq!(
                    state
                        .kube_service
                        .with(|s| s.connection_config().unwrap().context),
                    "staging"
                );
                disconnect(state);
                finish_inspection(state, latest, production, Ok((None, None)));
                assert!(state.kube_service.with(|s| s.connection_config().is_none()));
            })
            .child(text("Complete inspections out of order")),
    )
}

#[test]
fn replaced_and_disconnected_connect_intents_reject_late_inspections() {
    let mut app = Headless::start(EngineConfig {
        viewport: Size::new(px(900.), px(500.)),
        ..EngineConfig::new(Root::of::<ConnectIntentHarness>())
    })
    .unwrap();
    app.first_render().unwrap();
    app.press("label:Complete inspections out of order")
        .unwrap();
}
