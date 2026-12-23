#[cfg(test)]
mod test_wait {
    //! Headless UI tests wait on screen state. NSH's default guard for a state
    //! wait is 5 s, which is shorter than a loaded machine needs to deliver a
    //! worker, fixture-server or QuickJS result (the suite runs these in
    //! parallel). `wait_state` keeps the same selector and returns as soon as
    //! the state appears; only the hang guard is longer. It adds no delay.
    use std::time::Duration;
    pub(crate) const STATE_GUARD: Duration = Duration::from_secs(30);
    pub(crate) trait StateWait {
        fn wait_state(&mut self, selector: &str) -> Result<(), String>;
    }
    impl StateWait for nsh_testing::Headless {
        fn wait_state(&mut self, selector: &str) -> Result<(), String> {
            self.wait_for_within(selector, STATE_GUARD)
        }
    }
}
mod adversarial;
mod appearance;
mod bench;
mod clock;
mod cloud_ui;
mod cluster_flavour;
mod connections;
mod connections_ui;
mod custom_palette;
mod demo;
mod desktop;
mod detail_model;
mod editing;
mod exec_approvals;
mod forwards;
mod gitops_overview;
mod helm_repositories;
mod helm_ui;
mod hydration;
mod import_ui;
mod input_focus;
mod inspection;
#[cfg(test)]
mod layout_tests;
mod live;
#[cfg(test)]
mod live_lists_tests;
mod log_export;
mod log_reader;
#[cfg(target_os = "macos")]
mod log_rotor;
mod log_toolbar;
mod namespace;
mod node_usage;
mod overview_metrics;
mod perf_logger;
mod pod_shell;
mod pod_shell_worker;
mod presentation;
mod probe;
mod recent;
mod resource_actions;
mod resource_cell;
mod resource_cell_compact;
#[cfg(test)]
mod resource_cell_compact_tests;
mod resource_drain;
mod resource_header;
mod resource_operations;
mod resource_overview;
mod resource_pages;
mod resource_workflow;
#[cfg(test)]
mod resource_workflow_tests;
mod resource_workflow_ui;
mod settings;
mod sign_in;
mod surface_motion;
#[cfg(test)]
mod tab_strip_tests;
mod table_sort;
mod tabs;
mod templates;
mod terminal;
pub mod tsx;
mod typography;
mod usage_history;
mod worker;
#[cfg(test)]
mod worker_fixture_tests;
mod workload_logs;
mod workspace;
mod workspace_sidebar;

#[cfg(test)]
mod resource_cell_tests;
use nsh_base::{DataTableSort, HandleEdge, resize_handle};
use nsh_core::prelude::*;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use worker::{FixtureLoad, Snapshot, Worker};

fn bounded_inspector_width(requested: f32, workspace: f32) -> f32 {
    inspector_width(requested, workspace, 320.)
}
fn inspector_width(requested: f32, workspace: f32, minimum: f32) -> f32 {
    let maximum = (workspace * 0.55).max(0.0);
    requested.clamp(minimum.min(maximum), maximum)
}
fn fixture_workload(value: &str) -> (bool, bool) {
    match value {
        "updates" => (true, false),
        "logs" => (false, true),
        "combined" => (true, true),
        _ => (false, false),
    }
}

