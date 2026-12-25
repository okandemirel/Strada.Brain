//! `generated-asset-guard.ts`: what every generator owes the asset it is about to (re)write.
//!
//! A failed regeneration must not delete the bound asset's `.meta`, a fallback must not
//! overwrite real art, a killed draw must not leave a truncated PNG beside a fresh meta, and
//! nothing is written outside `Assets/`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use sb_js::{JsString, path};
use sb_log::{Meta, get_logger_safe};
use sb_rt::common::rename::FsError;
use sb_verify::agents::autonomy::built_as_specified::{
    PngGrade, classify_png_bytes, is_placeholder_grade_png, measure_png_content,
};
use sha2::{Digest, Sha256};

use crate::fsx;

fn cwd() -> String {
    std::env::current_dir().map_or_else(|_| "/".to_owned(), |d| d.to_string_lossy().into_owned())
}

/// The real path of the nearest existing ancestor of `p` plus the rest: symlinked temp roots
/// (/var → /private/var) compare equal.
fn canonical(p: &str) -> String {
    let mut existing = path::resolve(&[p], cwd);
    let mut rest = String::new();
    while !fsx::exists(&existing) {
        let parent = path::dirname(&existing);
        if parent == existing {
            break;
        }
        let name = existing.strip_prefix(&parent).unwrap_or_default();
        rest = path::join(&[name, &rest]);
        existing = parent;
    }
    let real = std::fs::canonicalize(&existing)
        .map_or_else(|_| existing.clone(), |r| r.to_string_lossy().into_owned());
    if rest.is_empty() {
        real
    } else {
        path::join(&[&real, &rest])
    }
}

