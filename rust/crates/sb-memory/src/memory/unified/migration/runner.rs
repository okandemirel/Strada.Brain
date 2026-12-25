//! `MemoryMigrator` and `runAutomaticMigration`.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::memory::unified::unified_memory_interface::MigrationStatus;
use sb_js::json::Value;
use sb_js::{JsString, sort_by};
use sb_log::{MetaValue, log};
use sb_rt::{start, yield_now};

use super::super::agentdb_retrieval::slice_to;
use super::super::agentdb_sqlite::numeric;
use super::entry_mapper::{analysis_entry, legacy_entry, text_index};
use super::legacy_format::{MIGRATION_MARKER, MIGRATION_PROGRESS, read_json};
use super::migration_ledger::{
    Marker, ids_covered_by_marker, read_migrated_ids, write_marker_file, write_migrated_ids,
};
use super::{DEFAULT_MAX_ENTRIES, MigrationConfig};
use crate::memory::js_values::{date_time, member, template, type_error};
use crate::memory::node_files;
use crate::memory::text_index::TextIndex;

/// What `getMigrationPreview` gives.
#[derive(Clone, Debug, PartialEq)]
pub struct MigrationPreview {
    pub can_migrate: bool,
    /// `data.entries.length`, whatever that is.
    pub entry_count: Value,
    pub has_analysis_cache: bool,
    pub estimated_size_bytes: f64,
}

struct State {
    status: MigrationStatus,
    /// Every id in `memory.json` as this run read it; the marker records them.
    source_ids: Vec<Value>,
}

struct Inner {
    config: MigrationConfig,
    state: RefCell<State>,
}

/// `MemoryMigrator`. A clone is the same migrator.
#[derive(Clone)]
pub struct MemoryMigrator(Rc<Inner>);

impl MemoryMigrator {
    pub fn new(config: MigrationConfig) -> Self {
        let status = MigrationStatus {
            version: 2.0,
            is_complete: false,
            source_system: "file-memory-tfidf".to_owned(),
            entries_migrated: 0.0,
            entries_failed: 0.0,
            started_at: sb_rt::date_now(),
            completed_at: None,
            errors: Vec::new(),
        };
        MemoryMigrator(Rc::new(Inner {
            config,
            state: RefCell::new(State {
                status,
                source_ids: Vec::new(),
            }),
        }))
    }

    fn source_path(&self) -> &str {
        &self.0.config.source_path
    }

    fn max_entries(&self) -> f64 {
        self.0.config.max_entries.unwrap_or(DEFAULT_MAX_ENTRIES)
    }

    /// The current status.
    pub fn get_status(&self) -> MigrationStatus {
        self.0.state.borrow().status.clone()
    }

    /// Runs the migration. A failure is in the status and no error.
    pub async fn migrate(&self) -> MigrationStatus {
        log!(
            Info,
            "[MemoryMigrator] Starting migration",
            "sourcePath" => self.source_path(),
            "dryRun" => false
        );

        // The source count, for the count validation.
        let preview = Self::get_migration_preview(self.source_path());
        let expected = preview.entry_count;
        // A marker means an earlier clean run imported the analysis cache.
        let earlier_run_completed =
            node_files::exists(&node_files::join(self.source_path(), MIGRATION_MARKER));

        if let Err(error) = self.run(&expected, earlier_run_completed).await {
            log!(
                Error,
                "[MemoryMigrator] Migration failed",
                "error" => error.message.as_str()
            );
            self.0
                .state
                .borrow_mut()
                .status
                .errors
                .push(error.message.into());
        }
        self.get_status()
    }

