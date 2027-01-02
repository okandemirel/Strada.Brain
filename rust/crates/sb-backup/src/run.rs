//! A backup, as a pipeline: the databases, then the retained blobs, then whatever the copied
//! rows still require, then the manifest. And the command line `scripts/backup.sh` calls.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_js::path;
use sb_sqlite::{Db, all, get, open_existing_database, pragma};
use sb_values::spool::PENDING_ATTACHMENT_DIR;

use crate::fs_safety::{self, file_sha256, resolve, stat};
use crate::inventory::{
    RuntimeDatabaseOptions, RuntimeFile, inventory_runtime_blobs, inventory_runtime_databases,
    runtime_database_roots,
};
use crate::manifest::{
    BACKUP_MANIFEST_FILE, Entry, Manifest, backup_manifest_path, write_manifest,
};
use crate::sqlite_copy::{backup_sqlite_database, on_db};
use crate::{Emit, Error, Stream};

/// The spool is private: 0700 directory, 0600 file.
const BLOB_DIR_MODE: u32 = 0o700;
const BLOB_FILE_MODE: u32 = 0o600;

#[derive(Clone, Debug, Default)]
pub struct BackupOptions {
    pub roots: RuntimeDatabaseOptions,
    pub dest_dir: String,
    /// Put before `.db` in every copied database's name.
    pub timestamp: Option<String>,
    /// Record a row whose bytes are gone instead of failing.
    pub allow_missing_blobs: bool,
}

/// Everything one backup produced.
#[derive(Debug)]
pub struct BackupRun {
    /// The produced files, databases first.
    pub files: Vec<String>,
    pub manifest: Manifest,
}

/// `copyRuntimeBlob`: size and digest of a copy that holds the source's bytes, private as the
/// spool is.
pub(crate) fn copy_runtime_blob(source: &str, destination: &str) -> Result<(u64, String), Error> {
    let expected = file_sha256(source)?;
    let dir = path::dirname(destination);
    fs_safety::make_dirs_with_mode(&dir, BLOB_DIR_MODE)?;
    fs_safety::chmod(&dir, BLOB_DIR_MODE)?;
    fs_safety::copy_file(source, destination)?;
    fs_safety::chmod(destination, BLOB_FILE_MODE)?;
    let sha256 = file_sha256(destination)?;
    if sha256 != expected {
        return Err(Error::Error(format!(
            "Copy of {source} does not hold its bytes ({expected} != {sha256})"
        )));
    }
    Ok((stat(destination)?.len(), sha256))
}

/// The manifest's blobs as they are collected, with the files they were written to.
#[derive(Default)]
struct Blobs {
    entries: Vec<Entry>,
    files: Vec<String>,
}

impl Blobs {
    /// Copies `from` to `<dest>/<root>/<relative>` and records it as `source`'s bytes.
    fn add(
        &mut self,
        dest_dir: &str,
        from: &str,
        source: &str,
        root: &str,
        relative: &str,
    ) -> Result<(), Error> {
        let destination = path::join(&[dest_dir, root, relative]);
        let (bytes, sha256) = copy_runtime_blob(from, &destination)?;
        self.entries.push(Entry {
            root: root.to_owned(),
            relative: relative.to_owned(),
            source: source.to_owned(),
            backup: fs_safety::relative(dest_dir, &destination),
            bytes: bytes as f64,
            sha256: Some(sha256),
            links: None,
        });
        self.files.push(destination);
        Ok(())
    }
}

/// `path.basename(relative, ".db")`: a name that is the whole argument leaves nothing.
fn stem(relative: &str) -> &str {
    let name = path::basename(relative);
    match name.strip_suffix(".db") {
        Some("") if relative == ".db" => "",
        Some("") => name,
        Some(stem) => stem,
        None => name,
    }
}

fn copy_database(
    db: &Db,
    options: &BackupOptions,
    file: &RuntimeFile,
) -> Result<(Entry, String), Error> {
    let base = stem(&file.relative);
    let name = match &options.timestamp {
        Some(t) if !t.is_empty() => format!("{base}_{t}.db"),
        _ => format!("{base}.db"),
    };
    let destination = path::join(&[
        &options.dest_dir,
        file.root,
        &path::dirname(&file.relative),
        &name,
    ]);
    let bytes = backup_sqlite_database(db, &file.source, &destination)?;
    let entry = Entry {
        root: file.root.to_owned(),
        relative: file.relative.clone(),
        source: file.source.clone(),
        backup: fs_safety::relative(&options.dest_dir, &destination),
        bytes: bytes as f64,
        sha256: None,
        links: (!file.links.is_empty()).then(|| file.links.clone()),
    };
    Ok((entry, destination))
}

fn now_iso() -> Result<String, Error> {
    let now = sb_js::test_clock::wall(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64),
    );
    sb_js::date::to_iso_string(now).ok_or_else(|| Error::Range("Invalid time value".to_owned()))
}

