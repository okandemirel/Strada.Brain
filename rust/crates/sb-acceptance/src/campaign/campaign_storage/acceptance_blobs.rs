//! The canonical bytes of the system's acceptance files.

use sb_js::json::{self, Object, Value};
use sb_sqlite::{Param, run_bound};
use sha2::{Digest, Sha256};

use super::StorageError;
use super::codec;
use super::records::StoredAcceptance;
use super::row::{number, string};
use super::schema::CampaignStorage;
use crate::campaign::campaign_report_parsers::is_record;
use crate::campaign::scope_types::{
    ACCEPTANCE_DIR, AcceptanceSource, AcceptanceTestRef, AcceptanceWriter,
};

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// "/"-separated, relative, strictly under `ACCEPTANCE_DIR`, with no empty, "." or ".."
/// segment.
fn assert_acceptance_path(path: &str) -> Result<(), StorageError> {
    let inside = path
        .strip_prefix(ACCEPTANCE_DIR)
        .is_some_and(|rest| rest.starts_with('/'))
        && !path.contains('\\')
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."));
    if inside {
        return Ok(());
    }
    let quoted = json::stringify(&Value::from(path)).unwrap_or_default();
    Err(StorageError::Refused(format!(
        "acceptance file {quoted} is not a project-relative path under {ACCEPTANCE_DIR}/"
    )))
}

