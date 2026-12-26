//! The append-only log of every verdict the judge reached, with the input that reached it.

use sb_js::JsString;
use sb_js::json::{self, Object, Value};

use super::StorageError;
use super::acceptance_blobs::sha256_hex;
use super::codec;
use super::records::{InputExtras, JudgementEntry, StoredJudgement};
use super::row::{number, string};
use super::schema::CampaignStorage;

fn stringify(value: &Value) -> Result<String, StorageError> {
    json::stringify(value).map_err(|e| StorageError::Refused(e.to_string()))
}

/// The encoded input with what `extras` adds, where the original's objects hold it: the node
/// counts after the worker models, `writtenAtMs` after a source's tests.
fn with_extras(mut input: Value, extras: &InputExtras) -> Value {
    let Value::Object(object) = &mut input else {
        return input;
    };
    if let Some(Value::Array(sources)) = object.get_mut("sources") {
        for (source, at) in sources.iter_mut().zip(&extras.source_written_at_ms) {
            if let Value::Object(source) = source {
                source.insert("writtenAtMs", *at);
            }
        }
    }
    let counts = [
        ("nodes", extras.nodes),
        ("unverifiedNodes", extras.unverified_nodes),
    ];
    if let Some(Value::Object(integrity)) = object.get_mut("integrity") {
        let errors = integrity.remove("infrastructureErrors");
        for (key, count) in counts {
            if let Some(count) = count {
                integrity.insert(key, count);
            }
        }
        if let Some(errors) = errors {
            integrity.insert("infrastructureErrors", errors);
        }
    }
    input
}

fn row_to_judgement(row: &Object) -> StoredJudgement {
    let mut problems: Vec<String> = Vec::new();
    let input_json = string(row, "input_json");
    let input_sha256 = string(row, "input_sha256");
    let mut input = None;
    if sha256_hex(input_json.as_bytes()) != input_sha256 {
        problems.push(format!(
            "its stored input no longer hashes to its input_sha256 {input_sha256}"
        ));
    } else {
        match json::parse(&input_json) {
            Ok(parsed) => input = Some(parsed),
            Err(_) => problems.push("its stored input does not parse".to_owned()),
        }
    }
    let mut parse_list = |key: &str, what: &str| match json::parse(&string(row, key)) {
        Ok(parsed @ Value::Array(_)) => parsed,
        _ => {
            problems.push(format!("its {what} do not parse"));
            Value::Array(Vec::new())
        }
    };
    let column = |key: &str| row.get(key).cloned().unwrap_or(Value::Undefined);
    let judgement: Object = if number(row, "green") == Some(1.0) {
        [
            ("green", Value::from(true)),
            ("basis", column("basis")),
            ("caveats", parse_list("caveats_json", "caveats")),
        ]
        .into_iter()
        .collect()
    } else {
        [
            ("green", Value::from(false)),
            ("state", column("state")),
            ("reasons", parse_list("reasons_json", "reasons")),
        ]
        .into_iter()
        .collect()
    };
    StoredJudgement {
        campaign_id: string(row, "campaign_id"),
        milestone_id: string(row, "milestone_id"),
        attempt_key: string(row, "attempt_key"),
        at_ms: number(row, "at").unwrap_or(0.0),
        mode: string(row, "mode"),
        revision: string(row, "revision"),
        judgement: Value::Object(judgement),
        input,
        input_sha256,
        unreadable: (!problems.is_empty()).then(|| JsString::from(problems.join("; ").as_str())),
    }
}

impl CampaignStorage {
    /// Appends one verdict with the whole input the judge read, so any verdict can be replayed.
    /// There is no update: triggers refuse UPDATE and DELETE on the table. The milestone, mode
    /// and revision are the input's own.
    pub fn append_judgement(
        &self,
        entry: &JudgementEntry,
    ) -> Result<StoredJudgement, StorageError> {
        let input = with_extras(codec::encode_green_input(&entry.input), &entry.unjudged);
        let input_json = stringify(&input)?;
        let input_sha256 = sha256_hex(input_json.as_bytes());
        let judgement = codec::encode_judgement(&entry.judgement);
        let part = |key: &str| judgement.get(key).cloned();
        let green = part("green").and_then(|g| g.as_bool()) == Some(true);
        let list = |key: &str| stringify(&part(key).unwrap_or_else(|| Value::Array(Vec::new())));
        let reasons = list("reasons")?;
        let caveats = list("caveats")?;
        let mode = entry.input.mode.as_str();
        let params: Vec<Value> = vec![
            entry.campaign_id.as_str().into(),
            entry.input.milestone_id.as_str().into(),
            entry.attempt_key.as_str().into(),
            entry.at_ms.into(),
            mode.into(),
            f64::from(u8::from(green)).into(),
            part("state").unwrap_or(Value::Null),
            part("basis").unwrap_or(Value::Null),
            entry.input.revision.as_str().into(),
            reasons.into(),
            caveats.into(),
            input_json.into(),
            input_sha256.as_str().into(),
        ];
        self.with(move |c| {
            sb_sqlite::run(
                c,
                "INSERT INTO campaign_judgements (
          campaign_id, milestone_id, attempt_key, at, mode, green, state, basis, revision,
          reasons_json, caveats_json, input_json, input_sha256
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &params,
            )
            .map(|_| ())
        })?;
        Ok(StoredJudgement {
            campaign_id: entry.campaign_id.clone(),
            milestone_id: entry.input.milestone_id.clone(),
            attempt_key: entry.attempt_key.clone(),
            at_ms: entry.at_ms,
            mode: mode.to_owned(),
            revision: entry.input.revision.clone(),
            judgement,
            input: Some(input),
            input_sha256,
            unreadable: None,
        })
    }

    /// The campaign's verdicts (one milestone's, when named), oldest first, in the order they
    /// were appended.
    pub fn list_judgements(
        &self,
        campaign_id: &str,
        milestone_id: Option<&str>,
    ) -> Result<Vec<StoredJudgement>, StorageError> {
        if self.table_missing("campaign_judgements")? {
            return Ok(Vec::new());
        }
        let mut params = vec![Value::from(campaign_id)];
        let sql = match milestone_id {
            Some(milestone) => {
                params.push(milestone.into());
                "SELECT * FROM campaign_judgements WHERE campaign_id = ? AND milestone_id = ? ORDER BY at, seq"
            }
            None => "SELECT * FROM campaign_judgements WHERE campaign_id = ? ORDER BY at, seq",
        };
        let rows = self.with(move |c| sb_sqlite::all(c, sql, &params))?;
        Ok(rows.iter().map(row_to_judgement).collect())
    }
}
