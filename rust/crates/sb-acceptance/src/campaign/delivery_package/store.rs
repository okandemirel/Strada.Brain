//! The durable half: the packages this machine holds, by campaign and revision. An assembly that
//! changed nothing is not a new revision.

use sb_js::json::{self, Object, Value};
use sb_js::number::to_number;
use sb_js::{JsError, JsString, path};
use sb_sqlite::{Connection, Db, Handle, SqliteProfile, configure_sqlite_pragmas};
use sha2::{Digest, Sha256};

use super::model::{DeliveryError, DeliveryPackage};
use super::pieces::object;

const SCHEMA_SQL: &str = "
      CREATE TABLE IF NOT EXISTS delivery_packages (
        campaign_id TEXT NOT NULL,
        revision INTEGER NOT NULL,
        task_id TEXT,
        title TEXT NOT NULL,
        campaign_state TEXT NOT NULL,
        stored_at INTEGER NOT NULL,
        document_sha256 TEXT NOT NULL,
        document_json TEXT NOT NULL,
        present INTEGER NOT NULL,
        failed INTEGER NOT NULL,
        missing INTEGER NOT NULL,
        not_measured INTEGER NOT NULL,
        piece_count INTEGER NOT NULL,
        PRIMARY KEY (campaign_id, revision)
      )
    ";

const INDEX_SQL: &str =
    "CREATE INDEX IF NOT EXISTS idx_delivery_packages_stored ON delivery_packages(stored_at DESC)";

#[derive(Clone, Debug, PartialEq)]
pub struct StoredDeliveryPackage {
    /// 1 for the first package this campaign stored, then 2, 3, …
    pub revision: f64,
    pub stored_at: f64,
    /// sha256 of the stored document.
    pub document_sha256: String,
    pub package: DeliveryPackage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeliveryCompleteness {
    pub of: f64,
    pub present: f64,
    pub failed: f64,
    pub missing: f64,
    pub not_measured: f64,
}

/// What the index shows without carrying a whole document.
#[derive(Clone, Debug, PartialEq)]
pub struct DeliveryPackageSummary {
    pub campaign_id: JsString,
    pub task_id: Option<JsString>,
    pub title: JsString,
    pub revision: f64,
    pub stored_at: f64,
    pub campaign_state: JsString,
    pub completeness: DeliveryCompleteness,
}

impl DeliveryPackageSummary {
    pub fn to_value(&self) -> Value {
        let c = &self.completeness;
        Value::Object(object(vec![
            ("campaignId", self.campaign_id.clone().into()),
            (
                "taskId",
                self.task_id.clone().map_or(Value::Undefined, Value::from),
            ),
            ("title", self.title.clone().into()),
            ("revision", self.revision.into()),
            ("storedAt", self.stored_at.into()),
            ("campaignState", self.campaign_state.clone().into()),
            (
                "completeness",
                Value::Object(object(vec![
                    ("of", c.of.into()),
                    ("present", c.present.into()),
                    ("failed", c.failed.into()),
                    ("missing", c.missing.into()),
                    ("notMeasured", c.not_measured.into()),
                ])),
            ),
        ]))
    }
}

/// What the portal is handed: the newest package in full, and the index of the rest. `note` is
/// why there is no package.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeliveryPackageView {
    pub latest: Option<DeliveryPackage>,
    pub latest_revision: Option<f64>,
    pub latest_stored_at: Option<f64>,
    pub index: Vec<DeliveryPackageSummary>,
    pub note: Option<String>,
}

impl DeliveryPackageView {
    pub fn to_value(&self) -> Value {
        let number = |v: Option<f64>| v.map_or(Value::Undefined, Value::Number);
        Value::Object(object(vec![
            (
                "latest",
                self.latest
                    .as_ref()
                    .map_or(Value::Null, DeliveryPackage::to_value),
            ),
            ("latestRevision", number(self.latest_revision)),
            ("latestStoredAt", number(self.latest_stored_at)),
            (
                "index",
                Value::Array(
                    self.index
                        .iter()
                        .map(DeliveryPackageSummary::to_value)
                        .collect(),
                ),
            ),
            (
                "note",
                self.note.as_deref().map_or(Value::Undefined, Into::into),
            ),
        ]))
    }
}

/// The text of a blob column, which a row holds as `JSON.stringify` shows a `Buffer`.
fn buffer_text(column: &Value) -> Option<String> {
    let bytes: Vec<u8> = column
        .get("data")?
        .as_array()?
        .iter()
        .filter_map(Value::as_number)
        .map(|b| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a byte
            let b = b as u8;
            b
        })
        .collect();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// `String(value)` and `Number(value)` of a column.
