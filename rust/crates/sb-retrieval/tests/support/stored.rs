//! The vectors a saved HNSW store holds, read from its files.

use std::collections::BTreeMap;

use sb_js::json::Value;

fn pairs(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// `vectors.f64`: the rows by label.
pub fn sidecar(dir: &str) -> Vec<(u32, Vec<f64>)> {
    let data = std::fs::read(format!("{dir}/vectors.f64")).unwrap();
    let word = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
    let (dimensions, count) = (word(4) as usize, word(8) as usize);
    let row = 4 + dimensions * 8;
    (0..count)
        .map(|i| {
            let start = 12 + i * row;
            let values = data[start + 4..start + row]
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| f64::from_le_bytes(*b))
                .collect();
            (word(start), values)
        })
        .collect()
}

/// The stored vector of every id the saved `metadata.json` names.
pub fn by_id(dir: &str) -> BTreeMap<String, Vec<f64>> {
    let metadata = super::read_json(format!("{dir}/metadata.json"));
    let rows: BTreeMap<u32, Vec<f64>> = sidecar(dir).into_iter().collect();
    pairs(metadata.as_object().unwrap().get("idToIndex"))
        .iter()
        .map(|pair| {
            let Value::Array(pair) = pair else {
                panic!("not a pair")
            };
            let (Value::String(id), Value::Number(label)) = (&pair[0], &pair[1]) else {
                panic!("not an id and its index")
            };
            (id.to_string_lossy(), rows[&(*label as u32)].clone())
        })
        .collect()
}
