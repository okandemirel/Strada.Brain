//! `scripts/restore.mjs`: the flags, the checksum sidecars `backup.sh` writes, the archive and
//! the lines it prints. Exit codes: 0 restored or planned, 1 failed, 2 bad arguments or
//! nothing to restore from.

use std::process::{Command, Stdio};

use sb_js::path;
use sb_sqlite::Db;

use super::{RestoreOptions, restore_runtime_data, root_dir};
use crate::fs_safety::{self, exists, resolve, resolve_given};
use crate::inventory::{
    MEMORY_ROOT_NAME, PROJECT_DATA_DIR, PROJECT_ROOT_NAME, STRADA_HOME_ROOT_NAME,
    USER_HOME_ROOT_NAME,
};
use crate::manifest::{BACKUP_MANIFEST_FILE, Manifest, backup_manifest_path, read_backup_manifest};
use crate::{Emit, Error, Stream};

const USAGE: &str = "usage: restore.mjs (--archive <tar.gz> | --backup-dir <dir>) \
    [--memory-root <dir>] [--strada-home <dir>] [--user-home <dir>] [--project-root <dir>] \
    [--dry-run] [--skip-checksums] [--allow-attached-users]";

#[derive(Debug, Default)]
pub struct RestoreArgs {
    pub dry_run: bool,
    pub skip_checksums: bool,
    pub allow_attached_users: bool,
    /// Root label and directory, one per label.
    pub roots: Vec<(String, String)>,
    pub project_root: Option<String>,
    pub archive: Option<String>,
    pub backup_dir: Option<String>,
}

fn set_root(roots: &mut Vec<(String, String)>, name: &str, dir: String) {
    match roots.iter_mut().find(|(n, _)| n == name) {
        Some(root) => root.1 = dir,
        None => roots.push((name.to_owned(), dir)),
    }
}

/// `parseRestoreArgs(argv)`.
pub fn parse_restore_args(argv: &[String]) -> Result<RestoreArgs, Error> {
    let mut flags = RestoreArgs::default();
    let mut args = argv.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dry-run" => flags.dry_run = true,
            "--skip-checksums" => flags.skip_checksums = true,
            "--allow-attached-users" => flags.allow_attached_users = true,
            _ => {
                let Some(flag) = arg.strip_prefix("--") else {
                    return Err(Error::Error(format!("Unexpected argument: {arg}")));
                };
                // `--=x` has no name to split at: the `=` is part of it.
                let (name, value) = match flag.split_once('=') {
                    Some((name, value)) => (name, Some(value.to_owned())),
                    None => (flag, args.next().filter(|v| !v.starts_with("--")).cloned()),
                };
                let Some(value) = value else {
                    return Err(Error::Error(format!("Missing value for --{name}")));
                };
                match name {
                    "archive" => flags.archive = Some(value),
                    "backup-dir" => flags.backup_dir = Some(value),
                    "memory-root" => {
                        set_root(&mut flags.roots, MEMORY_ROOT_NAME, resolve_given(&value)?)
                    }
                    "strada-home" => {
                        set_root(
                            &mut flags.roots,
                            STRADA_HOME_ROOT_NAME,
                            resolve_given(&value)?,
                        );
                    }
                    "user-home" => {
                        set_root(
                            &mut flags.roots,
                            USER_HOME_ROOT_NAME,
                            resolve_given(&value)?,
                        );
                    }
                    // The directory the project's `.strada` is under.
                    "project-root" => flags.project_root = Some(resolve_given(&value)?),
                    _ => return Err(Error::Error(format!("Unknown flag --{name}"))),
                }
            }
        }
    }
    flags.archive = flags.archive.filter(|v| !v.is_empty());
    flags.backup_dir = flags.backup_dir.filter(|v| !v.is_empty());
    match (&flags.archive, &flags.backup_dir) {
        (None, None) => Err(Error::Error(USAGE.to_owned())),
        (Some(_), Some(_)) => Err(Error::Error(
            "Pass --archive or --backup-dir, not both".to_owned(),
        )),
        _ => Ok(flags),
    }
}

