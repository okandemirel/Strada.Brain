//! What the system decided that the document did not say.

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::StorageError;
use super::row::{number, string, text};
use super::schema::CampaignStorage;

/// `recordAssumption`'s argument.
#[derive(Clone, Debug, PartialEq)]
pub struct AssumptionEntry {
    pub campaign_id: String,
    pub milestone_id: Option<String>,
    pub at_ms: f64,
    /// A coarse grouping a reader can scan.
    pub kind: String,
    /// The question the document left open.
    pub what: JsString,
    /// What the delivery does instead.
    pub value: JsString,
    /// Why this and not something else.
    pub why: JsString,
    /// What measured it.
    pub source: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Assumption {
    pub milestone_id: Option<String>,
    pub at_ms: f64,
    pub kind: String,
    pub what: JsString,
    pub value: JsString,
    pub why: JsString,
    pub source: String,
}

fn to_assumption(row: &Object) -> Assumption {
    let words = |key: &str| text(row, key).unwrap_or_default();
    Assumption {
        milestone_id: text(row, "milestone_id").map(|m| m.to_string_lossy()),
        at_ms: number(row, "at").unwrap_or(0.0),
        kind: string(row, "kind"),
        what: words("what"),
        value: words("value"),
        why: words("why"),
        source: string(row, "source"),
    }
}

impl CampaignStorage {
    /// Records a choice the document did not make. Repeats are silently dropped.
    pub fn record_assumption(&self, entry: &AssumptionEntry) -> Result<(), StorageError> {
        let params: Vec<Value> = vec![
            entry.campaign_id.as_str().into(),
            entry
                .milestone_id
                .as_deref()
                .map_or(Value::Null, Value::from),
            entry.at_ms.into(),
            entry.kind.as_str().into(),
            entry.what.clone().into(),
            entry.value.clone().into(),
            entry.why.clone().into(),
            entry.source.as_str().into(),
        ];
        self.with(move |c| {
            sb_sqlite::run(
                c,
                "INSERT OR IGNORE INTO campaign_assumptions (campaign_id, milestone_id, at, kind, what, value, why, source)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                &params,
            )
            .map(|_| ())
        })
    }

    /// Every assumption recorded for a campaign, oldest first.
    pub fn list_assumptions(&self, campaign_id: &str) -> Result<Vec<Assumption>, StorageError> {
        let params = vec![Value::from(campaign_id)];
        let rows = self.with(move |c| {
            sb_sqlite::all(
                c,
                "SELECT milestone_id, at, kind, what, value, why, source
         FROM campaign_assumptions WHERE campaign_id = ? ORDER BY seq ASC",
                &params,
            )
        })?;
        Ok(rows.iter().map(to_assumption).collect())
    }
}
