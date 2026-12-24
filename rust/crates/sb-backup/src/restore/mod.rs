//! A restore, in an order that is the point: every source checked, every replacement staged
//! beside its destination, and only then the swap, with an undo log. A failure anywhere leaves
//! the live files as they were.

mod cli;
mod plan;
mod stage;
mod swap;

pub use cli::{
    ChecksumRow, ChecksumState, RestoreArgs, find_manifest_dir, parse_restore_args,
    run_restore_cli, verify_backup_checksums, verify_checksum_sidecar,
};
pub use swap::attached_database_user;

use sb_sqlite::{Db, acquire_maintenance_exclusion};

use crate::Error;
use crate::inventory::{MEMORY_ROOT_NAME, STRADA_HOME_ROOT_NAME, USER_HOME_ROOT_NAME};
use crate::manifest::{BACKUP_MANIFEST_FILE, Manifest, read_backup_manifest};
use plan::Plan;

#[derive(Default)]
pub struct RestoreOptions<'a> {
    /// The directory a backup wrote.
    pub backup_dir: String,
    /// Root label and the directory to restore it into; the others go back where the
    /// manifest says.
    pub roots: Vec<(String, String)>,
    /// Test surface: runs once everything is staged and before the first replacement.
    pub on_staged: Option<&'a mut dyn FnMut() -> Result<(), Error>>,
    /// Test surface: where the maintenance exclusion is taken, instead of the Strada home.
    pub maintenance_dir: Option<String>,
    /// Swap although a database still has a connection attached.
    pub allow_attached_users: bool,
}

impl RestoreOptions<'_> {
    /// `opts.roots`, which the command line leaves out when it is empty.
    pub(crate) fn overrides(&self) -> Option<&[(String, String)]> {
        (!self.roots.is_empty()).then_some(&self.roots)
    }
}

/// One file put back.
#[derive(Clone, Debug)]
pub struct Restored {
    /// The copy inside the backup.
    pub source: String,
    pub destination: String,
    pub bytes: u64,
    pub root: String,
    pub relative: String,
}

/// A link a restored database is read through.
#[derive(Clone, Debug)]
pub struct RestoredLink {
    pub link: String,
    pub target: String,
    /// False when it was there already and led to the target.
    pub created: bool,
}

#[derive(Debug, Default)]
pub struct RestoreResult {
    pub databases: Vec<Restored>,
    pub blobs: Vec<Restored>,
    pub links: Vec<RestoredLink>,
}

/// The members of `Object.prototype`: a manifest's root label or file name that is one of them
/// finds it in the original's plain objects.
pub(crate) const PROTOTYPE_MEMBERS: &[&str] = &[
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// What an inherited member is, as Node names it in an argument error.
fn inherited(name: &str) -> &'static str {
    match name {
        "__proto__" => "an instance of Object",
        "constructor" => "function Object",
        _ => "function",
    }
}

/// `opts.roots?.[root] ?? manifest.roots[root]`. `argument` names the parameter of `path` that
/// an inherited member would be handed to; one in `overrides` hides the manifest's own root.
pub(crate) fn root_dir(
    overrides: Option<&[(String, String)]>,
    manifest: &Manifest,
    name: &str,
    argument: &str,
) -> Result<Option<String>, Error> {
    let mut given = overrides.unwrap_or_default().iter();
    if let Some((_, dir)) = given.find(|(n, _)| n == name) {
        return Ok(Some(dir.clone()));
    }
    let recorded = manifest.root(name);
    let hidden = overrides.is_some() || recorded.is_none();
    if !hidden || !PROTOTYPE_MEMBERS.contains(&name) {
        return Ok(recorded.map(str::to_owned));
    }
    let what = match inherited(name) {
        "function" => format!("function {name}"),
        other => other.to_owned(),
    };
    Err(Error::Type(format!(
        "The \"{argument}\" argument must be of type string. Received {what}"
    )))
}

/// `restoreRuntimeData(opts)`.
pub fn restore_runtime_data(
    db: &Db,
    mut options: RestoreOptions<'_>,
) -> Result<RestoreResult, Error> {
    let manifest = read_backup_manifest(&options.backup_dir)?;
    let plan = Plan::make(db, &options, &manifest)?;
    let backup_dir = options.backup_dir.clone();
    let refused = |why: &str| {
        Error::Error(format!(
            "Restore from {backup_dir} refused: {why}. Nothing was replaced; every live \
             database still holds what it held before."
        ))
    };
    // The Strada home is the one directory every installation has.
    let mut maintenance_dir = options.maintenance_dir.clone();
    for name in [STRADA_HOME_ROOT_NAME, USER_HOME_ROOT_NAME, MEMORY_ROOT_NAME] {
        if maintenance_dir.is_none() {
            maintenance_dir = root_dir(options.overrides(), &manifest, name, "path")?;
        }
    }
    let Some(maintenance_dir) =
        maintenance_dir.or_else(|| plan.items.first().map(|item| item.root_path.clone()))
    else {
        return Err(Error::Error(format!(
            "Restore from {backup_dir} refused: {BACKUP_MANIFEST_FILE} names nothing to restore"
        )));
    };
    // The exclusion first: it keeps a second restore out between the check and the swap.
    let mut exclusion = acquire_maintenance_exclusion(&maintenance_dir, "restore")
        .map_err(|e| refused(e.message()))?;
    let outcome = replace(db, &plan, &mut options);
    exclusion.release()?;
    outcome
}

/// Stage every replacement, then swap them in, under the exclusion.
fn replace(db: &Db, plan: &Plan, options: &mut RestoreOptions<'_>) -> Result<RestoreResult, Error> {
    swap::assert_nothing_attached(db, plan, options)?;
    let staged = stage::stage(db, plan, options)?;
    // The check before staging describes an instant that has passed.
    if let Err(e) = swap::assert_nothing_attached(db, plan, options) {
        staged.discard();
        return Err(e);
    }
    swap::swap(db, plan, &staged, options)
}