/// `backupRuntimeData(opts)`.
pub fn backup_runtime_data(db: &Db, options: &BackupOptions) -> Result<BackupRun, Error> {
    let roots = runtime_database_roots(&options.roots)?;
    let inventory = inventory_runtime_databases(&options.roots)?;
    sb_sqlite::make_dirs(&options.dest_dir)?;
    let mut databases = Vec::new();
    let mut copies = Vec::new();
    for file in &inventory {
        let (entry, destination) = copy_database(db, options, file)?;
        databases.push(entry);
        copies.push((file, destination));
    }
    let mut blobs = Blobs::default();
    for file in inventory_runtime_blobs(&options.roots)? {
        blobs.add(
            &options.dest_dir,
            &file.source,
            &file.source,
            file.root,
            &file.relative,
        )?;
    }
    let missing = capture_required_blobs(db, options, &copies, &mut blobs)?;
    let manifest = Manifest {
        created_at_iso: now_iso()?,
        timestamp: options.timestamp.clone().filter(|t| !t.is_empty()),
        roots: roots
            .iter()
            .map(|r| (r.name.to_owned(), r.path.clone()))
            .collect(),
        databases,
        blobs: Some(blobs.entries),
        missing_blobs: (!missing.is_empty()).then_some(missing),
    };
    write_manifest(&options.dest_dir, &manifest)?;
    let files = copies
        .into_iter()
        .map(|(_, destination)| destination)
        .chain(blobs.files)
        .collect();
    Ok(BackupRun { files, manifest })
}

/// Bytes a row of a copied database names, which have to travel with it.
struct RequiredBlob {
    /// The path the row names.
    source: Value,
    token: Value,
    bytes: Value,
    sha256: Value,
}

/// The columns of `web_attachments`, when that table has the three the spool needs.
pub(crate) fn attachment_columns(
    connection: &sb_sqlite::Connection,
) -> Result<Option<HashSet<String>>, Error> {
    let table = get(
        connection,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'web_attachments'",
        &[],
    )?;
    if table.is_none() {
        return Ok(None);
    }
    let columns: HashSet<String> = pragma(connection, "table_info(web_attachments)")?
        .iter()
        .filter_map(|c| Some(c.get("name")?.as_str()?.to_string_lossy()))
        .collect();
    let needed = ["path", "retained", "token"];
    Ok(needed
        .iter()
        .all(|c| columns.contains(*c))
        .then_some(columns))
}

/// Read from the copy: its rows are the promises this backup has to keep.
fn required_retained_attachments(db: &Db, file: &str) -> Result<Vec<RequiredBlob>, Error> {
    let file = file.to_owned();
    on_db(db, move || {
        let connection = open_existing_database(&file, true)?;
        let Some(columns) = attachment_columns(&connection)? else {
            return Ok(Vec::new());
        };
        let column = |name: &str, alias: &str| {
            if columns.contains(name) {
                name.to_owned()
            } else {
                format!("NULL AS {alias}")
            }
        };
        let sql = format!(
            "SELECT token, path, {}, {} FROM web_attachments WHERE retained = 1 AND path IS NOT NULL",
            column("byte_size", "byte_size"),
            column("checksum", "checksum"),
        );
        let field =
            |row: &sb_js::json::Object, name: &str| row.get(name).cloned().unwrap_or(Value::Null);
        Ok(all(&connection, &sql, &[])?
            .iter()
            .map(|row| RequiredBlob {
                source: field(row, "path"),
                token: field(row, "token"),
                bytes: field(row, "byte_size"),
                sha256: field(row, "checksum"),
            })
            .collect())
    })
}

/// The bytes of a blob, which a row hands over as Node writes a `Buffer` in JSON.
pub(crate) fn buffer_bytes(value: &Value) -> Option<Vec<u8>> {
    let Value::Object(buffer) = value else {
        return None;
    };
    let data = buffer.get("data")?.as_array()?.iter();
    data.map(|b| b.as_number().map(|b| b as u8)).collect()
}

/// A column in a template literal.
fn shown(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Number(n) => number_to_string(*n),
        Value::String(s) => s.to_string_lossy(),
        buffer => String::from_utf8_lossy(&buffer_bytes(buffer).unwrap_or_default()).into_owned(),
    }
}

/// The path a row names, which `path` refuses as its `argument` when it is not text.
pub(crate) fn row_path(path: Option<&Value>, argument: &str) -> Result<String, Error> {
    let received = match path {
        Some(Value::String(text)) => return Ok(text.to_string_lossy()),
        Some(Value::Number(n)) => format!("type number ({})", number_to_string(*n)),
        _ => "an instance of Buffer".to_owned(),
    };
    Err(Error::Type(format!(
        "The \"{argument}\" argument must be of type string. Received {received}"
    )))
}

/// The file holding a required blob's bytes: at the name the row gives, or still in the
/// staging directory with the size and digest the row recorded.
fn recover_required_blob(source: &str, required: &RequiredBlob) -> Result<Option<String>, Error> {
    if fs_safety::is_file(source) {
        return Ok(Some(source.to_owned()));
    }
    let staged = path::join(&[
        &path::dirname(source),
        PENDING_ATTACHMENT_DIR,
        path::basename(source),
    ]);
    if !fs_safety::is_file(&staged) {
        return Ok(None);
    }
    let size_differs = match &required.bytes {
        Value::Null => false,
        Value::Number(n) => stat(&staged)?.len() as f64 != *n,
        _ => true,
    };
    if size_differs {
        return Ok(None);
    }
    let promised = match &required.sha256 {
        Value::Null => required.bytes != Value::Null,
        Value::String(digest) => file_sha256(&staged)? == digest.to_string_lossy(),
        _ => false,
    };
    Ok(promised.then_some(staged))
}