    async fn run(&self, expected: &Value, earlier_run_completed: bool) -> Result<(), AppError> {
        let this = self.clone();
        start(async move { this.migrate_memory_entries().await }).await?;
        if !earlier_run_completed {
            let this = self.clone();
            start(async move { this.migrate_analysis_cache().await }).await?;
        }

        // Migrated and failed should add up to the source count.
        let (migrated, failed) = {
            let state = self.0.state.borrow();
            (state.status.entries_migrated, state.status.entries_failed)
        };
        let actual = migrated + failed;
        let expected = expected.as_number().unwrap_or(f64::NAN);
        if expected > 0.0 && actual != expected {
            // A migration cut off at the capacity is no mismatch.
            let max = self.max_entries();
            let effective = if max.is_nan() { max } else { expected.min(max) };
            if actual != effective {
                let message = format!(
                    "Count validation failed: expected {} entries (migrated+failed), got {}",
                    sb_js::number::number_to_string(effective),
                    sb_js::number::number_to_string(actual)
                );
                log!(Error, format!("[MemoryMigrator] {message}"));
                self.0.state.borrow_mut().status.errors.push(message.into());
            }
        }

        {
            let mut state = self.0.state.borrow_mut();
            state.status.is_complete = true;
            state.status.completed_at = Some(sb_rt::date_now());
        }

        // The marker is written for a clean run only: with failures it would end every retry.
        if failed > 0.0 {
            log!(
                Warn,
                "[MemoryMigrator] Migration had failures; marker not written so the next start retries",
                "entriesFailed" => failed
            );
        } else {
            self.write_marker();
            remove_progress(&node_files::join(self.source_path(), MIGRATION_PROGRESS))?;
        }

        log!(
            Info,
            "[MemoryMigrator] Migration complete",
            "entriesMigrated" => migrated,
            "entriesFailed" => failed
        );
        Ok(())
    }

    fn write_marker(&self) {
        let state = self.0.state.borrow();
        write_marker_file(
            self.source_path(),
            &Marker {
                entries_migrated: state.status.entries_migrated,
                entries_failed: state.status.entries_failed,
                source_system: &state.status.source_system,
                version: state.status.version,
                handled_ids: &state.source_ids,
            },
        );
    }

    async fn migrate_memory_entries(&self) -> Result<(), AppError> {
        let memory_path = node_files::join(self.source_path(), "memory.json");
        if !node_files::exists(&memory_path) {
            log!(
                Warn,
                "[MemoryMigrator] No legacy memory file found",
                "memoryPath" => memory_path.as_str()
            );
            return Ok(());
        }

        let data = read_json(&memory_path)?;
        let version = member(&data, "version")?;
        if version != Value::Number(1.0) {
            return Err(AppError::new(format!(
                "Unsupported memory version: {}",
                template(&version)?
            )));
        }

        let entries = member(&data, "entries")?;
        let length = member(&entries, "length")?;
        log!(
            Info,
            "[MemoryMigrator] Found legacy memory entries",
            "count" => MetaValue::from(length.clone())
        );

        let max = self.max_entries();
        let over = numeric(&length) > max;
        let chosen = if over {
            log!(
                Warn,
                "[MemoryMigrator] Entry count exceeds capacity, truncating",
                "sourceCount" => MetaValue::from(length.clone()),
                "maxEntries" => max
            );
            Some(newest(&entries, max)?)
        } else {
            None
        };

        // The TF-IDF index, for the importance of each entry.
        let index = text_index(&member(&data, "index")?)?;

        // Entries a partial run stored and those an earlier clean run's marker covers are
        // skipped.
        let Value::Array(entries) = &entries else {
            return Err(type_error("legacyData.entries.map is not a function"));
        };
        let mut ids = Vec::with_capacity(entries.len());
        for entry in entries {
            ids.push(member(entry, "id")?);
        }
        self.0.state.borrow_mut().source_ids = ids;
        let mut migrated_ids = read_migrated_ids(self.source_path());
        if let Some(covered) = ids_covered_by_marker(self.source_path(), entries)? {
            migrated_ids.add_all(covered);
        }

        let chosen = chosen.unwrap_or_else(|| (0..entries.len()).collect());
        let index = Rc::new(index);
        for place in chosen {
            let Some(entry) = entries.get(place) else {
                continue;
            };
            let id = member(entry, "id")?;
            if migrated_ids.has(&id, place) {
                self.0.state.borrow_mut().status.entries_migrated += 1.0;
                continue;
            }
            let (this, legacy, index) = (self.clone(), entry.clone(), index.clone());
            let stored = start(async move { this.migrate_single_entry(legacy, index).await }).await;
            match stored {
                Ok(()) => {
                    self.0.state.borrow_mut().status.entries_migrated += 1.0;
                    migrated_ids.add(&id, place);
                }
                Err(error) => {
                    let mut message =
                        JsString::from(format!("Failed to migrate entry {}: ", id_text(&id)?));
                    message.push_str(&error.message);
                    log!(
                        Error,
                        "[MemoryMigrator] Entry migration failed",
                        "error" => MetaValue::from(Value::String(message.clone()))
                    );
                    let mut state = self.0.state.borrow_mut();
                    state.status.errors.push(message);
                    state.status.entries_failed += 1.0;
                }
            }
        }
        if self.0.state.borrow().status.entries_failed > 0.0 {
            write_migrated_ids(self.source_path(), &migrated_ids);
        }
        Ok(())
    }

