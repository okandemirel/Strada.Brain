//! What the counterparts of the original's test files share.
#![allow(dead_code)]

use std::future::Future;
use std::path::Path;

use sb_contracts::rag::types::{VectorEntry, VectorSearchHit};
use sb_js::json::Object;
use sb_js::json::Value;
use sb_replay::{TempDir, object};
use sb_retrieval::rag::chunk_json::chunk_from_value;

/// One logger for the test binary: its ring buffer is what the tests read.
pub fn init_logger() {
    static LOG: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    LOG.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        sb_log::create_logger("warn", &format!("{}/test.log", dir.path())).unwrap();
        dir
    });
}

/// Runs a test body on the runtime the stores need.
pub fn run(body: impl Future<Output = ()> + 'static) {
    init_logger();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        body.await;
    })
    .unwrap();
}

/// Numbers in (-0.5, 0.5) from a seed, the same on every run.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Random(seed)
    }

    pub fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64 - 0.5
    }

    pub fn vector(&mut self, dimensions: usize) -> Vec<f64> {
        (0..dimensions).map(|_| self.next()).collect()
    }

    pub fn unit_vector(&mut self, dimensions: usize) -> Vec<f64> {
        let v = self.vector(dimensions);
        let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        v.iter().map(|x| x / (norm + 1e-10)).collect()
    }
}

pub fn text(s: &str) -> Value {
    s.into()
}

pub fn chunk(id: &str, file: &str, content: &str, kind: &str) -> Value {
    object([
        ("id", text(id)),
        ("filePath", text(file)),
        ("content", text(content)),
        ("startLine", Value::Number(1.0)),
        ("endLine", Value::Number(content.split('\n').count() as f64)),
        ("kind", text(kind)),
        ("contentHash", text(&format!("hash-{id}"))),
        ("indexedAt", Value::Number(1_700_000_000_000.0)),
        ("language", text("csharp")),
    ])
}

pub fn entry_of(id: &str, chunk: &Value, vector: Vec<f64>) -> VectorEntry {
    VectorEntry {
        id: id.to_owned(),
        vector,
        chunk: chunk_from_value(chunk),
        added_at: 1.0,
        access_count: 0.0,
        last_accessed_at: None,
    }
}

pub fn entry(id: &str, file: &str, content: &str, vector: Vec<f64>) -> VectorEntry {
    entry_of(id, &chunk(id, file, content, "class"), vector)
}

pub fn content(hit: &VectorSearchHit) -> String {
    hit.chunk.base.content.to_string_lossy()
}

pub fn config(dimensions: usize, rest: &[(&str, Value)]) -> Object {
    let mut config = Object::new();
    config.insert("dimensions", Value::Number(dimensions as f64));
    for (key, value) in rest {
        config.insert(*key, value.clone());
    }
    config
}

pub fn n(value: usize) -> Value {
    Value::Number(value as f64)
}

pub fn read_json(path: impl AsRef<Path>) -> Value {
    sb_js::json::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub fn write_json(path: impl AsRef<Path>, value: &Value) {
    std::fs::write(path, sb_js::json::stringify(value).unwrap()).unwrap();
}
