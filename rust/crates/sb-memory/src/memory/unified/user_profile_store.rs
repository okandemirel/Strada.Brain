//! `memory/unified/user-profile-store.ts`: per-user profiles in SQLite.

use sb_contracts::LocalFuture;
use sb_js::json::{self, Object, Value};
use sb_rt::{start, yield_now};
use sb_sqlite::{Db, Handle};

use super::StoreError;
use super::ids::{hex, random_bytes};

#[derive(Clone, Debug, PartialEq)]
pub struct UserProfile {
    pub chat_id: String,
    pub display_name: Option<String>,
    pub language: String,
    pub timezone: Option<String>,
    pub active_persona: String,
    /// The stored JSON: an object, unless something else wrote the row.
    pub preferences: Value,
    pub context_summary: Option<String>,
    pub last_topics: Value,
    pub first_seen_at: f64,
    pub last_seen_at: f64,
}

/// The fields `upsertProfile` may change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfileUpdates {
    pub display_name: Option<String>,
    pub language: Option<String>,
    pub timezone: Option<String>,
    pub active_persona: Option<String>,
    pub preferences: Option<Value>,
    pub context_summary: Option<String>,
    pub last_topics: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutonomousDefaultOptions {
    pub enabled: bool,
    pub hours: f64,
    pub now: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AutonomousState {
    pub enabled: bool,
    pub expires_at: Option<f64>,
    pub remaining_ms: Option<f64>,
}

/// One channel identity of a unified user.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkedIdentity {
    pub id: String,
    pub channel_type: String,
    pub channel_user_id: String,
    pub display_name: Option<String>,
    pub confirmed: f64,
    pub created_at: f64,
}

pub type StateFuture = LocalFuture<'static, Result<AutonomousState, StoreError>>;
pub type SetFuture = LocalFuture<'static, Result<(), StoreError>>;

/// What [`resolve_autonomous_mode_with_default`] asks of a store. A call does its work up to
/// the first wait, as calling an async method does.
pub trait AutonomousModeStore {
    /// `None` when the store has no `getProfile`.
    fn get_profile(&self, _chat_id: &str) -> Option<Result<Option<UserProfile>, StoreError>> {
        None
    }
    fn set_autonomous_mode(
        &self,
        chat_id: &str,
        enabled: bool,
        expires_at: Option<f64>,
    ) -> SetFuture;
    fn is_autonomous_mode(&self, chat_id: &str) -> StateFuture;
}

const MIN_HOURS: f64 = 1.0;
const MAX_HOURS: f64 = 168.0;
const FALLBACK_HOURS: f64 = 24.0;

fn sanitize_hours(hours: f64) -> f64 {
    if !hours.is_finite() {
        return FALLBACK_HOURS;
    }
    hours.trunc().clamp(MIN_HOURS, MAX_HOURS)
}

/// `profile?.preferences ?? {}`, for reading a member.
fn preference<'a>(preferences: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    preferences.and_then(Value::as_object)?.get(name)
}

/// Gives a chat that never chose the default autonomous mode, then reads the mode.
pub async fn resolve_autonomous_mode_with_default(
    store: &dyn AutonomousModeStore,
    chat_id: &str,
    defaults: Option<AutonomousDefaultOptions>,
) -> Result<AutonomousState, StoreError> {
    if let Some(profile) = store.get_profile(chat_id) {
        let profile = profile?;
        let chosen = preference(profile.as_ref().map(|p| &p.preferences), "autonomousMode");
        if chosen.is_none()
            && let Some(defaults) = defaults.filter(|d| d.enabled)
        {
            let hours = sanitize_hours(defaults.hours);
            let now = defaults.now.unwrap_or_else(sb_rt::date_now);
            let set = store.set_autonomous_mode(chat_id, true, Some(now + hours * 3_600_000.0));
            start(set).await?;
        }
    }
    // `return store.isAutonomousMode(...)`: the call now, then the two ticks in which an async
    // function takes over the promise it returns.
    let pending = start(store.is_autonomous_mode(chat_id));
    yield_now().await;
    pending.await
}

