//! Retained/display log bounds only; byte-stream decoding is a separate transport task.
use kithscope_core::{LogBuffer, MAX_RETAINED_LOG_LINE_BYTES, MAX_VISIBLE_LOG_TAIL_BYTES};
use serde_json::json;
use std::{hint::black_box, time::Instant};

pub fn run() {
    let mut unicode = "界".repeat((1024 * 1024) / 3);
    unicode.push('!');
    let cases = [
        ("ascii_1mib", "x".repeat(1024 * 1024)),
        ("unicode_1mib", unicode),
    ];
    let mut reports = Vec::new();
    for (name, input) in cases {
        let mut samples = Vec::new();
        let mut retained = 0;
        let mut displayed = 0;
        for _ in 0..100 {
            let start = Instant::now();
            let mut buffer = LogBuffer::new(20_000, 8 * 1024 * 1024);
            buffer.push(input.clone());
            let tail = buffer.tail(30);
            samples.push(start.elapsed().as_nanos());
            assert_eq!(buffer.truncated, 1);
            assert!(tail.contains("[ingestion truncated]") && tail.contains("[display truncated]"));
            assert!(buffer.bytes <= MAX_RETAINED_LOG_LINE_BYTES);
            assert!(tail.len() <= MAX_VISIBLE_LOG_TAIL_BYTES);
            retained = buffer.bytes;
            displayed = tail.len();
            black_box((buffer, tail));
        }
        let mut sorted = samples.clone();
        sorted.sort_unstable();
        reports.push(json!({"case":name,"input_bytes":input.len(),"retained_bytes":retained,"displayed_bytes":displayed,
            "timing_ns":{"samples":100,"raw":samples,"median":(sorted[49]+sorted[50])/2,"p95":sorted[94],"maximum":sorted[99]}}));
    }
    let mut buffer = LogBuffer::new(20_000, 8 * 1024 * 1024);
    let input = "x".repeat(1024 * 1024);
    for _ in 0..1000 {
        buffer.push(input.clone());
    }
    let display = buffer.tail(30);
    assert_eq!(buffer.truncated, 1000);
    assert!(buffer.bytes <= 8 * 1024 * 1024 && display.len() <= MAX_VISIBLE_LOG_TAIL_BYTES);
    assert!(display.contains("1000  "));
    println!("{}",serde_json::to_string_pretty(&json!({"schema":1,"cases":reports,
        "bounds":{"retained_line_bytes":MAX_RETAINED_LOG_LINE_BYTES,"visible_tail_bytes":MAX_VISIBLE_LOG_TAIL_BYTES},
        "repeated_oversized":{"input_lines":1000,"truncated":buffer.truncated,"retained_lines":buffer.lines.len(),"retained_bytes":buffer.bytes,"evicted":buffer.evicted,"displayed_bytes":display.len(),"newest_id_visible":true},
        "limitations":["Valid UTF-8 String inputs; no malformed network chunk decoder exercised","CPU retain/format timings, not native drawing or input latency","Input allocation and process/native footprint are not bounded by payload counters","Display and ingestion clipping are explicit; original source bytes cannot be reconstructed from a clipped buffer"]})).unwrap());
}