fn text_of(row: &Object, key: &str) -> JsString {
    match row.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => sb_js::number::number_to_string(*n).into(),
        Some(Value::Null) => "null".into(),
        other => other
            .and_then(buffer_text)
            .map_or_else(|| "undefined".into(), JsString::from),
    }
}

fn number_of(row: &Object, key: &str) -> f64 {
    match row.get(key) {
        Some(Value::Number(n)) => *n,
        Some(Value::String(s)) => to_number(&s.to_string_lossy()),
        Some(Value::Null) => 0.0,
        other => other
            .and_then(buffer_text)
            .map_or(f64::NAN, |text| to_number(&text)),
    }
}

fn to_summary(row: &Object) -> DeliveryPackageSummary {
    DeliveryPackageSummary {
        campaign_id: text_of(row, "campaign_id"),
        task_id: match row.get("task_id") {
            None | Some(Value::Null | Value::Undefined) => None,
            _ => Some(text_of(row, "task_id")),
        },
        title: text_of(row, "title"),
        revision: number_of(row, "revision"),
        stored_at: number_of(row, "stored_at"),
        campaign_state: text_of(row, "campaign_state"),
        completeness: DeliveryCompleteness {
            of: number_of(row, "piece_count"),
            present: number_of(row, "present"),
            failed: number_of(row, "failed"),
            missing: number_of(row, "missing"),
            not_measured: number_of(row, "not_measured"),
        },
    }
}

/// A document this process cannot read as a package is not one.
fn hydrate(row: &Object) -> Option<StoredDeliveryPackage> {
    let parsed = json::parse_js(&text_of(row, "document_json")).ok()?;
    let document = parsed.as_object()?.clone();
    let schema = document.get("schemaVersion").and_then(Value::as_number);
    let campaign = document.get("campaignId").and_then(Value::as_str);
    let pieces = document.get("pieces").and_then(Value::as_array);
    if schema != Some(1.0) || campaign.is_none() || pieces.is_none() {
        return None;
    }
    Some(StoredDeliveryPackage {
        revision: number_of(row, "revision"),
        stored_at: number_of(row, "stored_at"),
        document_sha256: text_of(row, "document_sha256").to_string_lossy(),
        package: DeliveryPackage::from_document(document),
    })
}

/// Two assemblies of one report: identical but for when they were assembled.
fn same_report(a: &DeliveryPackage, b: &DeliveryPackage) -> Result<bool, JsError> {
    let stamped = |package: &DeliveryPackage| {
        let mut document = package.document().clone();
        document.insert("assembledAt", Value::Number(0.0));
        json::stringify(&Value::Object(document))
    };
    Ok(stamped(a)? == stamped(b)?)
}

const SELECT_ONE: &str = "SELECT revision, stored_at, document_sha256, document_json
           FROM delivery_packages WHERE campaign_id = ?";

pub struct DeliveryPackageStore {
    db: Db,
    handle: Handle,
}

impl DeliveryPackageStore {
    pub fn new(db: &Db, db_path: &str) -> Result<Self, DeliveryError> {
        if db_path != ":memory:" {
            sb_sqlite::make_dirs(&path::dirname(db_path))?;
        }
        let handle = db.open(db_path)?;
        let (name, home) = (db_path.to_owned(), sb_sqlite::current_strada_home());
        db.with(&handle, move |c| {
            configure_sqlite_pragmas(c, &name, SqliteProfile::Identity, &home)?;
            sb_sqlite::exec(c, SCHEMA_SQL)?;
            sb_sqlite::exec(c, INDEX_SQL)
        })?;
        Ok(Self {
            db: db.clone(),
            handle,
        })
    }

    fn first(&self, sql: String, params: Vec<Value>) -> Result<Option<Object>, DeliveryError> {
        Ok(self.db.with(&self.handle, move |c: &Connection| {
            sb_sqlite::get(c, &sql, &params)
        })?)
    }

    fn summaries(
        &self,
        sql: &'static str,
        params: Vec<Value>,
    ) -> Result<Vec<DeliveryPackageSummary>, DeliveryError> {
        let rows = self
            .db
            .with(&self.handle, move |c| sb_sqlite::all(c, sql, &params))?;
        Ok(rows.iter().map(to_summary).collect())
    }

