//! The identities this instance has issued (`web-identity-store.ts`).

use std::cell::RefCell;
use std::collections::HashSet;

use sb_js::json::Value;
use sb_js::{len16, trim};
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_rt::date_now;
use sb_sqlite::{Connection, Db, DbError, Handle, Param, SqliteProfile};
use sha2::{Digest, Sha256};

/// `WebIdentity`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebIdentity {
    pub profile_id: String,
    pub profile_token: String,
}

/// An identity that never sent a message and has not been presented for this long is
/// abandoned and is pruned at boot.
pub const ABANDONED_IDENTITY_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;

/// The meta key holding the instance owner's profile id.
const OWNER_KEY: &str = "owner_profile_id";

const GET: &str = "SELECT token_hash FROM web_identities WHERE profile_id = ?";
const TOMBSTONED: &str = "SELECT 1 FROM web_identity_tombstones WHERE profile_id = ?";
const COUNT_TOMBSTONES: &str = "SELECT COUNT(*) AS n FROM web_identity_tombstones";
const MARK_MESSAGED: &str =
    "UPDATE web_identities SET messaged = 1 WHERE profile_id = ? AND messaged = 0";
const MARK_SEEN: &str = "UPDATE web_identities SET last_seen_at = ? WHERE profile_id = ?";
const COUNT: &str = "SELECT COUNT(*) AS n FROM web_identities";
const GET_META: &str = "SELECT value FROM web_instance_meta WHERE key = ?";
/// DO NOTHING on conflict: ownership is claimed once.
const CLAIM_OWNER: &str = "INSERT INTO web_instance_meta (key, value, created_at) VALUES (?, ?, ?)
       ON CONFLICT(key) DO NOTHING";
const SET: &str =
    "INSERT INTO web_identities (profile_id, token_hash, created_at, updated_at, messaged)
       VALUES (?, ?, ?, ?, 0)
       ON CONFLICT(profile_id) DO UPDATE SET
         token_hash = excluded.token_hash,
         updated_at = excluded.updated_at";

const IDENTITIES_TABLE: &str = "
      CREATE TABLE IF NOT EXISTS web_identities (
        profile_id TEXT PRIMARY KEY,
        token_hash BLOB NOT NULL,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
      )
    ";
const META_TABLE: &str = "
      CREATE TABLE IF NOT EXISTS web_instance_meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL,
        created_at INTEGER NOT NULL
      )
    ";
const TOMBSTONES_TABLE: &str = "
      CREATE TABLE IF NOT EXISTS web_identity_tombstones (
        profile_id TEXT PRIMARY KEY,
        pruned_at INTEGER NOT NULL
      )
    ";

/// `randomUUID()` and `randomBytes(32)`.
pub trait IdentitySource {
    fn random_uuid(&self) -> Result<String, DbError>;
    fn random_token_bytes(&self) -> Result<[u8; 32], DbError>;
}

struct SystemRandom;

fn random<const N: usize>() -> Result<[u8; N], DbError> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes)
        .map_err(|e| DbError::Error(format!("no randomness from the system: {e}")))?;
    Ok(bytes)
}

impl IdentitySource for SystemRandom {
    fn random_uuid(&self) -> Result<String, DbError> {
        let mut b = random::<16>()?;
        b[6] = (b[6] & 0x0f) | 0x40;
        b[8] = (b[8] & 0x3f) | 0x80;
        let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
        Ok([0..8, 8..12, 12..16, 16..20, 20..32]
            .into_iter()
            .filter_map(|r| hex.get(r))
            .collect::<Vec<_>>()
            .join("-"))
    }

    fn random_token_bytes(&self) -> Result<[u8; 32], DbError> {
        random()
    }
}