    async fn migrate_single_entry(
        &self,
        legacy: Value,
        index: Rc<TextIndex>,
    ) -> Result<(), AppError> {
        let entry = legacy_entry(&legacy, &index, self.0.config.tier_assignment)?;
        // A failure is reported in the result and not thrown, so it is checked.
        start(self.0.config.target_memory.store_entry(entry)).await?
    }

    async fn migrate_analysis_cache(&self) -> Result<(), AppError> {
        let analysis_path = node_files::join(self.source_path(), "analysis.json");
        if !node_files::exists(&analysis_path) {
            log!(Warn, "[MemoryMigrator] No legacy analysis cache found");
            return Ok(());
        }
        let legacy = read_json(&analysis_path)?;
        let entry = analysis_entry(&member(&legacy, "analysis")?, self.source_path())?;
        // The error result of this one is not looked at.
        let _unchecked = start(self.0.config.target_memory.store_entry(entry)).await?;
        log!(Info, "[MemoryMigrator] Migrated analysis cache");
        Ok(())
    }

    /// Copies the legacy files into `backup_path`.
    pub fn create_backup(&self, backup_path: &str) -> Result<(), AppError> {
        super::backup::create_backup(self.source_path(), backup_path)
    }

    /// True when `memory.json` holds an entry the marker does not cover (all of them without a
    /// marker).
    pub fn is_migration_needed(source_path: &str) -> Result<bool, AppError> {
        let memory_path = node_files::join(source_path, "memory.json");
        if !node_files::exists(&memory_path) {
            return Ok(false);
        }
        if !node_files::exists(&node_files::join(source_path, MIGRATION_MARKER)) {
            return Ok(true);
        }
        let Ok(data) = read_json(&memory_path) else {
            // Unreadable: a run could import nothing from it.
            return Ok(false);
        };
        let Some(Value::Array(entries)) = data.get("entries") else {
            return Ok(false);
        };
        // A corrupted marker: the migration is needed.
        let Some(covered) = ids_covered_by_marker(source_path, entries)? else {
            return Ok(true);
        };
        for (place, entry) in entries.iter().enumerate() {
            if !covered.has(&member(entry, "id")?, place) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// What would be migrated.
    pub fn get_migration_preview(source_path: &str) -> MigrationPreview {
        let nothing = MigrationPreview {
            can_migrate: false,
            entry_count: Value::Number(0.0),
            has_analysis_cache: false,
            estimated_size_bytes: 0.0,
        };
        let memory_path = node_files::join(source_path, "memory.json");
        let analysis_path = node_files::join(source_path, "analysis.json");
        if !node_files::exists(&memory_path) {
            return nothing;
        }
        preview(&memory_path, &analysis_path).unwrap_or(nothing)
    }
}

fn preview(memory_path: &str, analysis_path: &str) -> Result<MigrationPreview, AppError> {
    let raw = node_files::read_text(memory_path).map_err(node_files::fs_error)?;
    let data = sb_js::json::parse(&raw).map_err(super::super::memory_store::js_thrown)?;
    let entry_count = match &data {
        // An array's `entries` is the method every array has, which takes no argument.
        Value::Array(_) => Value::Number(0.0),
        data => member(&member(data, "entries")?, "length")?,
    };
    let has_analysis_cache = node_files::exists(analysis_path);
    // The text's length in UTF-16 units, the other file's in bytes.
    let analysis = if node_files::exists(analysis_path) {
        node_files::read(analysis_path)
            .map_err(node_files::fs_error)?
            .len()
    } else {
        0
    };
    Ok(MigrationPreview {
        can_migrate: true,
        entry_count,
        has_analysis_cache,
        estimated_size_bytes: (sb_js::len16(&raw) + analysis) as f64,
    })
}

/// `` `${legacyEntry.id}` ``.
fn id_text(id: &Value) -> Result<JsString, AppError> {
    Ok(match id {
        Value::String(text) => text.clone(),
        other => template(other)?.into(),
    })
}

/// The places of the `max` entries created last, newest first.
fn newest(entries: &Value, max: f64) -> Result<Vec<usize>, AppError> {
    let entries = match entries {
        Value::Array(entries) => entries,
        // Its letters have no time; what fails is what is read of it next.
        Value::String(_) => return Ok(Vec::new()),
        _ => return Err(type_error("entriesToMigrate is not iterable")),
    };
    let mut times = Vec::with_capacity(entries.len());
    for (place, entry) in entries.iter().enumerate() {
        times.push((place, date_time(&member(entry, "createdAt")?)?));
    }
    sort_by(&mut times, |a, b| b.1 - a.1);
    Ok(slice_to(times, Some(max))
        .into_iter()
        .map(|(place, _)| place)
        .collect())
}

/// `rmSync(path, { force: true })`.
fn remove_progress(path: &str) -> Result<(), AppError> {
    let Ok(found) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if found.is_dir() {
        return Err(AppError {
            code: Some("ERR_FS_EISDIR".to_owned()),
            ..AppError::new(format!(
                "Path is a directory: rm returned EISDIR (is a directory) {path}"
            ))
        });
    }
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            let reason = sb_log::node_fs::reason(&error);
            Err(AppError::new(format!("{reason}, unlink '{path}'")))
        }
        _ => Ok(()),
    }
}