    /// Stores an assembly, and returns the row that now stands for this campaign: the newest one
    /// when the document says the same report.
    pub fn put(
        &self,
        pkg: &DeliveryPackage,
        now: Option<f64>,
    ) -> Result<StoredDeliveryPackage, DeliveryError> {
        let now = now.unwrap_or_else(sb_rt::date_now);
        let text = json::stringify(&pkg.to_value())?;
        let sha: String = Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let field = |key: &str| pkg.document().get(key).cloned().unwrap_or(Value::Undefined);
        let campaign = field("campaignId");
        let current = self.latest_bound(campaign.clone())?;
        if let Some(current) = current
            && (current.document_sha256 == sha || same_report(&current.package, pkg)?)
        {
            return Ok(current);
        }
        // Counted from the rows, not from the newest one that still parses.
        let top = self.first(
            "SELECT MAX(revision) AS revision FROM delivery_packages WHERE campaign_id = ?"
                .to_owned(),
            vec![campaign.clone()],
        )?;
        let revision = top
            .as_ref()
            .and_then(|row| row.get("revision"))
            .and_then(Value::as_number)
            .unwrap_or(0.0)
            + 1.0;
        let counted = |key: &str| {
            pkg.document()
                .get("completeness")
                .and_then(|c| c.get(key))
                .cloned()
                .unwrap_or(Value::Undefined)
        };
        let task = match field("taskId") {
            Value::Undefined => Value::Null,
            task => task,
        };
        let params = vec![
            campaign,
            Value::Number(revision),
            task,
            field("title"),
            field("campaignState"),
            Value::Number(now),
            sha.as_str().into(),
            text.as_str().into(),
            counted("present"),
            counted("failed"),
            counted("missing"),
            counted("notMeasured"),
            counted("of"),
        ];
        self.db.with(&self.handle, move |c| {
            sb_sqlite::run(
                c,
                "INSERT INTO delivery_packages (
           campaign_id, revision, task_id, title, campaign_state, stored_at, document_sha256, document_json,
           present, failed, missing, not_measured, piece_count
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &params,
            )
        })?;
        Ok(StoredDeliveryPackage {
            revision,
            stored_at: now,
            document_sha256: sha,
            package: pkg.clone(),
        })
    }

    fn latest_bound(
        &self,
        campaign: Value,
    ) -> Result<Option<StoredDeliveryPackage>, DeliveryError> {
        let row = self.first(
            format!("{SELECT_ONE} ORDER BY revision DESC LIMIT 1"),
            vec![campaign],
        )?;
        Ok(row.as_ref().and_then(hydrate))
    }

    /// The newest package for a campaign, or nothing.
    pub fn latest(
        &self,
        campaign_id: &str,
    ) -> Result<Option<StoredDeliveryPackage>, DeliveryError> {
        self.latest_bound(campaign_id.into())
    }

    /// One specific revision.
    pub fn get(
        &self,
        campaign_id: &str,
        revision: f64,
    ) -> Result<Option<StoredDeliveryPackage>, DeliveryError> {
        let row = self.first(
            format!("{SELECT_ONE} AND revision = ?"),
            vec![campaign_id.into(), Value::Number(revision)],
        )?;
        Ok(row.as_ref().and_then(hydrate))
    }

    /// Every revision this campaign has, newest first.
    pub fn history(
        &self,
        campaign_id: &str,
        limit: Option<f64>,
    ) -> Result<Vec<DeliveryPackageSummary>, DeliveryError> {
        self.summaries(
            "SELECT campaign_id, task_id, title, revision, stored_at, campaign_state, present, failed, missing, not_measured, piece_count
           FROM delivery_packages WHERE campaign_id = ? ORDER BY revision DESC LIMIT ?",
            vec![campaign_id.into(), Value::Number(limit.unwrap_or(20.0))],
        )
    }

    /// The newest package of every campaign, newest first.
    pub fn index(&self, limit: Option<f64>) -> Result<Vec<DeliveryPackageSummary>, DeliveryError> {
        self.summaries(
            "SELECT p.campaign_id, p.task_id, p.title, p.revision, p.stored_at, p.campaign_state,
                p.present, p.failed, p.missing, p.not_measured, p.piece_count
           FROM delivery_packages p
           JOIN (SELECT campaign_id, MAX(revision) AS revision FROM delivery_packages GROUP BY campaign_id) newest
             ON newest.campaign_id = p.campaign_id AND newest.revision = p.revision
          ORDER BY p.stored_at DESC LIMIT ?",
            vec![Value::Number(limit.unwrap_or(20.0))],
        )
    }

    pub fn close(&self) -> Result<(), DeliveryError> {
        Ok(self.db.close(&self.handle)?)
    }
}