/// `buffer.toString("base64url")`.
fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .zip([16, 8, 0])
            .fold(0_u32, |n, (&b, shift)| n | (u32::from(b) << shift));
        for shift in [18, 12, 6, 0].into_iter().take(chunk.len() + 1) {
            out.extend(
                ALPHABET
                    .get((n >> shift) as usize & 63)
                    .map(|&c| char::from(c)),
            );
        }
    }
    out
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn hash_token(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// The identity database. Every call is a blocking call on the database thread.
pub struct WebIdentityStore {
    db: Db,
    connection: RefCell<Option<Handle>>,
    source: Box<dyn IdentitySource>,
    db_path: String,
    abandoned_after_ms: f64,
    /// Profiles already known to have sent a message, so the hot path skips the write.
    messaged_profiles: RefCell<HashSet<String>>,
}

impl WebIdentityStore {
    /// `new WebIdentityStore(dbPath = ":memory:", abandonedAfterMs = ABANDONED_IDENTITY_MS)`.
    pub fn new(
        db: Db,
        db_path: Option<&str>,
        abandoned_after_ms: Option<f64>,
    ) -> Result<Self, DbError> {
        Self::with_source(db, db_path, abandoned_after_ms, Box::new(SystemRandom))
    }

    /// [`WebIdentityStore::new`] with the ids and tokens handed in.
    pub fn with_source(
        db: Db,
        db_path: Option<&str>,
        abandoned_after_ms: Option<f64>,
        source: Box<dyn IdentitySource>,
    ) -> Result<Self, DbError> {
        let store = Self {
            db,
            connection: RefCell::default(),
            source,
            db_path: db_path.unwrap_or(":memory:").to_owned(),
            abandoned_after_ms: abandoned_after_ms.unwrap_or(ABANDONED_IDENTITY_MS),
            messaged_profiles: RefCell::default(),
        };
        if let Err(error) = store.initialize() {
            // The caller never gets an instance to close.
            store.close()?;
            return Err(error);
        }
        Ok(store)
    }

    /// Runs `job` with the open connection.
    fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, DbError> {
        let connection = self.connection.borrow().clone();
        match &connection {
            Some(handle) => self.db.with(handle, job),
            None => Err(DbError::Type(
                "The database connection is not open".to_owned(),
            )),
        }
    }

    /// `statement.get(...params)`.
    fn get(
        &self,
        sql: &'static str,
        params: Vec<Value>,
    ) -> Result<Option<sb_js::json::Object>, DbError> {
        self.with(move |c| sb_sqlite::get(c, sql, &params))
    }

    fn run(&self, sql: &'static str, params: Vec<Value>) -> Result<(), DbError> {
        self.with(move |c| sb_sqlite::run(c, sql, &params).map(drop))
    }

    fn exec(&self, sql: &'static str) -> Result<(), DbError> {
        self.with(move |c| sb_sqlite::exec(c, sql))
    }

    fn initialize(&self) -> Result<(), DbError> {
        if self.db_path != ":memory:" {
            let dir = sb_js::path::dirname(&self.db_path);
            if !dir.is_empty() && dir != "." && !std::path::Path::new(&dir).exists() {
                sb_sqlite::make_dirs(&dir)?;
            }
        }

        *self.connection.borrow_mut() = Some(self.db.open(&self.db_path)?);
        let name = self.db_path.clone();
        let home = sb_sqlite::current_strada_home();
        self.with(move |c| {
            sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Identity, &home)
        })?;
        self.exec(IDENTITIES_TABLE)?;
        self.exec(META_TABLE)?;

        // Activity, for pruning abandoned identities. Rows that predate these columns take the
        // defaults: `messaged` 1, i.e. never pruned.
        for sql in [
            "ALTER TABLE web_identities ADD COLUMN messaged INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE web_identities ADD COLUMN last_seen_at INTEGER",
        ] {
            // Refused when the column already exists.
            let _ = self.exec(sql);
        }
        // A pruned identity leaves a tombstone: it was issued, and stays so.
        self.exec(TOMBSTONES_TABLE)?;

        for sql in [
            GET,
            TOMBSTONED,
            COUNT_TOMBSTONES,
            MARK_MESSAGED,
            MARK_SEEN,
            COUNT,
            GET_META,
            CLAIM_OWNER,
            SET,
        ] {
            self.with(move |c| sb_sqlite::check(c, sql))?;
        }

        self.adopt_established_owner()?;
        self.prune_abandoned(None)?;
        Ok(())
    }

    /// Prunes identities that never sent a message and were not presented for the configured
    /// time, keeping a tombstone for each. The owner is never pruned. Returns how many.
    pub fn prune_abandoned(&self, now: Option<f64>) -> Result<f64, DbError> {
        let now = now.unwrap_or_else(date_now);
        let cutoff = now - self.abandoned_after_ms;
        let owner = self.owner_profile_id()?.unwrap_or_default();
        let logger = get_logger_safe();
        let pruned = self.with(move |c| {
            // `db.transaction(...)`.
            sb_sqlite::exec(c, "BEGIN")?;
            let done = prune(c, cutoff, &owner, now).and_then(|stale| {
                if stale > 0 {
                    let meta: Meta = [("count", MetaValue::from(stale as f64))]
                        .into_iter()
                        .collect();
                    logger
                        .info("[WebIdentityStore] pruned abandoned identities", Some(meta))
                        .map_err(|e| DbError::Error(e.message))?;
                }
                sb_sqlite::exec(c, "COMMIT")?;
                Ok(stale as f64)
            });
            if done.is_err() && !c.is_autocommit() {
                sb_sqlite::exec(c, "ROLLBACK")?;
            }
            done
        });
        match pruned {
            Ok(count) => Ok(count),
            Err(error) => {
                let meta: Meta = [("error", MetaValue::from(error.message()))]
                    .into_iter()
                    .collect();
                get_logger_safe()
                    .warn(
                        "[WebIdentityStore] pruning abandoned identities failed",
                        Some(meta),
                    )
                    .map_err(|e| DbError::Error(e.message))?;
                Ok(0.0)
            }
        }
    }

    /// Records that the profile sent a message: it is no longer prunable.
    pub fn mark_messaged(&self, profile_id: &str) -> Result<(), DbError> {
        let normalized = trim(profile_id);
        if normalized.is_empty() || self.messaged_profiles.borrow().contains(normalized) {
            return Ok(());
        }
        self.run(MARK_MESSAGED, vec![text(normalized)])?;
        self.messaged_profiles
            .borrow_mut()
            .insert(normalized.to_owned());
        Ok(())
    }

    /// Records that the profile was presented and verified now.
    pub fn mark_seen(&self, profile_id: &str, now: Option<f64>) -> Result<(), DbError> {
        let now = now.unwrap_or_else(date_now);
        let normalized = trim(profile_id);
        if normalized.is_empty() {
            return Ok(());
        }
        self.run(MARK_SEEN, vec![Value::Number(now), text(normalized)])
    }

    /// A database that served a portal before the owner was recorded keeps its owner: the
    /// first identity it issued.
    fn adopt_established_owner(&self) -> Result<(), DbError> {
        if self.owner_profile_id()?.is_some() {
            return Ok(());
        }
        let row = self.get(
            "SELECT profile_id FROM web_identities ORDER BY created_at ASC, rowid ASC LIMIT 1",
            Vec::new(),
        )?;
        let Some(first) = row
            .as_ref()
            .and_then(|row| row.get("profile_id"))
            .and_then(Value::as_str)
            .map(|id| id.to_string_lossy())
            .filter(|id| !id.is_empty())
        else {
            return Ok(());
        };
        self.claim(&first)
    }

    fn claim(&self, profile_id: &str) -> Result<(), DbError> {
        self.run(
            CLAIM_OWNER,
            vec![text(OWNER_KEY), text(profile_id), Value::Number(date_now())],
        )
    }

    pub fn issue(&self, preferred_profile_id: Option<&str>) -> Result<WebIdentity, DbError> {
        let preferred = preferred_profile_id.map(trim).filter(|p| !p.is_empty());
        // A pruned id is never handed out again.
        let profile_id = match preferred {
            Some(preferred) if self.get(TOMBSTONED, vec![text(preferred)])?.is_none() => {
                preferred.to_owned()
            }
            _ => self.source.random_uuid()?,
        };
        let profile_token = base64url(&self.source.random_token_bytes()?);
        let now = date_now();

        let hash = hash_token(&profile_token);
        let id = text(&profile_id);
        self.with(move |c| {
            let now = Value::Number(now);
            sb_sqlite::run_bound(
                c,
                SET,
                &[
                    Param::Value(&id),
                    Param::Blob(&hash),
                    Param::Value(&now),
                    Param::Value(&now),
                ],
            )
            .map(drop)
        })?;
        // The first identity this instance ever issues is the instance owner.
        self.claim_owner(&profile_id)?;
        Ok(WebIdentity {
            profile_id,
            profile_token,
        })
    }

    /// Records the profile as the owner only if none is recorded; returns the owner in force.
    pub fn claim_owner(&self, profile_id: &str) -> Result<Option<String>, DbError> {
        let normalized = trim(profile_id);
        if normalized.is_empty() {
            return self.owner_profile_id();
        }
        self.claim(normalized)?;
        self.owner_profile_id()
    }

    /// Hands ownership to a live identity this instance issued; anything else changes nothing.
    /// Returns the owner in force.
    pub fn reassign_owner(&self, profile_id: &str) -> Result<Option<String>, DbError> {
        let normalized = trim(profile_id);
        if normalized.is_empty() || self.get(GET, vec![text(normalized)])?.is_none() {
            let value = if normalized.is_empty() {
                MetaValue::from(Value::Null)
            } else {
                MetaValue::from(normalized)
            };
            let meta: Meta = [("profileId", value)].into_iter().collect();
            get_logger_safe()
                .warn(
                    "[WebIdentityStore] owner reassignment refused: not an identity this instance issued",
                    Some(meta),
                )
                .map_err(|e| DbError::Error(e.message))?;
            return self.owner_profile_id();
        }
        self.run(
            "INSERT INTO web_instance_meta (key, value, created_at) VALUES (?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            vec![text(OWNER_KEY), text(normalized), Value::Number(date_now())],
        )?;
        let meta: Meta = [("ownerProfileId", MetaValue::from(normalized))]
            .into_iter()
            .collect();
        get_logger_safe()
            .warn(
                "[WebIdentityStore] the instance owner was reassigned",
                Some(meta),
            )
            .map_err(|e| DbError::Error(e.message))?;
        self.owner_profile_id()
    }

    /// The instance owner's profile id; `None` on an instance that has issued none.
    pub fn owner_profile_id(&self) -> Result<Option<String>, DbError> {
        let row = self.get(GET_META, vec![text(OWNER_KEY)])?;
        Ok(row
            .and_then(|row| row.get("value").cloned())
            .map(|value| match &value {
                Value::String(s) => s.to_string_lossy(),
                _ => String::new(),
            }))
    }

    /// True when the profile is the instance owner.
    pub fn is_owner(&self, profile_id: Option<&str>) -> Result<bool, DbError> {
        let owner = self.owner_profile_id()?;
        Ok(match (owner, profile_id) {
            (Some(owner), Some(id)) => trim(id) == owner,
            _ => false,
        })
    }

    /// How many identities this instance has ever issued, pruned ones included.
    pub fn count(&self) -> Result<f64, DbError> {
        let n = |row: Option<sb_js::json::Object>| {
            row.as_ref()
                .and_then(|row| row.get("n"))
                .and_then(number)
                .unwrap_or(0.0)
        };
        let live = n(self.get(COUNT, Vec::new())?);
        let pruned = n(self.get(COUNT_TOMBSTONES, Vec::new())?);
        Ok(live + pruned)
    }

    /// True if the profile was issued here, pruned since or not.
    pub fn has(&self, profile_id: &str) -> Result<bool, DbError> {
        let normalized = trim(profile_id);
        if normalized.is_empty() {
            return Ok(false);
        }
        Ok(self.get(GET, vec![text(normalized)])?.is_some()
            || self.get(TOMBSTONED, vec![text(normalized)])?.is_some())
    }

    pub fn verify(&self, profile_id: &str, profile_token: &str) -> Result<bool, DbError> {
        let id = trim(profile_id);
        let token = trim(profile_token);
        if id.is_empty() || token.is_empty() {
            return Ok(false);
        }
        let Some(row) = self.get(GET, vec![text(id)])? else {
            return Ok(false);
        };
        let expected: Vec<u8> = match row.get("token_hash") {
            // A blob, as `column` shows a `Buffer`.
            Some(Value::Object(buffer)) => match buffer.get("data") {
                Some(Value::Array(bytes)) => bytes
                    .iter()
                    .filter_map(number)
                    .map(|b| b as u8)
                    .collect(),
                _ => return Ok(false),
            },
            // Text of the digest's length reaches `timingSafeEqual`, which takes no string.
            Some(Value::String(s)) if len16(&s.to_string_lossy()) == 32 => {
                return Err(DbError::Type(
                    "The \"buf1\" argument must be an instance of ArrayBuffer, Buffer, TypedArray, or DataView."
                        .to_owned(),
                ));
            }
            _ => return Ok(false),
        };
        let actual = hash_token(token);
        if expected.len() != actual.len() {
            return Ok(false);
        }
        // `timingSafeEqual`.
        let differences = expected
            .iter()
            .zip(actual)
            .fold(0_u8, |seen, (a, b)| seen | (a ^ b));
        Ok(std::hint::black_box(differences) == 0)
    }

    pub fn close(&self) -> Result<(), DbError> {
        let connection = self.connection.borrow_mut().take();
        if let Some(handle) = connection {
            self.db.close(&handle)?;
        }
        Ok(())
    }
}

/// The body of the pruning transaction.
fn prune(c: &Connection, cutoff: f64, owner: &str, now: f64) -> Result<usize, DbError> {
    let stale = sb_sqlite::all(
        c,
        "SELECT profile_id FROM web_identities
           WHERE messaged = 0 AND COALESCE(last_seen_at, updated_at) < ? AND profile_id != ?",
        &[Value::Number(cutoff), text(owner)],
    )?;
    let bury =
        "INSERT OR IGNORE INTO web_identity_tombstones (profile_id, pruned_at) VALUES (?, ?)";
    let remove = "DELETE FROM web_identities WHERE profile_id = ?";
    sb_sqlite::check(c, bury)?;
    sb_sqlite::check(c, remove)?;
    for row in &stale {
        let id = row.get("profile_id").cloned().unwrap_or(Value::Null);
        sb_sqlite::run(c, bury, &[id.clone(), Value::Number(now)])?;
        sb_sqlite::run(c, remove, &[id])?;
    }
    Ok(stale.len())
}
