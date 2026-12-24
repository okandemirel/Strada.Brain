//! Phase three: each live file renamed aside, the staged copy renamed into place, and every
//! original back if anything fails. The originals are deleted only once all are in place.

use std::path::Path;

use sb_js::path;
use sb_sqlite::{Db, exec, open_existing_database, pragma};

use super::plan::{Item, Plan};
use super::stage::Staging;
use super::{RestoreOptions, RestoreResult, Restored, RestoredLink};
use crate::Error;
use crate::fs_safety::{self, exists};
use crate::sqlite_copy::on_db;

/// Why another connection still has this database open, if one does. An exclusive lock in
/// WAL mode needs every other connection gone, not only idle.
pub fn attached_database_user(db: &Db, file: &str) -> Result<Option<String>, Error> {
    if !exists(file) {
        return Ok(None);
    }
    let file = file.to_owned();
    on_db(db, move || {
        // A file that cannot be opened is the staging check's to report.
        let Ok(connection) = open_existing_database(&file, false) else {
            return Ok(None);
        };
        let locked = pragma(&connection, "locking_mode = EXCLUSIVE")
            .map(drop)
            .and_then(|()| exec(&connection, "BEGIN EXCLUSIVE"))
            .and_then(|()| exec(&connection, "COMMIT"));
        let Err(e) = locked else {
            return Ok(None);
        };
        let code = e.code().unwrap_or_default();
        let busy =
            code.starts_with("SQLITE_BUSY") || code == "SQLITE_LOCKED" || code == "SQLITE_PROTOCOL";
        Ok(busy.then(|| format!("is still in use by another connection ({code})")))
    })
}

/// Refuse while any destination has a database user.
pub(super) fn assert_nothing_attached(
    db: &Db,
    plan: &Plan,
    options: &RestoreOptions<'_>,
) -> Result<(), Error> {
    if options.allow_attached_users {
        return Ok(());
    }
    let mut attached = Vec::new();
    for item in plan.items.iter().filter(|item| item.is_database()) {
        if let Some(reason) = attached_database_user(db, item.target())? {
            attached.push(format!("{} {reason}", item.target()));
        }
    }
    if attached.is_empty() {
        return Ok(());
    }
    Err(Error::Error(format!(
        "Restore from {} refused: {} database(s) still have a user attached — {}. Stop the \
         runtime (\"strada kill\") and retry; nothing was replaced, every live database still \
         holds what it held before.",
        options.backup_dir,
        attached.len(),
        attached.join("; ")
    )))
}

/// One destination's swap: what was moved aside, and whether the copy landed.
struct Swapped<'a> {
    item: &'a Item,
    /// From, to.
    asides: Vec<(String, String)>,
    placed: bool,
}

#[derive(Default)]
struct UndoLog<'a> {
    swaps: Vec<Swapped<'a>>,
    links: Vec<String>,
}

impl UndoLog<'_> {
    /// Undoes everything, newest first. Returns what could not be put back.
    fn roll_back(&self) -> Vec<String> {
        let mut unrecovered = Vec::new();
        let remove = |file: &str, unrecovered: &mut Vec<String>| {
            if let Err(e) = fs_safety::remove(file) {
                unrecovered.push(format!("{file} ({e})"));
            }
        };
        for link in self.links.iter().rev() {
            remove(link, &mut unrecovered);
        }
        for swapped in self.swaps.iter().rev() {
            if swapped.placed {
                remove(swapped.item.target(), &mut unrecovered);
            }
            for (from, to) in swapped.asides.iter().rev() {
                if let Err(e) = fs_safety::rename(to, from) {
                    unrecovered.push(format!("{to} could not be moved back to {from} ({e})"));
                }
            }
        }
        unrecovered
    }
}