fn details_resize(
    width: Signal<f32>,
    workspace: Signal<f32>,
    drag: Stored<f32>,
    minimum: f32,
) -> impl IntoElement {
    let focused = signal(false);
    let handle = element_ref();
    effect(move || {
        if focused.get() {
            for (key, delta) in [
                ("left", 10.0_f32),
                ("right", -10.0_f32),
                ("home", f32::NEG_INFINITY),
                ("end", f32::INFINITY),
            ] {
                on_key_with(
                    key,
                    KeyOptions {
                        when: nsh_core::keymap::When::NotEditing,
                        repeat: true,
                        ..Default::default()
                    },
                    move |_| {
                        let requested = match key {
                            "home" => 0.0,
                            "end" => workspace.get(),
                            _ => width.get() + delta,
                        };
                        width.set(inspector_width(requested, workspace.get(), minimum));
                    },
                );
            }
        }
    });
    view()
        .absolute()
        .left(px(0.))
        .top(px(0.))
        .bottom(px(0.))
        .w(px(9.))
        .element_ref(&handle)
        .focusable(true)
        .role(AccessibilityRole::Adjustable)
        .label("Resize details with keyboard")
        .hint("Left widens, Right narrows, Home minimizes, End maximizes")
        .on_focus(move || focused.set(true))
        .on_blur(move || focused.set(false))
        .on_press(move || handle.focus())
        .child(
            resize_handle()
                .edge(HandleEdge::Leading)
                .accessibility_label(move || {
                    Some(
                        format!(
                            "Resize details, {:.0} points",
                            inspector_width(width.get(), workspace.get(), minimum)
                        )
                        .into(),
                    )
                })
                .on_drag_start(move || {
                    handle.focus();
                    drag.replace(inspector_width(width.get(), workspace.get(), minimum));
                })
                .on_drag_move(move |offset: &Points| {
                    width.set(inspector_width(
                        drag.get() - offset.0,
                        workspace.get(),
                        minimum,
                    ))
                }),
        )
}

