//! `agents/providers/provider-model-catalog-store.ts`: the catalog snapshot in one JSON file,
//! written beside it and renamed over it.

use std::future::{Ready, ready};
use std::io::{self, Write};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_js::path;
use sb_log::node_fs;
use sb_rt::{Task, start};

use super::provider_model_catalog::CatalogPersist;

/// Default on-disk filename for the persisted snapshot.
pub const PROVIDER_MODEL_CATALOG_FILENAME: &str = "provider-model-catalog.json";

fn failed(error: &io::Error, rest: &str) -> AppError {
    let reason = node_fs::reason(error);
    let mut failed = AppError::new(format!("{reason}, {rest}"));
    failed.code = reason.split_once(':').map(|(code, _)| code.to_owned());
    failed
}

// The `fs/promises` calls of the original: ready at once until `sb_rt::blocking` exists.

fn make_dirs(dir: &str) -> Ready<Result<(), AppError>> {
    ready(
        node_fs::make_dirs_promised(dir, 0o777)
            .map_err(|(error, at)| failed(&error, &format!("mkdir '{at}'"))),
    )
}

fn write_file(file: &str, text: &str) -> Ready<Result<(), AppError>> {
    let write = || {
        // Windows refuses to create over a directory with `EPERM`; libuv says `EISDIR`.
        if cfg!(windows) && std::path::Path::new(file).is_dir() {
            let mut refused = AppError::new(format!(
                "EISDIR: illegal operation on a directory, open '{file}'"
            ));
            refused.code = Some("EISDIR".to_owned());
            return Err(refused);
        }
        let mut opened =
            std::fs::File::create(file).map_err(|e| failed(&e, &format!("open '{file}'")))?;
        opened
            .write_all(text.as_bytes())
            .map_err(|e| failed(&e, "write"))
    };
    ready(write())
}

fn rename(from: &str, to: &str) -> Ready<Result<(), AppError>> {
    ready(
        sb_log::node_fs::rename(from, to)
            .map_err(|e| failed(&e, &format!("rename '{from}' -> '{to}'"))),
    )
}

fn read_file(file: &str) -> Ready<Option<String>> {
    let read = std::fs::read(file).ok();
    ready(read.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
}

pub struct ProviderModelCatalogStore {
    file_path: Rc<str>,
}

impl ProviderModelCatalogStore {
    pub fn new(file_path: &str) -> Self {
        Self {
            file_path: file_path.into(),
        }
    }
}

impl CatalogPersist for ProviderModelCatalogStore {
    /// Creates the parent directory, writes a temporary sibling and renames it over the file.
    fn save(&self, snapshot: Value) -> Task<Result<(), AppError>> {
        let file = self.file_path.clone();
        start(async move {
            make_dirs(&path::dirname(&file)).await?;
            let tmp = format!("{file}.tmp");
            let text =
                json::stringify_pretty(&snapshot, "  ").map_err(|e| AppError::new(e.message))?;
            write_file(&tmp, &text).await?;
            rename(&tmp, &file).await
        })
    }

    /// The snapshot, or `None` for a file that is missing or does not parse.
    fn load(&self) -> Task<Result<Option<Value>, AppError>> {
        let file = self.file_path.clone();
        start(async move {
            let Some(raw) = read_file(&file).await else {
                return Ok(None);
            };
            Ok(json::parse(&raw).ok().filter(|v| *v != Value::Null))
        })
    }
}

/// `<dbPath>/<file>`, where `dbPath` falls back to `MEMORY_DB_PATH`, then
/// `<cwd>/.strada-memory`.
pub fn resolve_provider_model_catalog_path(db_path: Option<&str>) -> String {
    let base = db_path.map(str::to_owned).unwrap_or_else(|| {
        sb_log::runtime_paths::env_var_os("MEMORY_DB_PATH").map_or_else(
            || {
                let cwd = std::env::current_dir()
                    .map(|d| d.to_string_lossy().into_owned())
                    .unwrap_or_default();
                path::join(&[&cwd, ".strada-memory"])
            },
            |value| value.to_string_lossy().into_owned(),
        )
    });
    path::join(&[&base, PROVIDER_MODEL_CATALOG_FILENAME])
}

/// A store at the default data-directory path.
pub fn create_provider_model_catalog_store(db_path: Option<&str>) -> ProviderModelCatalogStore {
    ProviderModelCatalogStore::new(&resolve_provider_model_catalog_path(db_path))
}