/// Every replacement into place, then the links; every step logged before the next.
fn place<'a>(
    db: &Db,
    plan: &'a Plan,
    staging: &Staging,
    allow_attached: bool,
    log: &mut UndoLog<'a>,
) -> Result<(), Error> {
    for (item, staged) in plan.items.iter().zip(&staging.files) {
        // The last check before this file moves.
        if !allow_attached
            && item.is_database()
            && let Some(reason) = attached_database_user(db, item.target())?
        {
            return Err(Error::Error(format!(
                "{} {reason} — it was opened after the restore checked, so replacing it would \
                 leave that connection writing to a deleted file",
                item.target()
            )));
        }
        log.swaps.push(Swapped {
            item,
            asides: Vec::new(),
            placed: false,
        });
        let Some(swapped) = log.swaps.last_mut() else {
            continue;
        };
        // Its -wal and -shm go with it: a stale -wal would be replayed over the new file.
        for suffix in ["", "-wal", "-shm"] {
            let from = format!("{}{suffix}", item.target());
            if !exists(&from) {
                continue;
            }
            let to = format!("{from}.pre-restore-{}", staging.stamp);
            fs_safety::rename(&from, &to)?;
            swapped.asides.push((from, to));
        }
        fs_safety::rename(&staged.path, item.target())?;
        swapped.placed = true;
    }
    for link in plan.links.iter().filter(|link| !link.present) {
        sb_sqlite::make_dirs(&path::dirname(&link.link))?;
        fs_safety::symlink(&link.target, &link.link)?;
        log.links.push(link.link.clone());
    }
    Ok(())
}

/// A connection that opened a database between its check and its rename holds the aside now.
fn assert_asides_unused(db: &Db, log: &UndoLog<'_>) -> Result<(), Error> {
    let mut using = Vec::new();
    for swapped in log.swaps.iter().filter(|s| s.item.is_database()) {
        let target = swapped.item.target();
        let Some((_, aside)) = swapped.asides.iter().find(|(from, _)| from == target) else {
            continue;
        };
        if let Some(reason) = attached_database_user(db, aside)? {
            using.push(format!(
                "{target} {reason} through the file it was replaced from ({aside})"
            ));
        }
    }
    if using.is_empty() {
        return Ok(());
    }
    Err(Error::Error(format!(
        "{} database(s) were opened during the swap — {}",
        using.len(),
        using.join("; ")
    )))
}

pub(super) fn swap(
    db: &Db,
    plan: &Plan,
    staging: &Staging,
    options: &RestoreOptions<'_>,
) -> Result<RestoreResult, Error> {
    let allow_attached = options.allow_attached_users;
    let mut log = UndoLog::default();
    let mut swapped = place(db, plan, staging, allow_attached, &mut log);
    if swapped.is_ok() && !allow_attached {
        swapped = assert_asides_unused(db, &log);
    }
    if let Err(e) = swapped {
        let unrecovered = log.roll_back();
        staging.discard();
        let except = if unrecovered.is_empty() {
            String::new()
        } else {
            format!(", EXCEPT: {}", unrecovered.join("; "))
        };
        return Err(Error::Error(format!(
            "Restore from {} failed while replacing the destinations: {e}. Every destination \
             was rolled back to what it held before{except}.",
            options.backup_dir
        )));
    }
    // An original that cannot be deleted is residue beside a restored database.
    for (_, aside) in log.swaps.iter().flat_map(|s| &s.asides) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(Path::new(&format!("{aside}{suffix}")));
        }
    }
    let mut result = RestoreResult::default();
    for (item, staged) in plan.items.iter().zip(&staging.files) {
        let restored = Restored {
            source: item.backup_file.clone(),
            destination: item.target().to_owned(),
            bytes: staged.bytes,
            root: item.root.clone(),
            relative: item.relative.clone(),
        };
        if item.is_database() {
            result.databases.push(restored);
        } else {
            result.blobs.push(restored);
        }
    }
    result.links = plan
        .links
        .iter()
        .map(|link| RestoredLink {
            link: link.link.clone(),
            target: link.target.clone(),
            created: !link.present,
        })
        .collect();
    Ok(result)
}
