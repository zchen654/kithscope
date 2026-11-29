//! Deterministic CPU/model measurements. These do not measure native frames or input latency.
use kithscope_core::{LogBuffer, Query, fixtures, namespaces, query};
use serde_json::{Value, json};
use std::{hint::black_box, time::Instant};

const SAMPLES: usize = 100;
const NOW: u64 = 1_800_000_000;

fn samples(mut operation: impl FnMut()) -> Value {
    for _ in 0..5 {
        operation();
    }
    let raw: Vec<u64> = (0..SAMPLES)
        .map(|_| {
            let start = Instant::now();
            operation();
            start.elapsed().as_nanos().min(u64::MAX as u128) as u64
        })
        .collect();
    let mut sorted = raw.clone();
    sorted.sort_unstable();
    // Nearest-rank percentiles, ranks 1..=N.
    json!({
        "samples": SAMPLES, "unit": "nanoseconds", "raw": raw,
        "p50": sorted[(SAMPLES * 50).div_ceil(100) - 1],
        "p95": sorted[(SAMPLES * 95).div_ceil(100) - 1],
        "maximum": sorted[SAMPLES - 1]
    })
}

pub fn run() {
    let creation = Instant::now();
    let rows = fixtures(10_000, 500, NOW);
    let creation_ns = creation.elapsed().as_nanos();
    let encoded = serde_json::to_vec(&rows).expect("serialize fixture");
    let decode = samples(|| {
        let parsed: Vec<kithscope_core::PodRow> =
            serde_json::from_slice(black_box(&encoded)).expect("decode fixture");
        black_box(parsed);
    });
    let text = Query {
        text: "checkout".into(),
        ..Default::default()
    };
    let cpu = Query {
        sort: "cpu".into(),
        descending: true,
        ..Default::default()
    };
    let attention = Query {
        attention_only: true,
        sort: "restarts".into(),
        descending: true,
        ..Default::default()
    };
    let text_search = samples(|| {
        black_box(query(black_box(&rows), black_box(&text), NOW));
    });
    let numeric_sort = samples(|| {
        black_box(query(black_box(&rows), black_box(&cpu), NOW));
    });
    let attention_query = samples(|| {
        black_box(query(black_box(&rows), black_box(&attention), NOW));
    });
    let names = namespaces(2_000);
    let namespace_search = samples(|| {
        let needle = black_box("team-01");
        let mut found: Vec<_> = names.iter().filter(|name| name.contains(needle)).collect();
        found.sort_unstable_by_key(|name| (!name.starts_with(needle), name.as_str()));
        black_box(found);
    });

    let mut logs: Vec<_> = (0..4)
        .map(|_| LogBuffer::new(20_000, 8 * 1024 * 1024))
        .collect();
    let payload = format!("INFO fixture-request complete {}", "x".repeat(220));
    let log_start = Instant::now();
    // Exceed every stream's line cap to demonstrate eviction and stable retained size.
    for _ in 0..25_000 {
        for log in &mut logs {
            log.push(payload.clone());
        }
    }
    let log_ingest_ns = log_start.elapsed().as_nanos();
    let log_tail = samples(|| {
        black_box(logs[0].tail(30));
    });
    let stream_results: Vec<_> = logs
        .iter()
        .map(|log| {
            assert!(log.lines.len() <= 20_000 && log.bytes <= 8 * 1024 * 1024);
            json!({ "retained_lines": log.lines.len(), "retained_payload_bytes": log.bytes,
            "evicted_lines": log.evicted, "truncated_lines": log.truncated,
            "first_retained_line_number": log.lines.front().map(|line| line.0) })
        })
        .collect();
    println!("{}", serde_json::to_string_pretty(&json!({
        "schema": 1,
        "measurement_scope": "CPU/model only; not native input-to-frame latency, scrolling, startup, or process memory",
        "fixture": { "kind": "compact normalized PodRow projections; not full Kubernetes Pod objects",
            "pods": rows.len(), "namespaces": 500, "fixed_now_epoch_seconds": NOW,
            "serialized_projection_bytes": encoded.len(), "creation_ns": creation_ns },
        "projection_json_decode": decode,
        "resource_text_search_and_name_sort_10000": text_search,
        "resource_numeric_sort_10000": numeric_sort,
        "resource_attention_filter_and_restart_sort_10000": attention_query,
        "namespace_prefix_ranked_search_2000": namespace_search,
        "logs": { "streams": 4, "lines_ingested_total": 100_000,
            "line_payload_bytes": payload.len(), "ingest_ns": log_ingest_ns,
            "retained_payload_bytes_total": logs.iter().map(|log| log.bytes).sum::<usize>(),
            "payload_accounting_excludes": "String/VecDeque metadata, allocation slack and renderer copies",
            "streams_after_ingest": stream_results, "format_tail_30_lines": log_tail },
        "limitations": ["No Kubernetes network RTT", "No full-object hydration measurement", "No rendered UI timing or native accessibility proof"]
    })).expect("encode benchmark result"));
}