const USER_PROFILES_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS user_profiles (
  chat_id         TEXT PRIMARY KEY,
  display_name    TEXT,
  language        TEXT DEFAULT 'en',
  timezone        TEXT,
  active_persona  TEXT DEFAULT 'default',
  preferences     TEXT DEFAULT '{}',
  context_summary TEXT,
  last_topics     TEXT DEFAULT '[]',
  first_seen_at   INTEGER NOT NULL,
  last_seen_at    INTEGER NOT NULL,
  updated_at      INTEGER NOT NULL
);
";

const IDENTITY_LINKS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS identity_links (
  id TEXT PRIMARY KEY,
  unified_user_id TEXT NOT NULL,
  channel_type TEXT NOT NULL,
  channel_user_id TEXT NOT NULL,
  display_name TEXT,
  confirmed INTEGER DEFAULT 0,
  created_at INTEGER NOT NULL,
  UNIQUE(channel_type, channel_user_id)
);
CREATE INDEX IF NOT EXISTS idx_identity_links_unified ON identity_links(unified_user_id);
";

const GET: &str = "SELECT * FROM user_profiles WHERE chat_id = ?";

// The original names its parameters; here they are numbered, in the order of the first use.
const UPSERT: &str = "
      INSERT INTO user_profiles (
        chat_id, display_name, language, timezone,
        active_persona, preferences, context_summary, last_topics,
        first_seen_at, last_seen_at, updated_at
      ) VALUES (
        ?1, ?2,
        COALESCE(?3, 'en'),
        ?4,
        COALESCE(?5, 'default'),
        COALESCE(?6, '{}'),
        ?7,
        COALESCE(?8, '[]'),
        ?9, ?9, ?9
      )
      ON CONFLICT(chat_id) DO UPDATE SET
        display_name    = COALESCE(?2, user_profiles.display_name),
        language        = COALESCE(?3, user_profiles.language),
        timezone        = COALESCE(?4, user_profiles.timezone),
        active_persona  = COALESCE(?5, user_profiles.active_persona),
        preferences     = COALESCE(?6, user_profiles.preferences),
        context_summary = COALESCE(?7, user_profiles.context_summary),
        last_topics     = COALESCE(?8, user_profiles.last_topics),
        last_seen_at    = ?9,
        updated_at      = ?9
    ";

const SET_PERSONA: &str = "
      INSERT INTO user_profiles (
        chat_id, active_persona,
        first_seen_at, last_seen_at, updated_at
      ) VALUES (
        ?1, ?2,
        ?3, ?3, ?3
      )
      ON CONFLICT(chat_id) DO UPDATE SET
        active_persona = ?2,
        last_seen_at   = ?3,
        updated_at     = ?3
    ";

const UPDATE_CONTEXT: &str = "
      INSERT INTO user_profiles (
        chat_id, context_summary, last_topics,
        first_seen_at, last_seen_at, updated_at
      ) VALUES (
        ?1, ?2, ?3,
        ?4, ?4, ?4
      )
      ON CONFLICT(chat_id) DO UPDATE SET
        context_summary = ?2,
        last_topics     = ?3,
        last_seen_at    = ?4,
        updated_at      = ?4
    ";

const TOUCH: &str = "
      INSERT INTO user_profiles (
        chat_id,
        first_seen_at, last_seen_at, updated_at
      ) VALUES (
        ?1,
        ?2, ?2, ?2
      )
      ON CONFLICT(chat_id) DO UPDATE SET
        last_seen_at = ?2,
        updated_at   = ?2
    ";

