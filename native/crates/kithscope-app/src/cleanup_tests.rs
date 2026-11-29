//! Long-running actual-component cleanup check; not native allocator/FD evidence.
use crate::test_wait::StateWait;
use nsh_core::{MountItem, NodeId, Size, element::Root, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use serde_json::json;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Views {
    retained: HashSet<NodeId>,
    created: u64,
    deleted: u64,
    peak: usize,
}
#[nsh_core::element::component]
fn CleanupApp() -> impl nsh_core::element::IntoElement {
    super::embedded_workspace(false)
}

fn start() -> (Headless, Arc<Mutex<Views>>) {
    let config = EngineConfig {
        viewport: Size::new(px(1440.0), px(900.0)),
        environment: nsh_core::platform::Environment {
            os: nsh_core::platform::Os::MacOs,
            ..Default::default()
        },
        ..EngineConfig::new(Root::of::<CleanupApp>())
    };
    let mut app = Headless::start(config).expect("start actual App");
    let views = Arc::new(Mutex::new(Views::default()));
    let observed = views.clone();
    app.observe(move |_, batch| {
        let mut v = observed.lock().unwrap();
        for item in &batch.items {
            match item {
                MountItem::Create { id, .. } => {
                    assert!(v.retained.insert(*id), "duplicate retained view");
                    v.created += 1;
                    v.peak = v.peak.max(v.retained.len());
                }
                MountItem::Delete { id } => {
                    assert!(v.retained.remove(id), "delete without observed create");
                    v.deleted += 1;
                }
                _ => {}
            }
        }
        v.peak = v.peak.max(v.retained.len());
    });
    app.first_render().unwrap();
    app.wait_state("text:10000").unwrap();
    app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
    (app, views)
}
fn toggle_payments(app: &mut Headless, selected: bool) {
    // Clearing an empty, already-focused input emits neither Focus nor ChangeText.
    // Open through the actual affordance; synchronize on UI states, never delays.
    app.press("label:Show namespace suggestions").unwrap();
    app.wait_state("label:Namespace suggestions").unwrap();
    app.clear("label:Namespaces").unwrap();
    if selected {
        app.type_text("label:Namespaces", "payments").unwrap();
        app.wait_state("label:payments").unwrap();
        app.press("label:payments").unwrap();
    } else {
        app.wait_state("label:All namespaces").unwrap();
        app.press("label:All namespaces").unwrap();
    }
    app.wait_state(if selected {
        "text:20"
    } else {
        "text:checkout-api-000002-a7f9c"
    })
    .unwrap();
    app.press_key("escape").unwrap();
}
fn open_close_logs(app: &mut Headless) {
    app.press("All").unwrap();
    app.press_key("mod+k").unwrap();
    app.press_key("tab").unwrap();
    app.press_key("escape").unwrap();
    app.press_key("down").unwrap();
    app.wait_state("label:Pod details")
        .expect("Down selected a row before Home");
    app.press_key("home").unwrap();
    app.wait_state("label:Pod details").unwrap();
    app.press("Open sample logs").unwrap();
    app.wait_state("text:Logs · payments / checkout-api-000000-a7f9c")
        .unwrap();
    app.press("Close logs").unwrap();
    app.wait_for_gone(
        "text:Logs · payments / checkout-api-000000-a7f9c",
        Duration::from_secs(2),
    )
    .unwrap();
    app.press("Close").unwrap();
    app.wait_for_gone("label:Pod details", Duration::from_secs(2))
        .unwrap();
}
fn hash_file(path: &std::path::Path) -> serde_json::Value {
    match std::process::Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()
    {
        Ok(out) if out.status.success() => {
            json!({"path":path,"sha256":String::from_utf8_lossy(&out.stdout).split_whitespace().next()})
        }
        Ok(out) => json!({"path":path,"error":String::from_utf8_lossy(&out.stderr)}),
        Err(error) => json!({"path":path,"error":error.to_string()}),
    }
}
#[test]
#[ignore = "500 actual namespace toggles and100 log-pane cycles; run explicitly for cleanup evidence"]
fn repeated_scope_and_log_cleanup() {
    let started = Instant::now();
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let tested_input = json!({
        "test_executable":std::env::current_exe().ok().map(|p|hash_file(&p)),
        "source_files_at_start":[hash_file(&manifest.join("src/main.rs")),hash_file(&manifest.join("src/worker.rs")),hash_file(&manifest.join("src/cleanup_tests.rs")),hash_file(&manifest.join("../../Cargo.lock"))],
        "source_note":"Source hashes observed at test start; the compiled test executable identifies the executed input. Concurrent edits after compilation are not implicitly covered."
    });
    let (mut app, views) = start();
    // Exercise both scopes and the dock before capturing the retained-view baseline.
    toggle_payments(&mut app, true);
    toggle_payments(&mut app, false);
    open_close_logs(&mut app);
    app.wait(Duration::from_millis(150)).unwrap();
    let baseline = views.lock().unwrap().retained.len();
    let mut checkpoints = Vec::new();
    for i in 0..500 {
        toggle_payments(&mut app, i % 2 == 0);
        if (i + 1) % 50 == 0 {
            let v = views.lock().unwrap();
            eprintln!(
                "CLEANUP checkpoint retained={} created={} deleted={}",
                v.retained.len(),
                v.created,
                v.deleted
            );
            checkpoints.push(json!({"phase":"namespace_scope","cycles":i+1,"retained_views":v.retained.len(),"created":v.created,"deleted":v.deleted}));
        }
    }
    for i in 0..100 {
        open_close_logs(&mut app);
        if (i + 1) % 25 == 0 {
            let v = views.lock().unwrap();
            eprintln!(
                "CLEANUP checkpoint retained={} created={} deleted={}",
                v.retained.len(),
                v.created,
                v.deleted
            );
            checkpoints.push(json!({"phase":"log_pane","cycles":i+1,"retained_views":v.retained.len(),"created":v.created,"deleted":v.deleted}));
        }
    }
    app.wait(Duration::from_millis(250)).unwrap();
    let (retained, created, deleted, peak) = {
        let v = views.lock().unwrap();
        (v.retained.len(), v.created, v.deleted, v.peak)
    };
    let report = json!({"scope":"actual NSH App on headless engine/mount model; not AppKit allocator","tested_input":tested_input,"namespace_scope_cycles":500,"log_pane_open_close_cycles":100,"warmup":{"scope_toggles":2,"log_pane_cycles":1},"baseline_retained_views":baseline,"final_retained_views":retained,"peak_retained_views":peak,"total_created":created,"total_deleted":deleted,"checkpoints":checkpoints,"wall_seconds":started.elapsed().as_secs_f64(),"limitations":["Namespace selection alternates payments and all namespaces within one fixture context","Log pane is simulated fixture transport, not real exec/port-forward or Kubernetes streams","Tracks actual mount Create/Delete, not engine owners, allocations, process memory, tasks, subscriptions or file descriptors","Short post-cycle settling; not the specified native60-second post-settle memory run","No presented frames, IME, VoiceOver, native input or OS-platform behavior proof"]});
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../artifacts/cleanup-cycles.json");
    std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    println!("CLEANUP {}", report);
    assert_eq!(
        retained, baseline,
        "retained view count grew after returning to identical state"
    );
}

#[test]
#[ignore = "Short reproduction of repeated log selection/focus before long cleanup measurement"]
fn cleanup_focus_smoke() {
    let (mut app, _views) = start();
    toggle_payments(&mut app, true);
    toggle_payments(&mut app, false);
    for cycle in 0..5 {
        eprintln!("CLEANUP short log cycle {cycle}");
        open_close_logs(&mut app);
    }
}