/// An error when `full_path` is not inside `<projectPath>/Assets/` (after `..` resolution).
#[must_use]
pub fn outside_assets_error(
    project_path: &str,
    full_path: &str,
    requested: &JsString,
) -> Option<JsString> {
    let assets = canonical(&path::join(&[project_path, "Assets"]));
    let rel = path::relative(&assets, &canonical(full_path), cwd);
    let drive = matches!(rel.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    if rel.is_empty() || rel.starts_with("..") || rel.starts_with('/') || drive {
        let mut out = JsString::from("Error: path \"");
        out.push(requested);
        let named = if rel.is_empty() {
            "the Assets folder itself"
        } else {
            &rel
        };
        out.push_str(&format!(
            "\" resolves outside Assets/ ({named}) — Unity would never import it."
        ));
        return Some(out);
    }
    None
}

/// Which generation last committed art at a path, as a monotonic tick.
///
/// Two generations against one path each snapshot the same original; a restore that would undo
/// someone else's committed work does nothing instead.
#[derive(Clone, Default)]
struct CommittedArt {
    tick: u64,
    digest: Option<String>,
    /// The committed `.meta`'s digest, so a damaged `.meta` is seen as damage.
    meta_digest: Option<String>,
    /// Whether a `.meta` was there when this was committed, apart from its digest.
    meta_present: bool,
    /// Copies a failed retention left behind, kept only so they can be removed.
    orphan_copies: Vec<String>,
    /// A copy of the committed pair, kept while another generation is still open.
    asset_copy: Option<String>,
    meta_copy: Option<String>,
    had_meta: bool,
}

thread_local! {
    static COMMITTED_AT: RefCell<HashMap<String, CommittedArt>> = RefCell::default();
    /// How many generations against a path have not settled yet.
    static OPEN_GENERATIONS: RefCell<HashMap<String, u64>> = RefCell::default();
    static GENERATION_TICK: Cell<u64> = const { Cell::new(0) };
}

fn tick() -> u64 {
    let next = GENERATION_TICK.get() + 1;
    GENERATION_TICK.set(next);
    next
}

fn open_generations(of: &str) -> Option<u64> {
    OPEN_GENERATIONS.with_borrow(|open| open.get(of).copied())
}

fn digest_of(file: &str) -> Option<String> {
    let bytes = fsx::read(file).ok()?;
    Some(
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// `randomUUID().slice(0, 8)`.
fn token() -> String {
    let mut bytes = [0_u8; 4];
    // Without a random source Node does not start.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn remove_best_effort(copies: impl IntoIterator<Item = Option<String>>) {
    for copy in copies.into_iter().flatten() {
        let _ = fsx::rm_force(&copy);
    }
}

/// The previous asset and `.meta` at a target, kept until the new draw is known good.
/// [`PreviousAsset::restore`] puts them back (or removes what a failed call minted);
/// [`PreviousAsset::commit`] forgets them.
pub struct PreviousAsset {
    full_path: String,
    had_asset: bool,
    had_meta: bool,
    asset_backup: String,
    meta_backup: String,
    done: bool,
    /// Where this instance sits in the order of generations at this path.
    started_at: u64,
    existing_is_real_art: bool,
}

impl PreviousAsset {
    /// # Errors
    ///
    /// What making the folder or copying the pair throws.
    pub fn new(full_path: &str) -> Result<PreviousAsset, FsError> {
        // A backup name of its own: two generations targeting one path must not share files.
        let started_at = tick();
        let open = open_generations(full_path).unwrap_or(0) + 1;
        OPEN_GENERATIONS.with_borrow_mut(|map| map.insert(full_path.to_owned(), open));
        let token = token();
        let mut previous = PreviousAsset {
            full_path: full_path.to_owned(),
            had_asset: fsx::exists(full_path),
            had_meta: fsx::exists(&format!("{full_path}.meta")),
            asset_backup: format!("{full_path}.strada-prev-{token}"),
            meta_backup: format!("{full_path}.meta.strada-prev-{token}"),
            done: false,
            started_at,
            existing_is_real_art: false,
        };
        fsx::mkdirs(&path::dirname(full_path))?;
        if previous.had_asset {
            fsx::copy_file(full_path, &previous.asset_backup)?;
        }
        if previous.had_meta {
            fsx::copy_file(&format!("{full_path}.meta"), &previous.meta_backup)?;
        }
        previous.existing_is_real_art = previous.grades_as_art();
        Ok(previous)
    }

    /// Whether real (non-placeholder) art already sat at the target, measured at construction
    /// and by the backup's bytes, not its name.
    #[must_use]
    pub fn existing_is_real_art(&self) -> bool {
        self.existing_is_real_art
    }

    fn grades_as_art(&self) -> bool {
        let path = self.full_path.as_bytes();
        let png = path
            .last_chunk::<4>()
            .is_some_and(|tail| tail.eq_ignore_ascii_case(b".png"));
        if !self.had_asset || !png {
            return false;
        }
        fsx::read(&self.asset_backup).is_ok_and(|bytes| classify_png_bytes(&bytes) == PngGrade::Art)
    }

    /// Is the file at the target byte-for-byte what was already there? False when there was
    /// nothing there before.
    #[must_use]
    pub fn unchanged_since_backup(&self) -> bool {
        if !self.had_asset {
            return false;
        }
        match (fsx::read(&self.full_path), fsx::read(&self.asset_backup)) {
            (Ok(now), Ok(before)) => now == before,
            _ => false,
        }
    }

    /// Put the previous pair back; remove a newly minted pair when there was none.
    ///
    /// # Errors
    ///
    /// What a copy or a removal throws; the backups then stay.
    pub fn restore(&mut self) -> Result<(), FsError> {
        if self.done {
            return Ok(());
        }
        let full = self.full_path.clone();
        let meta = format!("{full}.meta");
        // Someone else's committed art is not ours to undo.
        let newer = COMMITTED_AT.with_borrow(|at| at.get(&full).cloned());
        if let Some(newer) = newer.filter(|n| n.tick > self.started_at) {
            // The pair, not the image alone; and absence is a state.
            let asset_intact = newer.digest.is_some() && digest_of(&full) == newer.digest;
            let meta_intact = if newer.meta_present {
                newer.meta_digest.is_some() && digest_of(&meta) == newer.meta_digest
            } else {
                !fsx::exists(&meta)
            };
            if asset_intact && meta_intact {
                self.settle();
                return Ok(());
            }
            if let Some(copy) = newer.asset_copy.as_deref().filter(|c| fsx::exists(c)) {
                if !asset_intact {
                    fsx::copy_file(copy, &full)?;
                }
                match newer.meta_copy.as_deref().filter(|c| fsx::exists(c)) {
                    Some(meta_copy) if newer.had_meta => fsx::copy_file(meta_copy, &meta)?,
                    _ if !newer.had_meta => fsx::rm_force(&meta)?,
                    _ => {}
                }
                self.settle();
                return Ok(());
            }
            // No retained copy: our snapshot predates their commit, so writing it would erase
            // committed art, unless our own backup is their bytes.
            if digest_of(&self.asset_backup) != newer.digest {
                let mut said = Meta::new();
                said.insert("path", full.as_str());
                let _ = get_logger_safe().warn(
                    "A generation failed over art another generation had committed, and no \
                     copy of it survives",
                    Some(said),
                );
                self.settle();
                return Ok(());
            }
        }
        if self.had_asset {
            fsx::copy_file(&self.asset_backup, &full)?;
        } else {
            fsx::rm_force(&full)?;
        }
        if self.had_meta {
            fsx::copy_file(&self.meta_backup, &meta)?;
        } else {
            fsx::rm_force(&meta)?;
        }
        // Only now: a restore that failed can be repeated, and keeps its backups.
        self.done = true;
        self.settle();
        Ok(())
    }

    /// The new pair is good; the backups go.
    pub fn commit(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        let full = self.full_path.clone();
        let meta = format!("{full}.meta");
        let mut record = CommittedArt {
            tick: tick(),
            digest: digest_of(&full),
            meta_digest: digest_of(&meta),
            meta_present: fsx::exists(&meta),
            ..CommittedArt::default()
        };
        let superseded = COMMITTED_AT.with_borrow(|at| at.get(&full).cloned());
        let old_copies = |s: &Option<CommittedArt>| {
            [
                s.as_ref().and_then(|s| s.asset_copy.clone()),
                s.as_ref().and_then(|s| s.meta_copy.clone()),
            ]
        };
        // While another generation is still open against this path, the committed pair itself
        // is kept: that generation may fail and need to put back what was committed.
        if open_generations(&full).unwrap_or(0) > 1 {
            let token = token();
            let asset_copy = format!("{full}.strada-committed-{token}");
            let meta_copy = format!("{full}.meta.strada-committed-{token}");
            // The pair or nothing.
            let retained = (|| -> Result<(), FsError> {
                fsx::copy_file(&full, &asset_copy)?;
                if fsx::exists(&meta) {
                    fsx::copy_file(&meta, &meta_copy)?;
                    record.meta_copy = Some(meta_copy.clone());
                    record.had_meta = true;
                }
                record.asset_copy = Some(asset_copy.clone());
                Ok(())
            })();
            if retained.is_err() {
                record.asset_copy = None;
                record.meta_copy = None;
                record.had_meta = false;
                remove_best_effort([Some(asset_copy), Some(meta_copy)]);
                // The previous commit's copies are not a restore source any more, but must
                // still be removed when the path settles.
                let older = superseded.iter().flat_map(|s| s.orphan_copies.clone());
                record.orphan_copies = old_copies(&superseded)
                    .into_iter()
                    .flatten()
                    .chain(older)
                    .collect();
            }
        }
        let secured = record.asset_copy.is_some();
        COMMITTED_AT.with_borrow_mut(|at| at.insert(full.clone(), record));
        // Only now are the previous commit's copies superseded.
        if secured || open_generations(&full).unwrap_or(0) <= 1 {
            remove_best_effort(old_copies(&superseded));
        }
        self.settle();
    }

    /// This generation is over: drop its backups, and the retained art if it was the last.
    fn settle(&mut self) {
        self.done = true;
        remove_best_effort([
            Some(self.asset_backup.clone()),
            Some(self.meta_backup.clone()),
        ]);
        let open = open_generations(&self.full_path)
            .unwrap_or(1)
            .saturating_sub(1);
        if open > 0 {
            OPEN_GENERATIONS.with_borrow_mut(|map| map.insert(self.full_path.clone(), open));
            return;
        }
        OPEN_GENERATIONS.with_borrow_mut(|map| map.remove(&self.full_path));
        let Some(record) = COMMITTED_AT.with_borrow(|at| at.get(&self.full_path).cloned()) else {
            return;
        };
        remove_best_effort(
            [record.asset_copy.clone(), record.meta_copy.clone()]
                .into_iter()
                .chain(record.orphan_copies.iter().cloned().map(Some)),
        );
        let settled = CommittedArt {
            tick: record.tick,
            digest: record.digest,
            meta_digest: record.meta_digest,
            meta_present: record.meta_present,
            ..CommittedArt::default()
        };
        COMMITTED_AT.with_borrow_mut(|at| at.insert(self.full_path.clone(), settled));
    }
}

/// Opaque pixels this share or below is a field of specks, not a sprite.
pub const MIN_OPAQUE_SHARE: f64 = 0.05;

/// Why a freshly drawn sprite file is not usable: a flat shape by the delivery gate's own rule,
/// a cut-out that is nearly all transparent, or a file the PNG reader cannot decode.
#[must_use]
pub fn unusable_sprite_reason(full_path: &str) -> Option<String> {
    let Ok(bytes) = fsx::read(full_path) else {
        return Some("the file could not be read".to_owned());
    };
    let Some(content) = measure_png_content(&bytes) else {
        return Some(
            "the file is not a decodable PNG (a draw interrupted mid-save, or an exotic encoding)"
                .to_owned(),
        );
    };
    if content.opaque_share < MIN_OPAQUE_SHARE {
        let percent = sb_js::number::to_fixed(content.opaque_share * 100.0, 1).unwrap_or_default();
        return Some(format!(
            "only {percent}% of the pixels are opaque — the cut-out removed the subject"
        ));
    }
    if is_placeholder_grade_png(full_path) {
        return Some(format!(
            "the pixels are a flat shape ({} colours, edges only on outlines) — a blank or \
             filtered draw",
            content.colours
        ));
    }
    None
}
