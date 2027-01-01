//! Phase one: every source and every destination checked before anything is touched.

use std::collections::HashMap;
use std::fs;

use sb_js::path;
use sb_sqlite::{Db, open_existing_database};

use super::{RestoreOptions, root_dir};
use crate::Error;
use crate::fs_safety::{
    self, InsideRoot, directory_is_case_insensitive, exists, file_sha256,
    real_path_as_far_as_it_exists, resolve_inside_root, stat,
};
use crate::inventory::{LinkEntry, walked_directories};
use crate::manifest::{BACKUP_MANIFEST_FILE, Entry, Manifest};
use crate::sqlite_copy::{integrity_verdict, on_db};

/// One thing to put back.
pub(super) struct Item {
    /// A blob has a digest; a database has none.
    pub sha256: Option<String>,
    pub root: String,
    pub relative: String,
    /// The copy inside the backup directory.
    pub backup_file: String,
    pub place: InsideRoot,
    /// The root it is restored into, and the one it was taken from.
    pub root_path: String,
    pub source_root_path: String,
}

impl Item {
    pub fn is_database(&self) -> bool {
        self.sha256.is_none()
    }

    pub fn target(&self) -> &str {
        self.place.target()
    }
}

/// A recorded link to a planned database.
pub(super) struct Link {
    /// Where the link goes, and the destination it leads to.
    pub link: String,
    pub target: String,
    /// Already there and leading to it: left alone.
    pub present: bool,
}

pub(super) struct Plan {
    pub items: Vec<Item>,
    pub links: Vec<Link>,
}

struct Planner<'a, 'o> {
    db: &'a Db,
    options: &'a RestoreOptions<'o>,
    manifest: &'a Manifest,
    walked: HashMap<(String, String), Vec<String>>,
    plan: Plan,
    problems: Vec<String>,
}

fn size_differs(found: u64, recorded: f64) -> Option<String> {
    (found as f64 != recorded).then(|| {
        format!(
            "is {found} bytes where the manifest recorded {} — the backup file changed",
            sb_js::number::number_to_string(recorded)
        )
    })
}

/// Why this backup file is not usable as a database, if it is not. An empty file opens as a
/// valid empty database, so it is refused by size.
fn unusable_database(db: &Db, file: &str, recorded: f64) -> Result<Option<String>, Error> {
    if let Some(why) = wrong_file(file, recorded)? {
        return Ok(Some(why));
    }
    // The size on disk is the recorded one by now.
    if recorded == 0.0 {
        return Ok(Some("is empty".to_owned()));
    }
    let file = file.to_owned();
    on_db(db, move || {
        let connection = match open_existing_database(&file, true) {
            Ok(connection) => connection,
            Err(e) => return Ok(Some(format!("cannot be opened ({e})"))),
        };
        Ok(match integrity_verdict(&connection) {
            Ok(verdict) if verdict == "ok" => None,
            Ok(verdict) => Some(format!("failed integrity_check ({verdict})")),
            Err(e) => Some(format!("is not a usable SQLite database ({e})")),
        })
    })
}

/// What rules a backup file out before its content is read.
fn wrong_file(file: &str, recorded: f64) -> Result<Option<String>, Error> {
    if !exists(file) {
        return Ok(Some("is missing from the backup".to_owned()));
    }
    let found = stat(file)?;
    if !found.is_file() {
        return Ok(Some("is not a file".to_owned()));
    }
    Ok(size_differs(found.len(), recorded))
}

/// Why this backup blob is not the bytes the manifest recorded, if it is not.
fn unusable_blob(file: &str, recorded: f64, sha256: &str) -> Result<Option<String>, Error> {
    if let Some(why) = wrong_file(file, recorded)? {
        return Ok(Some(why));
    }
    let digest = file_sha256(file)?;
    Ok((digest != sha256).then(|| {
        format!("hashes {digest} where the manifest recorded {sha256} — the backup file changed")
    }))
}