/// The directory holding the manifest: `root` itself or one directory below it, where an
/// extracted archive has it.
pub fn find_manifest_dir(root: &str) -> Result<Option<String>, Error> {
    let has_manifest = |dir: &str| exists(&backup_manifest_path(dir));
    if has_manifest(root) {
        return Ok(Some(root.to_owned()));
    }
    Ok(fs_safety::read_dir(root)?
        .into_iter()
        .filter(|(_, kind)| kind.is_dir())
        .map(|(name, _)| path::join(&[root, &name]))
        .find(|candidate| has_manifest(candidate)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChecksumState {
    Absent,
    /// Not a pass.
    NoSidecar,
    Verified,
    Mismatch {
        expected: String,
        actual: String,
    },
}

#[derive(Clone, Debug)]
pub struct ChecksumRow {
    pub backup: String,
    pub state: ChecksumState,
}

/// `readFileSync` hands over no file of 2 GiB or more.
fn whole_file_digest(file: &str) -> Result<String, Error> {
    let found = fs_safety::stat(file)?;
    if found.is_file() && found.len() > i32::MAX as u64 {
        return Err(Error::Range(format!(
            "File size ({}) is greater than 2 GiB",
            found.len()
        )));
    }
    fs_safety::file_sha256(file)
}

/// The first word of `text`, as `text.trim().split(/\s+/u)[0]`.
fn first_word(text: &str) -> &str {
    sb_js::trim(text)
        .split(sb_js::is_js_space)
        .next()
        .unwrap_or_default()
}

/// One file against the `<file>.sha256` beside it.
pub fn verify_checksum_sidecar(file: &str, label: &str) -> Result<ChecksumRow, Error> {
    let row = |state| ChecksumRow {
        backup: label.to_owned(),
        state,
    };
    if !exists(file) {
        return Ok(row(ChecksumState::Absent));
    }
    let sidecar = format!("{file}.sha256");
    if !exists(&sidecar) {
        return Ok(row(ChecksumState::NoSidecar));
    }
    let text = fs_safety::read(&sidecar)?;
    let expected = first_word(&String::from_utf8_lossy(&text)).to_owned();
    let actual = whole_file_digest(file)?;
    Ok(row(if expected == actual {
        ChecksumState::Verified
    } else {
        ChecksumState::Mismatch { expected, actual }
    }))
}

/// A row per database, per blob and for the manifest itself, which decides where every byte
/// goes.
pub fn verify_backup_checksums(
    backup_dir: &str,
    manifest: &Manifest,
) -> Result<Vec<ChecksumRow>, Error> {
    let members = manifest
        .databases
        .iter()
        .chain(manifest.blobs.iter().flatten());
    members
        .map(|entry| entry.backup.as_str())
        .chain([BACKUP_MANIFEST_FILE])
        .map(|member| verify_checksum_sidecar(&path::join(&[backup_dir, member]), member))
        .collect()
}

/// A line to stdout, as `console.log`.
fn say(emit: &mut Emit<'_>, line: &str) {
    emit(Stream::Out, &format!("{line}\n"));
}

fn complain(emit: &mut Emit<'_>, line: &str) {
    emit(Stream::Err, &format!("{line}\n"));
}

/// The directory an archive is unpacked into, removed with the value.
struct WorkDir(String);

impl WorkDir {
    /// `mkdtempSync(path.join(tmpdir(), "strada-restore-"))`.
    fn make() -> Result<WorkDir, Error> {
        // `scripts/restore.mjs` loads no `.env`.
        let startup = |name: &str| {
            let value = sb_log::runtime_paths::startup_env_var_os(name)?;
            value.into_string().ok()
        };
        let tmp = if cfg!(windows) {
            Some(sb_log::node_process::windows_tmpdir(startup))
        } else {
            let given = |name: &&str| startup(name).filter(|t| !t.is_empty());
            ["TMPDIR", "TMP", "TEMP"].iter().find_map(given)
        };
        let prefix = path::join(&[tmp.as_deref().unwrap_or("/tmp"), "strada-restore-"]);
        let dir = format!("{prefix}{}", fs_safety::random_hex(3));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&dir)
            .map_err(|e| Error::system(&e, &format!("mkdtemp '{prefix}XXXXXX'")))?;
        Ok(WorkDir(dir))
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The `tar` Node would start: on Windows that of the `PATH`, not the system's own.
#[cfg(windows)]
fn tar() -> std::io::Result<Command> {
    let path = sb_log::runtime_paths::startup_env_var_os("PATH").and_then(|p| p.into_string().ok());
    sb_proc::host::std_command("tar", None, path.as_deref())
}

#[cfg(not(windows))]
fn tar() -> std::io::Result<Command> {
    Ok(Command::new("tar"))
}

/// `execFileSync("tar", ["-xzf", archive, "-C", dir])`, failing with its words.
fn extract(archive: &str, dir: &str) -> Result<(), String> {
    let args = ["-xzf", archive, "-C", dir];
    let output = tar()
        .and_then(|mut tar| tar.args(args).stdin(Stdio::null()).output())
        .map_err(|e| {
            let reason = sb_log::node_fs::reason(&e);
            format!(
                "spawnSync tar {}",
                reason.split(':').next().unwrap_or_default()
            )
        })?;
    if output.status.success() {
        return Ok(());
    }
    let mut message = format!("Command failed: tar {}", args.join(" "));
    if !output.stderr.is_empty() {
        message.push('\n');
        message.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Err(message)
}

/// What the archive or directory flag leads to: the directory to search, or the exit code.
fn open_source(
    flags: &RestoreArgs,
    emit: &mut Emit<'_>,
) -> Result<Result<(String, Option<WorkDir>), i32>, Error> {
    let Some(archive) = &flags.archive else {
        let dir = flags.backup_dir.as_deref().unwrap_or_default();
        if !fs_safety::stat(dir).is_ok_and(|m| m.is_dir()) {
            complain(emit, &format!("restore: not a directory: {dir}"));
            return Ok(Err(2));
        }
        return Ok(Ok((resolve(dir), None)));
    };
    if !exists(archive) {
        complain(emit, &format!("restore: archive not found: {archive}"));
        return Ok(Err(2));
    }
    // The archive's own sidecar, before a byte of it is unpacked.
    if !flags.skip_checksums {
        let file = resolve(archive);
        let row = verify_checksum_sidecar(&file, path::basename(&file))?;
        let name = &row.backup;
        match &row.state {
            ChecksumState::Mismatch { expected, actual } => {
                let line = format!(
                    "restore: refusing to restore — {name} hashes {actual}, its .sha256 says {expected}"
                );
                complain(emit, &line);
                return Ok(Err(1));
            }
            ChecksumState::Verified => {
                say(emit, &format!("restore: archive {name} checksum-verified"));
            }
            _ => say(
                emit,
                &format!("restore: archive {name} NOT VERIFIED (no .sha256 sidecar)"),
            ),
        }
    }
    let work = WorkDir::make()?;
    if let Err(why) = extract(&resolve(archive), &work.0) {
        complain(
            emit,
            &format!("restore: could not extract {archive}: {why}"),
        );
        return Ok(Err(1));
    }
    say(emit, &format!("restore: extracted {archive} to {}", work.0));
    Ok(Ok((work.0.clone(), Some(work))))
}

/// The manifest's own sidecar, before its contents are trusted for anything.
fn manifest_unchanged(backup_dir: &str, emit: &mut Emit<'_>) -> Result<bool, Error> {
    let file = path::join(&[backup_dir, BACKUP_MANIFEST_FILE]);
    let row = verify_checksum_sidecar(&file, BACKUP_MANIFEST_FILE)?;
    let ChecksumState::Mismatch { expected, actual } = &row.state else {
        return Ok(true);
    };
    say(emit, &format!("restore:   {}: MISMATCH", row.backup));
    complain(
        emit,
        &format!(
            "restore: refusing to overwrite live databases — {} hashes {actual}, its .sha256 \
             says {expected}: the file that decides where every byte goes has been changed",
            row.backup
        ),
    );
    Ok(false)
}

/// Every copy against its sidecar; false when one refuses the restore.
fn copies_verified(
    backup_dir: &str,
    manifest: &Manifest,
    emit: &mut Emit<'_>,
) -> Result<bool, Error> {
    let rows = verify_backup_checksums(backup_dir, manifest)?;
    let mut bad = Vec::new();
    let mut verified = 0;
    for row in &rows {
        let (label, state) = match row.state {
            ChecksumState::Verified => {
                verified += 1;
                continue;
            }
            ChecksumState::NoSidecar => ("NOT VERIFIED (no .sha256 sidecar)", None),
            ChecksumState::Absent => ("ABSENT", Some("absent")),
            ChecksumState::Mismatch { .. } => ("MISMATCH", Some("mismatch")),
        };
        say(emit, &format!("restore:   {}: {label}", row.backup));
        bad.extend(state.map(|state| format!("{} ({state})", row.backup)));
    }
    if !bad.is_empty() {
        let line = format!(
            "restore: refusing to overwrite live databases — {}",
            bad.join(", ")
        );
        complain(emit, &line);
        return Ok(false);
    }
    say(
        emit,
        &format!(
            "restore: {verified}/{} copies checksum-verified; {} had no sidecar to verify against",
            rows.len(),
            rows.len() - verified
        ),
    );
    Ok(true)
}

fn print_plan(
    manifest: &Manifest,
    roots: &[(String, String)],
    emit: &mut Emit<'_>,
) -> Result<(), Error> {
    let place = |root: &str, relative: &str| -> Result<String, Error> {
        let dir = root_dir(Some(roots), manifest, root, "path")?;
        Ok(match dir.filter(|d| !d.is_empty()) {
            Some(dir) => path::join(&[&dir, relative]),
            None => format!("? (no directory for root \"{root}\")"),
        })
    };
    for entry in &manifest.databases {
        let target = place(&entry.root, &entry.relative)?;
        say(emit, &format!("restore: {} -> {target}", entry.backup));
        for link in entry.links.iter().flatten() {
            let from = place(&link.root, &link.relative)?;
            say(emit, &format!("restore:   linked from {from}"));
        }
    }
    Ok(())
}

/// Everything after the source is open.
fn restore_from(
    db: &Db,
    flags: &RestoreArgs,
    search_root: &str,
    source: &str,
    emit: &mut Emit<'_>,
) -> Result<i32, Error> {
    let Some(backup_dir) = find_manifest_dir(search_root)? else {
        complain(
            emit,
            &format!(
                "restore: no {BACKUP_MANIFEST_FILE} in {search_root} or one level below — not a \
                 database backup"
            ),
        );
        return Ok(2);
    };
    say(emit, &format!("restore: using {source}"));
    if !flags.skip_checksums && !manifest_unchanged(&backup_dir, emit)? {
        return Ok(1);
    }
    let manifest = read_backup_manifest(&backup_dir)?;
    let mut roots = flags.roots.clone();
    if let Some(project) = &flags.project_root {
        let dir = path::join(&[project, PROJECT_DATA_DIR]);
        say(
            emit,
            &format!("restore: project root redirected — {PROJECT_ROOT_NAME} -> {dir}"),
        );
        set_root(&mut roots, PROJECT_ROOT_NAME, dir);
    }
    let listed: Vec<String> = manifest
        .roots
        .iter()
        .map(|(name, dir)| format!("{name}={dir}"))
        .collect();
    say(
        emit,
        &format!(
            "restore: manifest v1 from {} — {} database(s), roots: {}",
            manifest.created_at_iso,
            manifest.databases.len(),
            listed.join(", ")
        ),
    );
    if flags.skip_checksums {
        say(
            emit,
            "restore: checksum verification SKIPPED (--skip-checksums) — the copies were not verified",
        );
    } else if !copies_verified(&backup_dir, &manifest, emit)? {
        return Ok(1);
    }
    print_plan(&manifest, &roots, emit)?;
    if flags.dry_run {
        say(emit, "restore: --dry-run, nothing was written");
        return Ok(0);
    }
    if flags.allow_attached_users {
        say(
            emit,
            "restore: --allow-attached-users — the files will be replaced even if a database is \
             still open; anything holding a connection keeps writing to the file this restore \
             moves aside",
        );
    }
    let outcome = restore_runtime_data(
        db,
        RestoreOptions {
            backup_dir,
            roots,
            allow_attached_users: flags.allow_attached_users,
            ..RestoreOptions::default()
        },
    )?;
    for restored in &outcome.databases {
        let line = format!(
            "restore: restored {} ({} bytes)",
            restored.destination, restored.bytes
        );
        say(emit, &line);
    }
    for blob in &outcome.blobs {
        let line = format!(
            "restore: restored blob {} ({} bytes)",
            blob.destination, blob.bytes
        );
        say(emit, &line);
    }
    for link in &outcome.links {
        let verb = if link.created { "recreated" } else { "kept" };
        say(
            emit,
            &format!("restore: {verb} link {} -> {}", link.link, link.target),
        );
    }
    let blobs = match outcome.blobs.len() {
        0 => String::new(),
        n => format!(" and {n} retained blob(s)"),
    };
    say(
        emit,
        &format!(
            "restore: {} database(s){blobs} restored and integrity-checked",
            outcome.databases.len()
        ),
    );
    Ok(0)
}

/// `node scripts/restore.mjs <argv>`: the exit code. `source` is what the `using` line names:
/// the program doing the restore.
pub fn run_restore_cli(db: &Db, argv: &[String], source: &str, emit: &mut Emit<'_>) -> i32 {
    let flags = match parse_restore_args(argv) {
        Ok(flags) => flags,
        Err(e) => {
            complain(emit, e.message());
            return 2;
        }
    };
    let (search_root, _work) = match open_source(&flags, emit) {
        Ok(Ok(opened)) => opened,
        Ok(Err(code)) => return code,
        // The original leaves this one unhandled: exit 1 with the error on stderr.
        Err(e) => {
            complain(emit, e.message());
            return 1;
        }
    };
    restore_from(db, &flags, &search_root, source, emit).unwrap_or_else(|e| {
        complain(emit, &format!("restore failed: {e}"));
        1
    })
}
