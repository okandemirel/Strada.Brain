//! Writing a changed campaign over the JSON it was read from.

use sb_js::JsString;
use sb_js::json::{Object, Value};

/// `raw` as a save writes it back once the campaign says `mine` where reading `raw` gave
/// `base`: unchanged parts keep the stored bytes, keys nothing reads stay.
///
/// The recursion goes only where `base` and `mine` are both objects or both arrays, so it is as
/// deep as the encoded types and no deeper, whatever `raw` holds.
pub fn merge(raw: &Value, base: &Value, mine: &Value) -> Value {
    if base == mine {
        return raw.clone();
    }
    match (raw, base, mine) {
        (Value::Object(raw), Value::Object(base), Value::Object(mine)) => {
            Value::Object(merge_object(raw, base, mine))
        }
        (Value::Array(raw), Value::Array(base), Value::Array(mine)) if raw.len() == base.len() => {
            Value::Array(merge_array(raw, base, mine))
        }
        _ => mine.clone(),
    }
}

/// The stored keys in their order, then the keys the change added, as assignment adds them.
fn merge_object(raw: &Object, base: &Object, mine: &Object) -> Object {
    let mut out = Object::new();
    for (key, stored) in raw.iter() {
        match (base.get(key.clone()), mine.get(key.clone())) {
            (was, now) if was == now => {
                out.insert(key.clone(), stored.clone());
            }
            // A new verdict is assigned whole, never written into: nothing of the old one stays,
            // its key order included.
            (Some(_), Some(now)) if assigned_whole(key) => {
                out.insert(key.clone(), now.clone());
            }
            (Some(was), Some(now)) => {
                out.insert(key.clone(), merge(stored, was, now));
            }
            (None, Some(now)) => {
                out.insert(key.clone(), now.clone());
            }
            // Removed by the change.
            (_, None) => {}
        }
    }
    for (key, now) in mine.iter() {
        if !raw.contains_key(key.clone()) && base.get(key.clone()) != Some(now) {
            out.insert(key.clone(), now.clone());
        }
    }
    out
}

fn assigned_whole(key: &JsString) -> bool {
    [
        "playthroughVerdict",
        "playerPlaythrough",
        "scopeVerdict",
        "compileVerdict",
        "buildVerdict",
        "visualVerdict",
        "deviceRuns",
    ]
    .iter()
    .any(|name| key.units().iter().copied().eq(name.encode_utf16()))
}

fn identity(value: &Value) -> Option<&Value> {
    value
        .get("id")
        .or_else(|| value.get("rid"))
        .filter(|id| id.as_str().is_some())
}

/// Each element of `mine` against the stored element it came from: one that reads the same, else
/// one with its `id` or `rid`, else the one at its place. A stored element is used once.
fn merge_array(raw: &[Value], base: &[Value], mine: &[Value]) -> Vec<Value> {
    let mut used = vec![false; base.len()];
    let mut matched: Vec<Option<usize>> = vec![None; mine.len()];
    let free = |used: &[bool], j: usize| used.get(j) == Some(&false);
    // Three passes, so that an exact match is never taken by a looser one.
    for pass in 0..3 {
        for (i, (now, slot)) in mine.iter().zip(matched.iter_mut()).enumerate() {
            if slot.is_some() {
                continue;
            }
            let fits = |j: usize| -> bool {
                let Some(was) = base.get(j) else {
                    return false;
                };
                match pass {
                    0 => was == now,
                    1 => identity(now).is_some() && identity(was) == identity(now),
                    _ => j == i && identity(now).is_none() && identity(was).is_none(),
                }
            };
            let found = if free(&used, i) && fits(i) {
                Some(i)
            } else {
                (0..base.len()).find(|&j| free(&used, j) && fits(j))
            };
            if let Some(j) = found {
                if let Some(taken) = used.get_mut(j) {
                    *taken = true;
                }
                *slot = Some(j);
            }
        }
    }
    mine.iter()
        .zip(matched)
        .map(
            |(now, found)| match found.and_then(|j| Some((raw.get(j)?, base.get(j)?))) {
                Some((stored, was)) => merge(stored, was, now),
                None => now.clone(),
            },
        )
        .collect()
}
