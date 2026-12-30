//! The two metrics texts made comparable. Dropped from the original's, by name: the series that
//! describe the Node process. Left to `w10_web4_process.rs`: the `process_*` series.

/// The Node series, which the port does not publish.
pub const NODE: [&str; 22] = [
    "nodejs_eventloop_lag_seconds",
    "nodejs_eventloop_lag_min_seconds",
    "nodejs_eventloop_lag_max_seconds",
    "nodejs_eventloop_lag_mean_seconds",
    "nodejs_eventloop_lag_stddev_seconds",
    "nodejs_eventloop_lag_p50_seconds",
    "nodejs_eventloop_lag_p90_seconds",
    "nodejs_eventloop_lag_p99_seconds",
    "nodejs_active_resources",
    "nodejs_active_resources_total",
    "nodejs_active_handles",
    "nodejs_active_handles_total",
    "nodejs_active_requests",
    "nodejs_active_requests_total",
    "nodejs_heap_size_total_bytes",
    "nodejs_heap_size_used_bytes",
    "nodejs_external_memory_bytes",
    "nodejs_heap_space_size_total_bytes",
    "nodejs_heap_space_size_used_bytes",
    "nodejs_heap_space_size_available_bytes",
    "nodejs_version_info",
    "nodejs_gc_duration_seconds",
];

/// The series of the process, by name.
pub const PROCESS: [&str; 10] = [
    "process_cpu_user_seconds_total",
    "process_cpu_system_seconds_total",
    "process_cpu_seconds_total",
    "process_start_time_seconds",
    "process_resident_memory_bytes",
    "process_virtual_memory_bytes",
    "process_heap_bytes",
    "process_open_fds",
    "process_max_fds",
    "process_pss_bytes",
];

/// The samples of V8's heap, which have no value in the port.
const HEAP: [&str; 2] = [
    "strada_memory_usage_bytes{type=\"heap_total\"}",
    "strada_memory_usage_bytes{type=\"heap_used\"}",
];

/// The samples whose value is the process's own.
const MEASURED: [&str; 2] = [
    "strada_memory_usage_bytes{type=\"rss\"}",
    "strada_memory_usage_bytes{type=\"external\"}",
];

fn name(block: &str) -> &str {
    block.split(' ').nth(2).unwrap_or_default()
}

fn comparable(text: &str, dropped: &[&str]) -> String {
    let body = text.trim_end_matches('\n');
    let ends = &text[body.len()..];
    let blocks: Vec<String> = body
        .split("\n\n")
        .filter(|block| !dropped.contains(&name(block)))
        .map(|block| {
            let lines = block.split('\n').map(|line| {
                match MEASURED.iter().find(|sample| line.starts_with(**sample)) {
                    Some(sample) => format!("{sample} V"),
                    None => line.to_owned(),
                }
            });
            lines.collect::<Vec<_>>().join("\n")
        })
        .collect();
    format!("{}{ends}", blocks.join("\n\n"))
}

pub fn original(text: &str) -> String {
    let dropped: Vec<&str> = NODE.iter().chain(&PROCESS).copied().collect();
    let text = comparable(text, &dropped);
    let lines = text.split('\n');
    let kept = lines.filter(|line| !HEAP.iter().any(|sample| line.starts_with(sample)));
    kept.collect::<Vec<_>>().join("\n")
}

/// Only the process series go: a Node series or a heap sample in the port's text stays and fails.
pub fn port(text: &str) -> String {
    comparable(text, &PROCESS)
}

/// A response with metrics in it: the chunk that holds them made comparable, its size masked.
pub fn response(text: &str, metrics: fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("# HELP ") {
        let head = &rest[..at];
        let size_line = head
            .trim_end_matches("\r\n")
            .rfind("\r\n")
            .map_or(0, |i| i + 2);
        let end = rest[at..].find("\r\n0\r\n").map_or(rest.len(), |i| at + i);
        out.push_str(&head[..size_line]);
        out.push_str("SIZE\r\n");
        out.push_str(&metrics(&rest[at..end]));
        rest = &rest[end..];
    }
    out.push_str(rest);
    match out.split_once("\r\n\r\n") {
        Some((head, chunk)) if chunk.contains("<!DOCTYPE html>") => {
            let page = chunk.split_once("\r\n").map_or(chunk, |(_, rest)| rest);
            format!("{head}\r\n\r\nSIZE\r\n{}", self::page(page))
        }
        _ => out,
    }
}

/// The info page names two Node series and two heap types the port does not have.
pub fn page(body: &str) -> String {
    let body = body.replace(
        "type=rss|heap_total|heap_used|external",
        "type=rss|external",
    );
    body.replace(
        "<code>process_resident_memory_bytes</code>, \n    <code>nodejs_eventloop_lag_seconds</code>,\n    <code>nodejs_gc_duration_seconds</code>, etc.",
        "<code>process_resident_memory_bytes</code>, etc.",
    )
}