/// Makes the backup hold every byte its copied rows promise, or says which it cannot.
fn capture_required_blobs(
    db: &Db,
    options: &BackupOptions,
    copies: &[(&RuntimeFile, String)],
    blobs: &mut Blobs,
) -> Result<Vec<Value>, Error> {
    let mut captured: HashSet<String> = blobs.entries.iter().map(|b| resolve(&b.source)).collect();
    let mut missing = Vec::new();
    let mut unavailable = Vec::new();
    for (file, destination) in copies {
        if path::basename(&file.relative) != "web-attachments.db" {
            continue;
        }
        for required in required_retained_attachments(db, destination)? {
            let source = row_path(Some(&required.source), "paths[0]")?;
            let source = source.as_str();
            if captured.contains(&resolve(source)) {
                continue;
            }
            // Only bytes inside the root being backed up are this backup's to carry.
            let inside = fs_safety::relative(&file.root_path, source);
            if inside.is_empty() || fs_safety::leaves(&inside) {
                continue;
            }
            let Some(recovered) = recover_required_blob(source, &required)? else {
                let mut gap = sb_js::json::Object::new();
                gap.insert("root", file.root);
                gap.insert("source", source);
                gap.insert("token", required.token.clone());
                gap.insert("database", file.relative.as_str());
                missing.push(Value::Object(gap));
                unavailable.push(format!(
                    "{} ({source}, named by {})",
                    shown(&required.token),
                    file.relative
                ));
                continue;
            };
            // Filed under the name the row gives, whichever file the bytes came from.
            blobs.add(&options.dest_dir, &recovered, source, file.root, &inside)?;
            captured.insert(resolve(source));
        }
    }
    if !unavailable.is_empty() && !options.allow_missing_blobs {
        return Err(Error::Error(format!(
            "{} committed row(s) promise bytes this backup cannot capture — {}. A backup that \
             carries the row without its content restores an attachment that serves nothing; \
             pass allowMissingBlobs to back the rest up anyway and record the gap in \
             {BACKUP_MANIFEST_FILE}.",
            unavailable.len(),
            unavailable.join("; ")
        )));
    }
    Ok(missing)
}

const USAGE: &str = "usage: database-backup --source <memory-root> --dest <dir> \
    [--strada-home <dir>] [--user-home <dir>] [--project-root <dir>] [--timestamp <ts>] \
    [--allow-missing-blobs]";

/// `parseBackupArgs(argv)`.
pub fn parse_backup_args(argv: &[String]) -> Result<BackupOptions, Error> {
    let mut values: HashMap<&str, &str> = HashMap::new();
    let mut allow_missing_blobs = false;
    let mut args = argv.iter().peekable();
    while let Some(arg) = args.next() {
        let Some(flag) = arg.strip_prefix("--") else {
            continue;
        };
        if flag == "allow-missing-blobs" {
            allow_missing_blobs = true;
        } else if let Some((name, value)) = flag.split_once('=') {
            values.insert(name, value);
        } else {
            let Some(value) = args.next_if(|next| !next.starts_with("--")) else {
                return Err(Error::Error(format!("Missing value for {arg}")));
            };
            values.insert(flag, value);
        }
    }
    let given = |name: &str| {
        values
            .get(name)
            .filter(|v| !v.is_empty())
            .map(|v| (*v).to_owned())
    };
    let (Some(source), Some(dest)) = (given("source"), given("dest")) else {
        return Err(Error::Error(USAGE.to_owned()));
    };
    Ok(BackupOptions {
        roots: RuntimeDatabaseOptions {
            memory_root: source,
            strada_home: given("strada-home"),
            user_home: given("user-home"),
            project_root: given("project-root"),
        },
        dest_dir: dest,
        timestamp: given("timestamp"),
        allow_missing_blobs,
    })
}

/// `runBackupCli(argv)`: one produced path per line, the manifest last and always; the exit
/// code.
pub fn run_backup_cli(db: &Db, argv: &[String], emit: &mut Emit<'_>) -> i32 {
    let options = match parse_backup_args(argv) {
        Ok(options) => options,
        Err(e) => {
            emit(Stream::Err, &format!("{e}\n"));
            return 2;
        }
    };
    match backup_runtime_data(db, &options) {
        Ok(run) => {
            for file in &run.files {
                emit(Stream::Out, &format!("{file}\n"));
            }
            emit(
                Stream::Out,
                &format!("{}\n", backup_manifest_path(&options.dest_dir)),
            );
            0
        }
        Err(e) => {
            emit(Stream::Err, &format!("database backup failed: {e}\n"));
            1
        }
    }
}