/// Does the symbolic link lead to the path `canonical` names? Followed hop by hop as paths:
/// the file it must reach may be the one about to be put back.
fn link_leads_to(link: &str, canonical: &str) -> Result<bool, Error> {
    let mut at = link.to_owned();
    for _ in 0..32 {
        let Ok(text) = fs::read_link(sb_log::node_fs::named(&at)) else {
            return Ok(false);
        };
        let dir = real_path_as_far_as_it_exists(&path::dirname(&at));
        let next = path::resolve(&[&dir, &text.to_string_lossy()], fs_safety::cwd);
        let key = path::join(&[
            &real_path_as_far_as_it_exists(&path::dirname(&next)),
            path::basename(&next),
        ]);
        if key == canonical
            || (directory_is_case_insensitive(&path::dirname(&key))?
                && key.to_lowercase() == canonical.to_lowercase())
        {
            return Ok(true);
        }
        at = next;
    }
    Ok(false)
}

/// Every key a destination must be unique under: its path, the inode of a file already there,
/// and the folded path where the filesystem folds case.
fn destination_keys(target: &str) -> Result<Vec<String>, Error> {
    let mut keys = vec![target.to_owned()];
    if let Ok(found) = fs::metadata(sb_log::node_fs::named(target))
        && let Ok((dev, ino)) = sb_log::node_fs::identity(&found, target)
    {
        keys.push(format!("inode:{dev}:{ino}"));
    }
    if directory_is_case_insensitive(&path::dirname(target))? {
        keys.push(format!("folded:{}", sb_js::to_lower_case(target)));
    }
    Ok(keys)
}

impl Planner<'_, '_> {
    fn root_path(&self, name: &str) -> Result<Option<String>, Error> {
        root_dir(self.options.overrides(), self.manifest, name, "paths[0]")
    }

    fn no_directory(root: &str) -> String {
        format!("{BACKUP_MANIFEST_FILE} names no directory for root \"{root}\"")
    }

    fn place_inside(
        &mut self,
        root: &str,
        root_path: &str,
        relative: &str,
    ) -> Result<InsideRoot, String> {
        let walked = self
            .walked
            .entry((root.to_owned(), root_path.to_owned()))
            .or_insert_with(|| walked_directories(root, root_path));
        resolve_inside_root(root_path, relative, walked)
    }

    /// The member inside the backup directory, or why it is not one. The leaf is part of the
    /// check: a member is a regular file inside the directory.
    fn member(&self, member: &str) -> Result<Result<String, String>, Error> {
        let dir = &self.options.backup_dir;
        let resolved = match resolve_inside_root(dir, member, &[]) {
            Ok(resolved) => resolved.target().to_owned(),
            Err(problem) => {
                let problem = problem.replacen("the root", "the backup directory", 1);
                return Ok(Err(format!("{member} {problem}")));
            }
        };
        let leaf = fs_safety::lstat(&resolved)?;
        if leaf.as_ref().is_some_and(fs::Metadata::is_symlink) {
            return Ok(Err(format!(
                "{member} is a symbolic link (to {}); a backup member must be a regular file \
                 inside the backup directory",
                real_path_as_far_as_it_exists(&resolved)
            )));
        }
        if leaf.is_some_and(|leaf| !leaf.is_file()) {
            return Ok(Err(format!(
                "{member} is not a regular file inside the backup directory"
            )));
        }
        let real = real_path_as_far_as_it_exists(&resolved);
        let inside = fs_safety::relative(&real_path_as_far_as_it_exists(dir), &real);
        if inside.is_empty() || fs_safety::leaves(&inside) {
            return Ok(Err(format!(
                "{member} resolves to {real}, outside the backup directory"
            )));
        }
        Ok(Ok(resolved))
    }

    /// A recorded link, resolved like a destination. Missing, it is put back; leading to the
    /// file, it is left; anything else there is refused.
    fn link(&mut self, target: &str, canonical: &str, link: &LinkEntry) -> Result<(), Error> {
        let Some(root_path) = self.root_path(&link.root)? else {
            self.problems.push(Self::no_directory(&link.root));
            return Ok(());
        };
        let place = match self.place_inside(&link.root, &root_path, &link.relative) {
            Ok(place) => place,
            Err(problem) => {
                self.problems.push(format!(
                    "the link {} in root \"{}\" (to {target}) {problem}",
                    link.relative, link.root
                ));
                return Ok(());
            }
        };
        let at = place.target();
        let present = match fs_safety::lstat(at)? {
            None => false,
            Some(leaf) if leaf.is_symlink() && link_leads_to(at, canonical)? => true,
            Some(leaf) => {
                let now = if leaf.is_symlink() {
                    "a link to somewhere else"
                } else if leaf.is_dir() {
                    "a directory"
                } else {
                    "a file"
                };
                self.problems.push(format!(
                    "{at} was a symbolic link to {target} when it was backed up and is now \
                     {now}; the runtime reads that database through it — move it aside and \
                     restore again"
                ));
                return Ok(());
            }
        };
        self.plan.links.push(Link {
            link: at.to_owned(),
            target: target.to_owned(),
            present,
        });
        Ok(())
    }