/// The bytes a stored `source` value stands for.
fn source_bytes(value: Option<&Value>) -> Result<Vec<u8>, StorageError> {
    match value {
        Some(Value::String(s)) => Ok(s.to_string_lossy().into_bytes()),
        Some(Value::Object(buffer)) => Ok(buffer
            .get("data")
            .and_then(Value::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(Value::as_number)
            .map(|n| n as u8)
            .collect()),
        // Only a hand edit leaves a number in the column.
        other => {
            let n = other.and_then(Value::as_number).unwrap_or(0.0);
            Err(StorageError::Refused(format!(
                "The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object. Received type number ({})",
                sb_js::number::number_to_string(n)
            )))
        }
    }
}

fn is_writer(value: Option<&Value>) -> bool {
    value.is_some_and(|w| {
        is_record(w)
            && w.get("provider").and_then(Value::as_str).is_some()
            && w.get("model").and_then(Value::as_str).is_some()
            && w.get("independence")
                .and_then(Value::as_str)
                .and_then(sb_js::JsString::to_utf8)
                .is_some_and(|i| i == "different-model" || i == "same-model")
    })
}

struct AcceptanceMeta {
    writer: AcceptanceWriter,
    revisions: f64,
    tests: Vec<AcceptanceTestRef>,
}

fn parse_acceptance_meta(raw: &str) -> Option<AcceptanceMeta> {
    let meta = json::parse(raw).ok()?;
    if !is_record(&meta) || !is_writer(meta.get("writer")) {
        return None;
    }
    let revisions = meta
        .get("revisions")
        .and_then(Value::as_number)
        .filter(|n| n.is_finite())?;
    let tests = meta.get("tests").and_then(Value::as_array)?;
    let readable = tests.iter().all(|t| {
        is_record(t)
            && ["rid", "testName", "bodySha"]
                .iter()
                .all(|key| t.get(key).and_then(Value::as_str).is_some())
            && (t.get("writer").is_none() || is_writer(t.get("writer")))
    });
    readable.then(|| AcceptanceMeta {
        writer: codec::decode_writer(meta.get("writer").unwrap_or(&Value::Null)),
        revisions,
        tests: tests.iter().map(codec::decode_test_ref).collect(),
    })
}

fn row_to_acceptance(row: &Object) -> Result<StoredAcceptance, StorageError> {
    let bytes = source_bytes(row.get("source"))?;
    let actual = sha256_hex(&bytes);
    let (path, campaign, sha256) = (
        string(row, "path"),
        string(row, "campaign_id"),
        string(row, "sha256"),
    );
    if actual != sha256 {
        return Err(StorageError::Refused(format!(
            "stored acceptance file {path} (campaign {campaign}) no longer hashes to its sha256 {sha256} ({actual}); its canonical bytes are damaged"
        )));
    }
    let Some(meta) = parse_acceptance_meta(&string(row, "meta_json")) else {
        return Err(StorageError::Refused(format!(
            "stored acceptance file {path} (campaign {campaign}) has a writer and test list that cannot be read"
        )));
    };
    Ok(StoredAcceptance {
        file: AcceptanceSource {
            milestone_id: string(row, "milestone_id"),
            path,
            sha256,
            source: String::from_utf8_lossy(&bytes).as_ref().into(),
            writer: meta.writer,
            revisions: meta.revisions,
            tests: meta.tests,
        },
        written_at_ms: number(row, "written_at").unwrap_or(0.0),
    })
}

impl CampaignStorage {
    /// Stores the canonical bytes of one acceptance file, replacing what was stored at that
    /// path. These bytes are what every restore writes back over the project, so a file is
    /// refused unless they are exactly what a later `list_acceptance` will return.
    pub fn put_acceptance(
        &self,
        campaign_id: &str,
        file: &AcceptanceSource,
        written_at_ms: f64,
    ) -> Result<(), StorageError> {
        assert_acceptance_path(&file.path)?;
        let Some(source) = file.source.to_utf8() else {
            return Err(StorageError::Refused(format!(
                "acceptance file {}: the source is not valid UTF-8 text (a lone surrogate), so the stored bytes would not be the source given",
                file.path
            )));
        };
        let bytes = source.into_bytes();
        let actual = sha256_hex(&bytes);
        if actual != file.sha256 {
            return Err(StorageError::Refused(format!(
                "acceptance file {}: sha256 {} is not the hash of its source ({actual})",
                file.path, file.sha256
            )));
        }
        let meta: Object = [
            ("writer", codec::encode_writer(&file.writer)),
            ("revisions", Value::from(file.revisions)),
            (
                "tests",
                Value::Array(file.tests.iter().map(codec::encode_test_ref).collect()),
            ),
        ]
        .into_iter()
        .collect();
        let meta_json = json::stringify(&Value::Object(meta))
            .map_err(|e| StorageError::Refused(e.to_string()))?;
        let head: Vec<Value> = [campaign_id, &file.milestone_id, &file.path, &file.sha256]
            .into_iter()
            .map(Value::from)
            .collect();
        let tail = [Value::from(meta_json), Value::from(written_at_ms)];
        self.with(move |c| {
            let mut params: Vec<Param<'_>> = head.iter().map(Param::Value).collect();
            params.push(Param::Blob(&bytes));
            params.extend(tail.iter().map(Param::Value));
            run_bound(
                c,
                "INSERT INTO campaign_acceptance (campaign_id, milestone_id, path, sha256, source, meta_json, written_at)
        VALUES (?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(campaign_id, path) DO UPDATE SET
          milestone_id = excluded.milestone_id,
          sha256 = excluded.sha256,
          source = excluded.source,
          meta_json = excluded.meta_json,
          written_at = excluded.written_at",
                &params,
            )
            .map(|_| ())
        })
    }

    /// The campaign's acceptance files (one milestone's, when named), by path. Damaged bytes,
    /// or a writer and test list that cannot be read, throw.
    pub fn list_acceptance(
        &self,
        campaign_id: &str,
        milestone_id: Option<&str>,
    ) -> Result<Vec<StoredAcceptance>, StorageError> {
        if self.table_missing("campaign_acceptance")? {
            return Ok(Vec::new());
        }
        let mut params = vec![Value::from(campaign_id)];
        let sql = match milestone_id {
            Some(milestone) => {
                params.push(milestone.into());
                "SELECT * FROM campaign_acceptance WHERE campaign_id = ? AND milestone_id = ? ORDER BY path"
            }
            None => "SELECT * FROM campaign_acceptance WHERE campaign_id = ? ORDER BY path",
        };
        let rows = self.with(move |c| sb_sqlite::all(c, sql, &params))?;
        rows.iter().map(row_to_acceptance).collect()
    }
}