fn text(row: &Object, column: &str) -> Option<String> {
    row.get(column)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

fn number(row: &Object, column: &str) -> f64 {
    row.get(column)
        .and_then(Value::as_number)
        .unwrap_or(f64::NAN)
}

fn parsed(row: &Object, column: &str) -> Result<Value, StoreError> {
    match row.get(column) {
        Some(Value::String(s)) => Ok(json::parse_js(s)?),
        Some(other) => Ok(other.clone()),
        None => Ok(Value::Undefined),
    }
}

fn row_to_profile(row: &Object) -> Result<UserProfile, StoreError> {
    Ok(UserProfile {
        chat_id: text(row, "chat_id").unwrap_or_default(),
        language: text(row, "language").unwrap_or_default(),
        active_persona: text(row, "active_persona").unwrap_or_default(),
        preferences: parsed(row, "preferences")?,
        last_topics: parsed(row, "last_topics")?,
        first_seen_at: number(row, "first_seen_at"),
        last_seen_at: number(row, "last_seen_at"),
        display_name: text(row, "display_name"),
        timezone: text(row, "timezone"),
        context_summary: text(row, "context_summary"),
    })
}

fn optional(text: Option<&String>) -> Value {
    text.map_or(Value::Null, |s| Value::from(s.as_str()))
}

fn json_of(value: Option<&Value>) -> Result<Value, StoreError> {
    Ok(match value {
        Some(value) => Value::from(json::stringify(value)?),
        None => Value::Null,
    })
}

/// `{ ...preferences }` of a truthy value.
fn spread(preferences: Option<&Value>) -> Object {
    match preferences {
        Some(Value::Object(object)) => object.clone(),
        Some(Value::Array(items)) => {
            let mut out = Object::new();
            for (i, item) in items.iter().enumerate() {
                out.insert(i.to_string().as_str(), item.clone());
            }
            out
        }
        Some(Value::String(s)) => {
            let mut out = Object::new();
            for (i, unit) in s.units().iter().enumerate() {
                out.insert(
                    i.to_string().as_str(),
                    Value::String(sb_js::JsString::from_units(vec![*unit])),
                );
            }
            out
        }
        _ => Object::new(),
    }
}

/// A handle; clones are one store.
#[derive(Clone)]
pub struct UserProfileStore {
    db: Db,
    handle: Handle,
}

impl UserProfileStore {
    pub fn new(db: Db, handle: Handle) -> Result<Self, StoreError> {
        db.with(&handle, |c| {
            sb_sqlite::exec(c, USER_PROFILES_SCHEMA)?;
            sb_sqlite::exec(c, IDENTITY_LINKS_SCHEMA)?;
            for sql in [GET, UPSERT, SET_PERSONA, UPDATE_CONTEXT, TOUCH] {
                sb_sqlite::check(c, sql)?;
            }
            Ok(())
        })?;
        Ok(UserProfileStore { db, handle })
    }

    fn run(&self, sql: &'static str, params: Vec<Value>) -> Result<(), StoreError> {
        self.db.with(&self.handle, move |c| {
            sb_sqlite::run(c, sql, &params).map(drop)
        })?;
        Ok(())
    }

    pub fn get_profile(&self, chat_id: &str) -> Result<Option<UserProfile>, StoreError> {
        let params = [Value::from(chat_id)];
        let row = self
            .db
            .with(&self.handle, move |c| sb_sqlite::get(c, GET, &params))?;
        row.as_ref().map(row_to_profile).transpose()
    }

    /// Creates or changes a profile; a field not given keeps its value.
    pub fn upsert_profile(
        &self,
        chat_id: &str,
        updates: &ProfileUpdates,
    ) -> Result<UserProfile, StoreError> {
        let now = sb_rt::date_now();
        self.run(
            UPSERT,
            vec![
                Value::from(chat_id),
                optional(updates.display_name.as_ref()),
                optional(updates.language.as_ref()),
                optional(updates.timezone.as_ref()),
                optional(updates.active_persona.as_ref()),
                json_of(updates.preferences.as_ref())?,
                optional(updates.context_summary.as_ref()),
                json_of(updates.last_topics.as_ref())?,
                Value::Number(now),
            ],
        )?;
        self.get_profile(chat_id)?.ok_or_else(|| {
            StoreError::Db(sb_sqlite::DbError::Error(
                "the written row is gone".to_owned(),
            ))
        })
    }

    pub fn set_active_persona(&self, chat_id: &str, persona: &str) -> Result<(), StoreError> {
        let now = sb_rt::date_now();
        self.run(
            SET_PERSONA,
            vec![
                Value::from(chat_id),
                Value::from(persona),
                Value::Number(now),
            ],
        )
    }

    pub fn update_context_summary(
        &self,
        chat_id: &str,
        summary: &str,
        topics: &[String],
    ) -> Result<(), StoreError> {
        let now = sb_rt::date_now();
        let topics = Value::Array(topics.iter().map(|t| Value::from(t.as_str())).collect());
        self.run(
            UPDATE_CONTEXT,
            vec![
                Value::from(chat_id),
                Value::from(summary),
                json_of(Some(&topics))?,
                Value::Number(now),
            ],
        )
    }

    pub fn touch_last_seen(&self, chat_id: &str) -> Result<(), StoreError> {
        let now = sb_rt::date_now();
        self.run(TOUCH, vec![Value::from(chat_id), Value::Number(now)])
    }

    fn write_autonomous_mode(
        &self,
        chat_id: &str,
        enabled: bool,
        expires_at: Option<f64>,
    ) -> Result<(), StoreError> {
        let profile = self.get_profile(chat_id)?;
        let mut preferences = spread(profile.as_ref().map(|p| &p.preferences));
        preferences.insert("autonomousMode", Value::Bool(enabled));
        match expires_at {
            Some(at) if enabled => {
                preferences.insert("autonomousExpiresAt", Value::Number(at));
            }
            _ => {
                preferences.remove("autonomousExpiresAt");
            }
        }
        self.upsert_profile(
            chat_id,
            &ProfileUpdates {
                preferences: Some(Value::Object(preferences)),
                ..ProfileUpdates::default()
            },
        )?;
        Ok(())
    }

    /// Turns autonomous mode on, with an optional end, or off.
    pub fn set_autonomous_mode(
        &self,
        chat_id: &str,
        enabled: bool,
        expires_at: Option<f64>,
    ) -> SetFuture {
        let written = self.write_autonomous_mode(chat_id, enabled, expires_at);
        Box::pin(std::future::ready(written))
    }

    /// Whether autonomous mode is on. A mode past its end is turned off and written.
    pub fn is_autonomous_mode(&self, chat_id: &str) -> StateFuture {
        let done = |state| -> StateFuture { Box::pin(std::future::ready(state)) };
        let profile = match self.get_profile(chat_id) {
            Ok(profile) => profile,
            Err(error) => return done(Err(error)),
        };
        let preferences = profile.as_ref().map(|p| &p.preferences);
        if preference(preferences, "autonomousMode") != Some(&Value::Bool(true)) {
            return done(Ok(AutonomousState::default()));
        }
        let expires_at = preference(preferences, "autonomousExpiresAt").and_then(Value::as_number);
        let Some(expires_at) = expires_at else {
            return done(Ok(AutonomousState {
                enabled: true,
                ..AutonomousState::default()
            }));
        };
        let remaining_ms = expires_at - sb_rt::date_now();
        if remaining_ms <= 0.0 {
            let turned_off = self.set_autonomous_mode(chat_id, false, None);
            return Box::pin(async move {
                start(turned_off).await?;
                Ok(AutonomousState::default())
            });
        }
        done(Ok(AutonomousState {
            enabled: true,
            expires_at: Some(expires_at),
            remaining_ms: Some(remaining_ms),
        }))
    }

    /// Links a channel identity to a unified user, unconfirmed.
    pub fn link_identity(
        &self,
        unified_user_id: &str,
        channel_type: &str,
        channel_user_id: &str,
        display_name: Option<&str>,
    ) -> Result<(), StoreError> {
        let at = sb_rt::date_now();
        let mut bytes = [0_u8; 4];
        random_bytes(&mut bytes).map_err(|e| StoreError::Random(e.to_string()))?;
        let id = format!(
            "idlink_{}_{}",
            sb_js::number::number_to_string(at),
            hex(&bytes)
        );
        self.run(
            "
      INSERT INTO identity_links (id, unified_user_id, channel_type, channel_user_id, display_name, confirmed, created_at)
      VALUES (?, ?, ?, ?, ?, 0, ?)
    ",
            vec![
                Value::from(id),
                Value::from(unified_user_id),
                Value::from(channel_type),
                Value::from(channel_user_id),
                display_name.map_or(Value::Null, Value::from),
                Value::Number(sb_rt::date_now()),
            ],
        )
    }

    /// The unified user of a confirmed link.
    pub fn resolve_linked_identity(
        &self,
        channel_type: &str,
        channel_user_id: &str,
    ) -> Result<Option<String>, StoreError> {
        let params = [Value::from(channel_type), Value::from(channel_user_id)];
        let row = self.db.with(&self.handle, move |c| {
            sb_sqlite::get(
                c,
                "SELECT unified_user_id FROM identity_links WHERE channel_type = ? AND channel_user_id = ? AND confirmed = 1",
                &params,
            )
        })?;
        Ok(row.and_then(|r| text(&r, "unified_user_id")))
    }

    /// Every channel identity of a unified user, oldest first.
    pub fn get_linked_identities(
        &self,
        unified_user_id: &str,
    ) -> Result<Vec<LinkedIdentity>, StoreError> {
        let params = [Value::from(unified_user_id)];
        let rows = self.db.with(&self.handle, move |c| {
            sb_sqlite::all(
                c,
                "SELECT id, channel_type as channelType, channel_user_id as channelUserId, display_name as displayName, confirmed, created_at as createdAt FROM identity_links WHERE unified_user_id = ? ORDER BY created_at",
                &params,
            )
        })?;
        Ok(rows
            .iter()
            .map(|row| LinkedIdentity {
                id: text(row, "id").unwrap_or_default(),
                channel_type: text(row, "channelType").unwrap_or_default(),
                channel_user_id: text(row, "channelUserId").unwrap_or_default(),
                display_name: text(row, "displayName"),
                confirmed: number(row, "confirmed"),
                created_at: number(row, "createdAt"),
            })
            .collect())
    }

    pub fn confirm_identity_link(&self, id: &str) -> Result<(), StoreError> {
        self.run(
            "UPDATE identity_links SET confirmed = 1 WHERE id = ?",
            vec![Value::from(id)],
        )
    }
}

impl AutonomousModeStore for UserProfileStore {
    fn get_profile(&self, chat_id: &str) -> Option<Result<Option<UserProfile>, StoreError>> {
        Some(UserProfileStore::get_profile(self, chat_id))
    }

    fn set_autonomous_mode(
        &self,
        chat_id: &str,
        enabled: bool,
        expires_at: Option<f64>,
    ) -> SetFuture {
        UserProfileStore::set_autonomous_mode(self, chat_id, enabled, expires_at)
    }

    fn is_autonomous_mode(&self, chat_id: &str) -> StateFuture {
        UserProfileStore::is_autonomous_mode(self, chat_id)
    }
}

impl sb_contracts::agents::tools::tool_core_interface::UserProfileStoreLike for UserProfileStore {
    fn set_active_persona(
        &self,
        chat_id: &str,
        persona: &str,
    ) -> Result<(), sb_contracts::AppError> {
        UserProfileStore::set_active_persona(self, chat_id, persona).map_err(|error| {
            let mut thrown = sb_contracts::AppError::new(error.to_string());
            thrown.name = error.name().to_owned();
            thrown
        })
    }
}