    fn entry(&mut self, entry: &Entry) -> Result<(), Error> {
        let Some(root_path) = self.root_path(&entry.root)? else {
            self.problems.push(Self::no_directory(&entry.root));
            return Ok(());
        };
        let backup_file = match self.member(&entry.backup)? {
            Ok(file) => file,
            Err(problem) => {
                self.problems.push(problem);
                return Ok(());
            }
        };
        let place = match self.place_inside(&entry.root, &root_path, &entry.relative) {
            Ok(place) => place,
            Err(problem) => {
                self.problems.push(format!(
                    "{} (for {} in root \"{}\") {problem}",
                    entry.backup, entry.relative, entry.root
                ));
                return Ok(());
            }
        };
        let unusable = match &entry.sha256 {
            None => unusable_database(self.db, &backup_file, entry.bytes)?,
            Some(sha256) => unusable_blob(&backup_file, entry.bytes, sha256)?,
        };
        if let Some(why) = unusable {
            self.problems
                .push(format!("{} (for {}) {why}", entry.backup, place.target()));
            return Ok(());
        }
        let source_root_path = self.manifest.root(&entry.root).unwrap_or(&root_path);
        let source_root_path = source_root_path.to_owned();
        let (target, canonical) = (place.target().to_owned(), place.canonical().to_owned());
        self.plan.items.push(Item {
            sha256: entry.sha256.clone(),
            root: entry.root.clone(),
            relative: entry.relative.clone(),
            backup_file,
            place,
            root_path,
            source_root_path,
        });
        for link in entry.links.iter().flatten() {
            self.link(&target, &canonical, link)?;
        }
        Ok(())
    }

    /// One destination, one source: two entries for one file would share a staging name and
    /// an aside name.
    fn refuse_duplicates(&mut self) -> Result<(), Error> {
        let mut taken: HashMap<String, usize> = HashMap::new();
        for (index, item) in self.plan.items.iter().enumerate() {
            let keys = destination_keys(item.place.canonical())?;
            let first = keys.iter().find_map(|key| taken.get(key));
            if let Some(first) = first.and_then(|&i| self.plan.items.get(i)) {
                self.problems.push(format!(
                    "{} is named twice by {BACKUP_MANIFEST_FILE} (as {}/{} and {}/{}, which are \
                     the same file on this filesystem) — one destination, one source",
                    item.target(),
                    first.root,
                    first.relative,
                    item.root,
                    item.relative
                ));
                continue;
            }
            for key in keys {
                taken.insert(key, index);
            }
        }
        Ok(())
    }
}

impl Plan {
    pub(super) fn make(
        db: &Db,
        options: &RestoreOptions<'_>,
        manifest: &Manifest,
    ) -> Result<Plan, Error> {
        let mut planner = Planner {
            db,
            options,
            manifest,
            walked: HashMap::new(),
            plan: Plan {
                items: Vec::new(),
                links: Vec::new(),
            },
            problems: Vec::new(),
        };
        let blobs = manifest.blobs.iter().flatten();
        for entry in manifest.databases.iter().chain(blobs) {
            planner.entry(entry)?;
        }
        planner.refuse_duplicates()?;
        if !planner.problems.is_empty() {
            return Err(Error::Error(format!(
                "Restore from {} refused: {} unusable source(s) — {}. Nothing was replaced; \
                 every live database still holds what it held before.",
                options.backup_dir,
                planner.problems.len(),
                planner.problems.join("; ")
            )));
        }
        Ok(planner.plan)
    }
}
