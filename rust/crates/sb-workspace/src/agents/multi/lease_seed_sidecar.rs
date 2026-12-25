//! `agents/multi/lease-seed-sidecar.ts`: what each file looked like when a lease was taken, and
//! the sidecar that keeps it for a salvage after its owner is gone.

use std::fs;

use hashlink::LinkedHashMap;
use sb_js::json::{self, Object, Value};
use sb_js::path;

use crate::fsx;

/// What a file looked like when the lease was taken.
#[derive(Clone, Debug, PartialEq)]
pub struct SeedStamp {
    /// `mtimeMs`.
    pub m: f64,
    /// The size.
    pub s: f64,
    /// `ctimeMs`; NaN on a seed written before it was recorded.
    pub c: f64,
    /// The path did not exist at the baseline: recorded, not omitted.
    pub absent: bool,
    /// sha256 of the bytes, for a project file that changed just before the snapshot (empty when
    /// they could not be read).
    pub h: Option<String>,
}

/// A `Map<string, SeedStamp>`, in insertion order. Set a key with [`set_stamp`].
pub type SeedMap = LinkedHashMap<String, SeedStamp>;

/// `map.set(rel, stamp)`: a key that is there keeps its place.
pub fn set_stamp(map: &mut SeedMap, rel: &str, stamp: SeedStamp) {
    match map.get_mut(rel) {
        Some(slot) => *slot = stamp,
        None => {
            map.insert(rel.to_owned(), stamp);
        }
    }
}

const LEASE_SEED_SUFFIX: &str = ".seed.json";

/// `<leaseRoot>/<lease-name>.seed.json`: a sibling of the workspace, which the agent's tools
/// cannot reach.
pub fn lease_seed_path(lease_path: &str) -> String {
    format!("{lease_path}{LEASE_SEED_SUFFIX}")
}

/// Where the worker's commits start, in the lease and in each of its submodules.
#[derive(Clone, Debug, Default)]
pub struct LeaseBaseline {
    pub commit: String,
    /// Submodule path to commit. A sidecar's values are taken as they are.
    /// `Record<string, string>` as far as the type says: the sidecar's own value, which may be a list.
    pub submodules: Value,
}

#[derive(Clone, Debug, Default)]
pub struct PersistedLeaseSeed {
    pub seed_head: Option<String>,
    pub lease_seed: SeedMap,
    pub source_seed: SeedMap,
    /// Absent for a temp copy, and in a sidecar from before it was recorded.
    pub baseline: Option<LeaseBaseline>,
    /// Read from a sidecar of the previous version, which named no revision to trust.
    pub revision_unrecorded: bool,
}

fn entries(map: &SeedMap) -> Value {
    Value::Array(
        map.iter()
            .map(|(rel, st)| {
                let mut entry = vec![
                    Value::from(rel.as_str()),
                    Value::from(st.m),
                    Value::from(st.s),
                    Value::from(st.c),
                    Value::from(if st.absent { 1.0 } else { 0.0 }),
                ];
                if let Some(h) = &st.h {
                    entry.push(Value::from(h.as_str()));
                }
                Value::Array(entry)
            })
            .collect(),
    )
}

pub fn write_lease_seed(lease_path: &str, seed: &PersistedLeaseSeed) {
    let mut object = Object::new();
    object.insert(
        "seedRevision",
        seed.seed_head.as_deref().map_or(Value::Null, Value::from),
    );
    if let Some(baseline) = &seed.baseline {
        let mut inner = Object::new();
        inner.insert("commit", baseline.commit.as_str());
        inner.insert("submodules", baseline.submodules.clone());
        object.insert("baseline", inner);
    }
    object.insert("leaseSeed", entries(&seed.lease_seed));
    object.insert("sourceSeed", entries(&seed.source_seed));
    // Best effort: without it, salvage falls back to quarantine-only.
    if let Ok(text) = json::stringify(&Value::Object(object)) {
        let _ = fs::write(lease_seed_path(lease_path), text);
    }
}

fn to_map(value: Option<&Value>) -> Option<SeedMap> {
    let list = value?.as_array()?;
    let mut map = SeedMap::new();
    for e in list {
        let Some(e) = e.as_array() else { continue };
        let Some(rel) = e.first().and_then(Value::as_str) else {
            continue;
        };
        let rel = rel.to_string_lossy();
        let number = |i: usize| e.get(i).and_then(Value::as_number);
        // Explicit absence carries no timestamps.
        if number(4) == Some(1.0) {
            let stamp = SeedStamp {
                m: f64::NAN,
                s: f64::NAN,
                c: f64::NAN,
                absent: true,
                h: None,
            };
            set_stamp(&mut map, &rel, stamp);
            continue;
        }
        let Some(m) = number(1) else { continue };
        let stamp = SeedStamp {
            m,
            s: number(2).unwrap_or(f64::NAN),
            c: number(3).unwrap_or(f64::NAN),
            absent: false,
            h: e.get(5)
                .and_then(Value::as_str)
                .map(|h| h.to_string_lossy()),
        };
        set_stamp(&mut map, &rel, stamp);
    }
    Some(map)
}

/// `typeof v === "object" && v !== null`, its entries as `Object.entries` lists them.
pub fn as_record(value: &Value) -> Option<Object> {
    match value {
        Value::Object(object) => Some(object.clone()),
        Value::Array(items) => {
            let mut object = Object::new();
            for (i, item) in items.iter().enumerate() {
                object.insert(i.to_string(), item.clone());
            }
            Some(object)
        }
        _ => None,
    }
}

pub fn read_lease_seed(lease_path: &str) -> Option<PersistedLeaseSeed> {
    // Older leases wrote the seed inside the workspace.
    let candidates = [
        lease_seed_path(lease_path),
        path::join(&[lease_path, ".strada-lease-seed.json"]),
    ];
    let file = candidates.iter().find(|f| fsx::exists(f))?;
    let raw = json::parse(&fsx::read_text(file).ok()?).ok()?;
    let lease_seed = to_map(raw.get("leaseSeed"))?;
    let source_seed = to_map(raw.get("sourceSeed"))?;
    // A missing key, not null: null is a seed of this version with no revision to name.
    let revision_unrecorded = raw.get("seedRevision").is_none();
    let baseline = raw.get("baseline").and_then(|baseline| {
        Some(LeaseBaseline {
            commit: baseline.get("commit")?.as_str()?.to_string_lossy(),
            submodules: baseline
                .get("submodules")
                .filter(|v| as_record(v).is_some())?
                .clone(),
        })
    });
    Some(PersistedLeaseSeed {
        seed_head: raw
            .get("seedRevision")
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy()),
        lease_seed,
        source_seed,
        baseline,
        revision_unrecorded,
    })
}
