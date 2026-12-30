//! `exporterRun` of the recorder.

use std::cell::RefCell;
use std::rc::Rc;

use sb_records::dashboard::metrics::{MemoryStats, MetricsCollector};
use sb_web::dashboard::plugins_stats::GetPluginsStats;
use sb_web::dashboard::prometheus::{PrometheusMetrics, PrometheusOptions};
use serde_json::{Map, Value, json};

use super::client::{exchange, talk};
use super::log::Log;
use super::websocket::{collect, plugins};
use super::{differs, metrics_text};

pub async fn run(run: &Value, log: &Log) -> Vec<String> {
    let name = run["name"].as_str().unwrap();
    log.take();
    let metrics = Rc::new(MetricsCollector::new());
    let plugin_stats = Rc::new(RefCell::new(run.get("plugins").and_then(plugins)));
    let failing: Rc<RefCell<Option<String>>> = Rc::default();
    let get_plugins_stats = run.get("plugins").map(|_| {
        let stats = plugin_stats.clone();
        Rc::new(move || stats.borrow().clone()) as GetPluginsStats
    });
    let thrown = failing.clone();
    let allowed = run["allowedHosts"].as_array().map(|list| {
        let names = list.iter().map(|v| v.as_str().unwrap().to_owned());
        names.collect::<Vec<_>>()
    });
    let exporter = PrometheusMetrics::new(
        PrometheusOptions {
            port: 0.0,
            metrics: metrics.clone(),
            get_memory_stats: Rc::new(move || match thrown.borrow().clone() {
                Some(message) => Err(message),
                None => Ok(Some(MemoryStats {
                    total_entries: 3.0,
                    has_analysis_cache: false,
                })),
            }),
            get_plugins_stats,
            bind_host: Some("127.0.0.1".into()),
            allowed_hosts: Some(allowed.unwrap_or_default()),
        },
        &Default::default(),
    )
    .unwrap();
    exporter.start().await.unwrap();
    let mut port = exporter.test_port().unwrap();
    log.take();

    let mut failures = Vec::new();
    for (index, step) in run["steps"].as_array().unwrap().iter().enumerate() {
        let mut result = Map::new();
        if let Some(call) = step["call"].as_array() {
            collect(&metrics, call);
        } else if let Some(record) = step["record"].as_array() {
            let arg = |i: usize| record[i].as_str().unwrap();
            let number = |i: usize| {
                record[i]
                    .as_f64()
                    .unwrap_or_else(|| arg(i).parse().unwrap())
            };
            let outcome = match arg(0) {
                "recordLLMLatency" => exporter.record_llm_latency(arg(1), arg(2), number(3)),
                "recordMessageDuration" => exporter.record_message_duration(arg(1), number(2)),
                "recordRequestDuration" => exporter.record_request_duration(arg(1), number(2)),
                other => panic!("{other}"),
            };
            if let Err(error) = outcome {
                result.insert("error".into(), json!(error.to_string()));
            }
        } else if let Some(stats) = step.get("plugins") {
            *plugin_stats.borrow_mut() = plugins(stats);
        } else if let Some(message) = step.get("fail") {
            *failing.borrow_mut() = message.as_str().map(str::to_owned);
        } else if step.get("scrape").is_some() {
            match exporter.get_metrics().await {
                Ok(text) => result.insert("text".into(), json!(text)),
                Err(error) => result.insert("error".into(), json!(error.to_string())),
            };
        } else if let Some(request) = step["http"].as_str() {
            result.insert("response".into(), json!(exchange(port, request).await));
        } else if let Some(parts) = step.get("talk") {
            result.insert("talk".into(), talk(port, parts).await);
        } else if step.get("restart").is_some() {
            exporter.stop().await;
            exporter.start().await.unwrap();
            port = exporter.test_port().unwrap();
        } else if step.get("stop").is_some() {
            exporter.stop().await;
        }
        result.insert("logs".into(), json!(log.take()));

        let mut expected = run["results"][index].clone();
        let mut actual = Value::Object(result);
        if let Some(text) = expected["text"].as_str() {
            expected["text"] = json!(metrics_text::original(text));
        }
        if let Some(text) = actual["text"].as_str() {
            actual["text"] = json!(metrics_text::port(text));
        }
        if let Some(text) = expected["response"].as_str() {
            expected["response"] = json!(metrics_text::response(text, metrics_text::original));
        }
        if let Some(text) = actual["response"].as_str() {
            actual["response"] = json!(metrics_text::response(text, metrics_text::port));
        }
        for talked in [&mut expected, &mut actual] {
            let original = talked["talk"]["text"]
                .as_str()
                .map(|text| metrics_text::response(text, metrics_text::original));
            if let Some(text) = original {
                talked["talk"]["text"] = json!(text);
            }
        }
        let at = format!("{name}, step {index}: {step}");
        if let Some(diff) = differs(&at, &expected, &actual) {
            failures.push(diff);
        }
    }
    exporter.stop().await;
    failures
}
