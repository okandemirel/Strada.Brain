//! Phase two: every replacement built beside its destination. A failure here removes the
//! staging files and nothing else.

use std::time::{SystemTime, UNIX_EPOCH};

use sb_js::json::Value;
use sb_js::path;
use sb_sqlite::{Db, all, open_existing_database, pragma, run};
use sb_values::spool::RETAINED_ATTACHMENT_DIR;

use super::plan::{Item, Plan};
use super::{PROTOTYPE_MEMBERS, RestoreOptions};
use crate::Error;
use crate::fs_safety::{self, random_hex, stat};
use crate::run::{attachment_columns, buffer_bytes, copy_runtime_blob, row_path};
use crate::sqlite_copy::{backup_sqlite_database, on_db, remove_sidecars};

pub(super) struct Staged {
    pub path: String,
    pub bytes: u64,
}

/// The staging files of one run, in the order of the plan's items.
pub(super) struct Staging {
    /// Unique per run and the same for every file of it.
    pub stamp: String,
    pub files: Vec<Staged>,
}

impl Staging {
    /// A staging file that cannot be removed is residue, not loss.
    pub fn discard(&self) {
        for file in &self.files {
            for suffix in ["", "-wal", "-shm"] {
                let _ = fs_safety::remove(&format!("{}{suffix}", file.path));
            }
        }
    }
}

/// `number.toString(36)` of a whole number.
fn base36(mut n: u64) -> String {
    let mut out = Vec::new();
    loop {
        out.extend(char::from_digit((n % 36) as u32, 36));
        n /= 36;
        if n == 0 {
            return out.into_iter().rev().collect();
        }
    }
}

/// Rows of `web-attachments.db` name their files by absolute path: moved to the new root in
/// the staged copy.
fn rebase_retained_attachment_paths(
    db: &Db,
    file: &str,
    from_root: &str,
    to_root: &str,
) -> Result<(), Error> {
    let from = path::join(&[from_root, RETAINED_ATTACHMENT_DIR]);
    let to = path::join(&[to_root, RETAINED_ATTACHMENT_DIR]);
    if from == to {
        return Ok(());
    }
    let file = file.to_owned();
    on_db(db, move || {
        {
            let connection = open_existing_database(&file, false)?;
            if attachment_columns(&connection)?.is_none() {
                return Ok(());
            }
            let rows = all(
                &connection,
                "SELECT token, path FROM web_attachments WHERE retained = 1 AND path IS NOT NULL",
                &[],
            )?;
            let update = "UPDATE web_attachments SET path = ? WHERE token = ?";
            sb_sqlite::check(&connection, update)?;
            for row in rows {
                let found = row_path(row.get("path"), "to")?;
                let inside = fs_safety::relative(&from, &found);
                // A reference to the caller's own file is not ours to move.
                if inside.is_empty() || fs_safety::leaves(&inside) {
                    continue;
                }
                let token = row.get("token").cloned().unwrap_or(Value::Null);
                let moved = Value::from(path::join(&[&to, &inside]));
                match buffer_bytes(&token) {
                    // `run` binds no blob: only this row can have one for a token.
                    Some(blob) => {
                        let moved = path::join(&[&to, &inside]);
                        connection.execute(update, rusqlite::params![moved, blob])?;
                    }
                    None => {
                        run(&connection, update, &[moved, token])?;
                    }
                }
            }
            pragma(&connection, "wal_checkpoint(TRUNCATE)")?;
        }
        remove_sidecars(&file)
    })
}

/// The table of rebasers is a plain object in the original: a file named after a member of
/// `Object.prototype` finds that member there, and some of them throw when called.
fn inherited_rebaser(name: &str) -> Result<(), Error> {
    if !PROTOTYPE_MEMBERS.contains(&name) {
        return Ok(());
    }
    match name {
        "constructor" | "isPrototypeOf" | "toString" => Ok(()),
        "__proto__" => Err(Error::Type("rebase is not a function".to_owned())),
        "toLocaleString" => Err(Error::Type(
            "Object.prototype.toLocaleString called on null or undefined".to_owned(),
        )),
        _ => Err(Error::Type(
            "Cannot convert undefined or null to object".to_owned(),
        )),
    }
}

fn stage_database(db: &Db, item: &Item, staged: &str) -> Result<u64, Error> {
    backup_sqlite_database(db, &item.backup_file, staged)?;
    let name = path::basename(&item.relative);
    if name == "web-attachments.db" {
        rebase_retained_attachment_paths(db, staged, &item.source_root_path, &item.root_path)?;
    } else {
        inherited_rebaser(name)?;
    }
    Ok(stat(staged)?.len())
}

fn stage_blob(item: &Item, expected: &str, staged: &str) -> Result<u64, Error> {
    let (bytes, sha256) = copy_runtime_blob(&item.backup_file, staged)?;
    if sha256 != expected {
        return Err(Error::Error(format!(
            "staged {staged} hashes {sha256}, not {expected}"
        )));
    }
    Ok(bytes)
}

fn stage_all(db: &Db, plan: &Plan, staging: &mut Staging) -> Result<(), Error> {
    for (index, item) in plan.items.iter().enumerate() {
        // The index is in the name: two destinations never share a staging file.
        let staged = format!("{}.restore-{}-{index}.tmp", item.target(), staging.stamp);
        let bytes = match &item.sha256 {
            None => stage_database(db, item, &staged)?,
            Some(sha256) => stage_blob(item, sha256, &staged)?,
        };
        staging.files.push(Staged {
            path: staged,
            bytes,
        });
    }
    Ok(())
}

pub(super) fn stage(
    db: &Db,
    plan: &Plan,
    options: &mut RestoreOptions<'_>,
) -> Result<Staging, Error> {
    let now = sb_js::test_clock::wall(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64),
    ) as u64;
    let mut staging = Staging {
        stamp: format!("{}-{}", base36(now), random_hex(4)),
        files: Vec::new(),
    };
    let done = stage_all(db, plan, &mut staging).and_then(|()| match &mut options.on_staged {
        Some(on_staged) => on_staged(),
        None => Ok(()),
    });
    if let Err(e) = done {
        staging.discard();
        return Err(Error::Error(format!(
            "Restore from {} failed while staging the replacements: {e}. Nothing was replaced; \
             every live database still holds what it held before.",
            options.backup_dir
        )));
    }
    Ok(staging)
}