/// Migrates when there is something to migrate, after a backup.
pub async fn run_automatic_migration(
    legacy_path: &str,
    target_memory: Rc<dyn super::MigrationTarget>,
) -> Result<Option<MigrationStatus>, AppError> {
    if !MemoryMigrator::is_migration_needed(legacy_path)? {
        log!(
            Info,
            "[MemoryMigration] No legacy memory found, skipping migration"
        );
        return Ok(None);
    }

    let preview = MemoryMigrator::get_migration_preview(legacy_path);
    log!(
        Info,
        "[MemoryMigration] Migration preview",
        "canMigrate" => preview.can_migrate,
        "entryCount" => MetaValue::from(preview.entry_count.clone()),
        "hasAnalysisCache" => preview.has_analysis_cache,
        "estimatedSizeBytes" => preview.estimated_size_bytes
    );

    let migrator = MemoryMigrator::new(MigrationConfig {
        source_path: legacy_path.to_owned(),
        target_memory,
        tier_assignment: super::TierAssignment::default(),
        max_entries: None,
    });

    let backup_path = sb_js::path::join(&[
        legacy_path,
        "backup",
        &sb_js::number::number_to_string(sb_rt::date_now()),
    ]);
    migrator.create_backup(&backup_path)?;

    // The method returns the promise of `migrate`: two more ticks.
    let done = start(async move { migrator.migrate().await });
    yield_now().await;
    Ok(Some(done.await))
}