/// The shared Rust workspace the TSX app embeds (`tsx::WorkspaceContent`),
/// mounted alone for geometry and service tests: no TSX chrome, no old shell.
#[cfg(test)]
pub(crate) fn embedded_workspace(demo_mode: bool) -> impl IntoElement {
    let c = create_state(demo_mode, true);
    // The services `tsx::Workspace` provides around the embedded layout.
    provide_context(pod_shell::Controller::new());
    provide_context(forwards::Controller::new());
    provide_context(resource_operations::Controller::new());
    provide_context(resource_workflow::Controller::new(
        c.kube_service.with(|s| s.edit_runtime()),
        c.clock,
    ));
    provide_context(resource_pages::Controller::new());
    provide_context(resource_actions::PageRequest(signal(None)));
    provide_context(resource_actions::RelatedRequest(signal(None)));
    workspace::layout(c)
}
fn create_state(demo_mode: bool, developer_fixtures: bool) -> workspace::State {
    desktop::configure_window();
    if std::env::args().any(|s| s == "--smoke") {
        set_timeout(Duration::from_secs(2), nsh_core::element::desktop::quit);
    }
    let loaded = appearance::load();
    let settings = signal(loaded.settings);
    provide_context(settings);
    let color_scheme = computed(move || settings.get().appearance);
    effect(move || nsh_core::element::set_color_scheme(color_scheme.get().native()));
    let palette_choice = computed(move || {
        let s = settings.get();
        (
            s.preset(false),
            s.preset(true),
            s.light_colors,
            s.dark_colors,
        )
    });
    let palette = computed(move || {
        let (light_preset, dark_preset, light, dark) = palette_choice.get();
        std::sync::Arc::new(custom_palette::resolve_modes(
            light_preset,
            dark_preset,
            light,
            dark,
        ))
    });
    provide_context(appearance::Palette(palette));
    effect(move || nsh_core::element::set_tokens((*palette.get()).clone()));
    let settings_warning = signal(loaded.warning.unwrap_or_default());
    let count = std::env::var("KITHSCOPE_FIXTURE_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000usize)
        .min(50_000);
    let namespace_count = std::env::var("KITHSCOPE_FIXTURE_NAMESPACES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(500)
        .clamp(1, 2000);
    let load = FixtureLoad::parse(&std::env::var("KITHSCOPE_FIXTURE_PROFILE").unwrap_or_default());
    eprintln!(
        "KITHSCOPE fixture_rows={} fixture_namespaces={} profile={}",
        if !developer_fixtures {
            0
        } else if demo_mode {
            13
        } else {
            count
        },
        if !developer_fixtures {
            0
        } else if demo_mode {
            1
        } else {
            namespace_count
        },
        load.name()
    );
    let service = stored(if !developer_fixtures {
        Worker::with_rows(vec![])
    } else if demo_mode {
        Worker::with_rows(demo::pods(worker::now()))
    } else if load != FixtureLoad::Standard {
        Worker::with_load(count, namespace_count, load)
    } else if namespace_count == 500 {
        Worker::new(count)
    } else {
        Worker::with_namespaces(count, namespace_count)
    });
    let mut workload_name = std::env::var("KITHSCOPE_FIXTURE_WORKLOAD").unwrap_or_default();
    if workload_name.is_empty() || workload_name == "idle" {
        if load == FixtureLoad::Stress {
            workload_name = "updates".into();
        } else if matches!(load, FixtureLoad::Burst | FixtureLoad::Oversized) {
            workload_name = "logs".into();
        }
    }
    let (updates, logs) = fixture_workload(&workload_name);
    let (initial_updates, initial_logs) = (
        updates || load == FixtureLoad::Stress,
        logs || matches!(load, FixtureLoad::Burst | FixtureLoad::Oversized),
    );
    workload_name = match (initial_updates, initial_logs) {
        (true, true) => "combined".into(),
        (true, false) => "updates".into(),
        (false, true) => "logs".into(),
        (false, false) => workload_name,
    };
    if initial_updates || initial_logs {
        service.with(|s| {
            s.change(|r| {
                r.live = initial_updates;
                r.logs = initial_logs;
            })
        });
    }
    let snapshot = signal(Arc::new(Snapshot::default()));
    let kube_service = stored(live::Service::new());
    let kube_view = signal(Arc::new(live::View::default()));
    let live_mode = signal(false);
    let log_live = signal(false);
    let log_request = signal(None::<kithscope_core::PodRow>);
    let log_view = signal(Arc::new(live::LogView::default()));
    let logs_open = signal(initial_logs);
    let session = signal(if initial_logs {
        "fixture workload · four streams".to_owned()
    } else {
        String::new()
    });
    let logs_expanded = signal(false);
    let log_height = signal(250.0_f32);
    let workspace_height = signal(800.0_f32);
    let log_containers = signal(Vec::<String>::new());
    let log_container = signal(String::new());
    let log_previous = signal(false);
    let log_search = signal(String::new());
    let log_search_ref = element_ref();
    let log_follow = signal(true);
    let log_wrap = signal(!settings.get().unwrapped_logs);
    let resource_kind = signal(kithscope_kube::Kind::Pods);
    let namespace_catalog = signal(if developer_fixtures {
        kithscope_core::namespaces(2000)
    } else {
        vec![]
    });
    provide_context(namespace::Catalog(namespace_catalog));
    let kube_revision = stored(0u64);
    let kube_rows = stored(worker::SharedRows::default());
    // Publish rows, namespaces and the connection together on the UI owner.
    let apply_live_snapshot = move || {
        if log_live.get() {
            log_view.set(kube_service.with(|s| s.log_view()));
        }
        if live_mode.get() {
            let next = kube_service.with(|s| s.view());
            if next.revision != kube_revision.get()
                || next.epoch != kube_view.with(|v| v.epoch)
                || next.generation != kube_view.with(|v| v.generation)
            {
                kube_revision.replace(next.revision);
                if !Arc::ptr_eq(&next.rows, &kube_rows.get()) {
                    service.with(|s| {
                        s.replace_shared_rows(
                            next.epoch,
                            next.rows.clone(),
                            worker::RowFacts {
                                live: true,
                                readiness: next.readiness.clone(),
                                replicas: next.deployment_replicas.clone(),
                            },
                        )
                    });
                    kube_rows.replace(next.rows.clone());
                }
                namespace_catalog.set(next.namespaces.clone());
                kube_view.set(next);
            }
        }
    };
    let query_text = signal(String::new());
    let status_filter = signal(String::new());
    let search_ref = element_ref();
    let table_ref = component_ref::<nsh_base::DataTable>();
    let table_region_ref = element_ref();
    let table_has_focus = signal(false);
    table_region_ref.on_focus_in(move || {
        table_has_focus.set(true);
        if let Some(table) = table_ref.api::<nsh_base::DataTableApi>() {
            table.focus();
        }
    });
    table_region_ref.on_focus_out(move || {
        table_has_focus.set(false);
        if let Some(table) = table_ref.api::<nsh_base::DataTableApi>() {
            table.blur();
        }
    });
    let spaces = signal(if demo_mode {
        vec![SharedString::from("payments")]
    } else {
        Vec::<SharedString>::new()
    });
    if demo_mode {
        service.with(|s| s.change(|r| r.query.namespaces = vec!["payments".into()]));
    }
    let edit = editing::Controller::new();
    let overview_open = signal(false);
    let ports_keyboard = signal(false);
    let generic_route = signal(false);
    let connections_open = signal(!developer_fixtures);
    let settings_open = signal(false);
    let detail_full = signal(false);
    let settings_page_ref = element_ref();
    let route_focus_pending = signal(0u8);
    on_key_with(
        "mod+,",
        KeyOptions {
            when: nsh_core::keymap::When::Auto,
            repeat: false,
            ..Default::default()
        },
        move |_| {
            if edit.open.get() && !edit.dismiss() {
                return;
            }
            // Retain the library underneath Settings, including for ⌘,.
            settings_open.set(true);
            if let Some(table) = table_ref.api::<nsh_base::DataTableApi>() {
                table.blur();
            }
        },
    );
    // Request focus on route changes; the mounted route consumes it after layout.
    effect(move || {
        route_focus_pending.set(if settings_open.get() {
            1
        } else if detail_full.get() && !generic_route.get() {
            2
        } else {
            0
        });
    });
    effect(move || {
        if generic_route.get() {
            if let Some(table) = table_ref.api::<nsh_base::DataTableApi>() {
                table.blur();
            }
            table_region_ref.blur();
        }
    });
    let attention = signal(false);
    let details = signal(false);
    let workspace_width = signal(1226.0_f32);
    let inspector_width = signal(440.0_f32);
    let drag_width = stored(410.0_f32);
    let selected_pod = computed(move || snapshot.with(|s| s.selected.clone()));
    let detail_tab = signal(0u8);
    effect(move || {
        if detail_full.get() && selected_pod.get().is_none() {
            detail_full.set(false);
            details.set(false);
        }
    });
    let session_target = signal(None::<kithscope_core::PodRow>);
    // What the inspector reads: the selected resource's target, by UID. Row
    // updates (metrics every 15 s, watch events) leave it equal, so they never
    // start another resource's read or blank what the user is reading; the
    // worker reads the same target again, in place, when its row's
    // resourceVersion changes (`live::DetailFollow`).
    let inspected = computed(move || {
        let uid = snapshot.with(|s| s.selected.as_ref().map(|p| p.uid.clone()))?;
        kube_view.with(|v| v.targets.iter().find(|t| t.uid == uid).cloned())
    });
    effect(move || {
        if live_mode.get() {
            let target = inspected.get();
            if let Some(t) = &target {
                crate::recent::record(
                    &kube_view.get_untracked().context,
                    &crate::recent::legacy_type(t.kind),
                    Some(&t.namespace),
                    &t.name,
                    &t.uid,
                );
            }
            kube_service.with(|s| s.inspect(target));
        }
    });
    let shell_open = signal(false);
    on_key_with(
        "escape",
        KeyOptions {
            when: nsh_core::keymap::When::NotEditing,
            repeat: false,
            ..Default::default()
        },
        move |_| {
            // Dismiss the topmost page before touching a covered session.
            if settings_open.get() {
                settings_open.set(false);
                if !connections_open.get() && !detail_full.get() && !generic_route.get() {
                    table_region_ref.focus();
                }
                return;
            }
            if connections_open.get() {
                if live_mode.get() || developer_fixtures {
                    connections_open.set(false);
                }
                return;
            }
            if shell_open.get() || generic_route.get() {
                return;
            }
            if edit.open.get() {
                if edit.dismiss() {
                    table_region_ref.focus();
                }
                return;
            }
            if logs_expanded.get() {
                logs_expanded.set(false);
                return;
            }
            if detail_full.get() {
                detail_full.set(false);
                if detail_tab.get() > 2 {
                    detail_tab.set(0);
                }
                details.set(true);
            } else {
                details.set(false);
            }
            table_region_ref.focus();
            if let Some(table) = table_ref.api::<nsh_base::DataTableApi>() {
                table.focus();
            }
        },
    );
    for key in ["mod+k", "mod+f"] {
        on_key_with(
            key,
            KeyOptions {
                when: nsh_core::keymap::When::Auto,
                repeat: false,
                ..Default::default()
            },
            move |_| {
                if connections_open.get() || generic_route.get() || shell_open.get() {
                    return;
                }
                if edit.open.get() {
                    if key == "mod+f" {
                        edit.find();
                    }
                    return;
                }
                connections_open.set(false);
                settings_open.set(false);
                detail_full.set(false);
                if key == "mod+f" && logs_open.get() && !session.get().is_empty() {
                    log_search_ref.focus();
                } else {
                    search_ref.focus();
                }
            },
        );
    }
    effect(move || {
        if table_has_focus.get()
            && !generic_route.get()
            && !overview_open.get()
            && !settings_open.get()
            && !connections_open.get()
            && !edit.open.get()
            && !detail_full.get()
            && !ports_keyboard.get()
        {
            on_key_with(
                "enter",
                KeyOptions {
                    when: nsh_core::keymap::When::NotEditing,
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    if let Some(pod) = selected_pod.get()
                        && service.with(|s| s.allows_target(&snapshot.get(), &pod.uid))
                    {
                        details.set(true);
                    }
                },
            );
        }
    });
    let live = signal(initial_updates);
    let sort = signal(None::<DataTableSort>);
    effect(move || {
        if table_has_focus.get()
            && !generic_route.get()
            && !overview_open.get()
            && !settings_open.get()
            && !connections_open.get()
            && !edit.open.get()
            && !detail_full.get()
        {
            for (key, tab) in [("e", 1u8), ("y", 2), ("l", 3)] {
                on_key_with(
                    key,
                    KeyOptions {
                        when: nsh_core::keymap::When::NotEditing,
                        repeat: false,
                        ..Default::default()
                    },
                    move |_| {
                        if let Some(pod) = selected_pod.get()
                            && service.with(|s| s.allows_target(&snapshot.get(), &pod.uid))
                        {
                            if tab == 3 {
                                log_request.set(Some(pod));
                            } else {
                                detail_tab.set(tab);
                                details.set(true);
                            }
                        }
                    },
                );
            }
        }
    });
    let start = Instant::now();
    let first = stored(false);
    let diagnostic_tick = stored(Instant::now());
    let diagnostic_phase = stored(load.phase(0));
    let diagnostic_period = if load == FixtureLoad::Standard {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(1)
    };
    if initial_updates || initial_logs {
        eprintln!("KITHSCOPE workload={workload_name}");
    }
    let diagnostic_name = stored(workload_name);
    let mut publications = service.with(|worker| worker.publications());
    spawn(async move {
        loop {
            if let Some(next) = service.with(|s| s.snapshot())
                && next.revision != snapshot.with(|s| s.revision)
            {
                if (initial_updates || initial_logs)
                    && (diagnostic_tick.with(|t| t.elapsed() >= diagnostic_period)
                        || diagnostic_phase.get() != load.phase(next.fixture_ticks))
                {
                    eprintln!(
                        "KITHSCOPE workload={} elapsed_ms={} log_lines={} log_bytes={} log_evicted={} updated_rows={} revision={} skipped_fixture_ticks={} profile={} phase={} fixture_ticks={} stream0_lines={} stream1_lines={} stream2_lines={} stream3_lines={} burst_extra_lines={} log_truncated={} oversized_fixture_lines={}",
                        diagnostic_name.get(),
                        start.elapsed().as_millis(),
                        next.log_lines,
                        next.log_bytes,
                        next.log_evicted,
                        next.updated_rows,
                        next.revision,
                        next.skipped_fixture_ticks,
                        load.name(),
                        load.phase(next.fixture_ticks),
                        next.fixture_ticks,
                        next.generated_lines[0],
                        next.generated_lines[1],
                        next.generated_lines[2],
                        next.generated_lines[3],
                        next.burst_extra_lines,
                        next.log_truncated,
                        next.oversized_fixture_lines
                    );
                    diagnostic_tick.replace(Instant::now());
                    diagnostic_phase.replace(load.phase(next.fixture_ticks));
                }
                snapshot.set(next);
                first.with(|done| {
                    if !*done {
                        eprintln!(
                            "KITHSCOPE first_snapshot_ms={:.3}",
                            start.elapsed().as_secs_f64() * 1000.
                        );
                        *done = true;
                    }
                });
            }
            if publications.changed().await.is_err() {
                break;
            }
        }
    });
    let catalog = connections::Catalog::load();
    let connection_message = signal(catalog.warning.clone());
    let state = workspace::State {
        shell_open,
        overview_open,
        ports_keyboard,
        generic_route,
        edit,
        developer_fixtures,
        connections: signal(catalog),
        connection_message,
        connect_intent: stored(0),
        cloud: crate::cloud_ui::Controller::new(),
        import: crate::import_ui::Controller::new(),
        identity: signal(Default::default()),
        auth_review: signal(None),
        auth_approvals: stored(Vec::new()),
        remembered_approvals: signal(vec![]),
        kubeconfigs: signal(Default::default()),
        sign_in: sign_in::Controller::new(),
        terminal_notice: signal(None),
        connections_open,
        owner: Owner::current(),
        export_busy: signal(false),
        export_status: signal(String::new()),
        export_write: stored(None),
        log_live,
        log_origin_name: signal(String::new()),
        log_kind: signal(String::new()),
        log_session: signal(0),
        log_tabs: signal(Vec::new()),
        log_view,
        logs_expanded,
        log_height,
        workspace_height,
        log_containers,
        log_container,
        log_previous,
        log_search,
        log_search_ref,
        log_follow,
        log_wrap,
        kube_service,
        kube_view,
        live_mode,
        resource_kind,
        namespace_catalog,
        service,
        snapshot,
        query_text,
        status_filter,
        spaces,
        attention,
        details,
        workspace_width,
        inspector_width,
        drag_width,
        logs_open,
        live,
        session,
        sort,
        search_ref,
        table_ref,
        table_region_ref,
        settings,
        settings_warning,
        detail_tab,
        session_target,
        settings_open,
        detail_full,
        settings_page_ref,
        route_focus_pending,
        history: usage_history::Controller::new(kube_service.with(|s| s.edit_runtime())),
        clock: clock::Clock::new(),
        // The TSX workspace follows its active tab; alone, the list is shown.
        list_shown: signal(true),
        list_events: signal(false),
    };
    #[cfg(test)]
    provide_context(state);
    effect(move || {
        if let Some(pod) = log_request.get() {
            log_request.set(None);
            state.open_logs(pod);
        }
    });
    // The effect owns one task; switching routes cancels that task before
    // starting its replacement. Session controls keep their original interval.
    let period = Duration::from_millis(25);
    effect(move || {
        if !state.list_events.get() {
            set_interval(period, apply_live_snapshot);
            return;
        }
        let wake = kube_service.with(|s| s.presentation_wake());
        let owner = Owner::current();
        spawn(async move {
            let mut next = nsh_core::time::now() + period;
            loop {
                timer_until(next).await;
                owner.run(apply_live_snapshot);
                next = nsh_core::time::now() + period;
                wake.notified().await;
            }
        });
    });
    state
}

pub(crate) const APP_ID: &str = "local.kithscope.tsx-workspace";

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args.iter().any(|s| s == "--oversized-log-probe") {
        adversarial::run();
        return Ok(());
    }
    if args.iter().any(|s| s == "--benchmark") {
        bench::run();
        return Ok(());
    }
    if args.iter().any(|s| s == "--hydration-probe") {
        return tokio::runtime::Runtime::new()?.block_on(hydration::run());
    }
    if args.iter().any(|s| s == "--client-probe") {
        return tokio::runtime::Runtime::new()?.block_on(probe::client_probe());
    }
    if args.iter().any(|s| s == "--trace") {
        perf_logger::install()?;
    }
    #[cfg(unix)]
    std::thread::Builder::new()
        .name("helm-workspace-cleanup".into())
        .spawn(|| {
            if kithscope_kube::ecosystem::helm::reclaim_abandoned_workspaces().is_err() {
                eprintln!("Could not clean up abandoned private Helm workspaces.");
            }
        })?;
    desktop::run(args.iter().any(|s| s == "--trace"))
}

#[cfg(test)]
mod ui_tests;

#[cfg(test)]
mod test_window;

#[cfg(test)]
mod cleanup_tests;

#[cfg(test)]
mod owned_cluster_tests;

#[cfg(test)]
mod owned_session_tests;

#[cfg(test)]
mod real_readonly_tests;

#[cfg(test)]
mod rate_limit_tests;

#[cfg(test)]
mod pagination_tests;
