//! What the project and the lease looked like when the lease was taken.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::dir::{Kind, read_dir_sorted};
use sb_js::path;
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::{date_now, sleep, start, yield_now};

use super::super::lease_seed_sidecar::{SeedMap, SeedStamp, set_stamp};
use super::super::workspace_change_review::hash_file;
use super::manager::Inner;
use super::seeding::{ctime_ms, map_with_concurrency};
use crate::error::Result;
use crate::fsx;

/// `<leaseRoot>/<lease-name>.tick`: the probe [`Inner::wait_for_seed_tick`] writes beside the
/// workspace.
const LEASE_TICK_SUFFIX: &str = ".tick";
/// FAT's two-second tick and a margin; past it the lease is handed out with a warning.
const SEED_TICK_WAIT_MS: f64 = 3_000.0;
const SEED_TICK_POLL_MS: f64 = 20.0;

/// Wider than FAT's two-second tick, with room for a clock a little ahead.
const SEED_SETTLED_MS: f64 = 5_000.0;

/// Did this path exist when the lease was taken? An unrecorded path answers nothing.
pub fn existed_at_seed(stamp: Option<&SeedStamp>) -> bool {
    stamp.is_some_and(|stamp| !stamp.absent)
}

/// Unchanged means all of them, and an absent stamp answers nothing. A stamp that carries `h`
/// was taken too soon after its file's last write to vouch alone.
pub fn stamp_unchanged(
    stamp: Option<&SeedStamp>,
    mtime_ms: f64,
    size: f64,
    ctime_ms: Option<f64>,
) -> bool {
    let Some(stamp) = stamp.filter(|stamp| !stamp.absent) else {
        return false;
    };
    if stamp.m != mtime_ms || stamp.s != size {
        return false;
    }
    // A seed from before ctime was recorded keeps behaving exactly as it did.
    stamp.c.is_nan() || ctime_ms.is_none_or(|c| stamp.c == c)
}

/// Make the post-seed snapshot describe the project as it was before seeding. Returns how many
/// paths were reconciled.
pub fn reconcile_seed_baseline(before_seed: &SeedMap, source_seed: &mut SeedMap) -> usize {
    let mut reconciled = 0;
    for (rel, before) in before_seed {
        let after = source_seed.get(rel);
        if let Some(after) = after
            && after.m == before.m
            && after.s == before.s
            && after.c == before.c
        {
            // A rewrite inside the tick of the file's last write moves no stamp.
            if before.h.is_none() || before.h == after.h {
                continue;
            }
            // Hashed before seeding and not after: the pre-seed hash is what the commit checks
            // the bytes against. Not counted as moved.
            if after.h.is_none() {
                set_stamp(source_seed, rel, before.clone());
                continue;
            }
        }
        // Moved, or deleted: the pre-seed stamp is the baseline.
        set_stamp(source_seed, rel, before.clone());
        reconciled += 1;
    }
    let created: Vec<String> = source_seed
        .keys()
        .filter(|rel| !before_seed.contains_key(*rel))
        .cloned()
        .collect();
    for rel in created {
        let absent = SeedStamp {
            m: f64::NAN,
            s: f64::NAN,
            c: f64::NAN,
            absent: true,
            h: None,
        };
        set_stamp(source_seed, &rel, absent);
        reconciled += 1;
    }
    reconciled
}

struct Walk {
    inner: Rc<Inner>,
    root: String,
    exclude_root: String,
    hash_fresh: bool,
    fresh_after_ms: f64,
    seeded: RefCell<SeedMap>,
    skipped: RefCell<Vec<String>>,
}

impl Walk {
    fn rel(&self, file: &str) -> String {
        fsx::relative(&self.root, file)
    }
}

fn walk(state: Rc<Walk>, dir: String) -> std::pin::Pin<Box<dyn Future<Output = Result<()>>>> {
    Box::pin(async move {
        let entries = match fsx::io(read_dir_sorted(&dir)).await {
            Ok(entries) => entries,
            Err(e) => {
                let rel = state.rel(&dir);
                let rel = if rel.is_empty() { "." } else { &rel };
                let why = fsx::error(&e, "scandir", &dir);
                state.skipped.borrow_mut().push(format!("{rel} ({why})"));
                return Ok(());
            }
        };
        let mut kept = Vec::new();
        for entry in entries {
            let full = path::join(&[&dir, &entry.name]);
            if state
                .inner
                .should_commit_entry(&state.exclude_root, &full)?
            {
                kept.push((full, entry.kind));
            }
        }
        let count = kept.len();
        let worker = move |index: usize| {
            let state = state.clone();
            let entry = kept.get(index).cloned();
            start(async move {
                let Some((full, kind)) = entry else {
                    return Ok(());
                };
                visit(state, full, kind).await
            })
        };
        start(map_with_concurrency(count, Rc::new(worker))).await
    })
}

async fn visit(state: Rc<Walk>, full: String, kind: Kind) -> Result<()> {
    if kind == Kind::Directory {
        return start(walk(state, full)).await;
    }
    if kind != Kind::File {
        return Ok(());
    }
    #[cfg(any(test, feature = "test-hooks"))]
    fsx::coarse_clock::stat_called(&full);
    let stat = fsx::io(std::fs::metadata(&full)).await;
    let st = match stat {
        Ok(st) => st,
        Err(e) => {
            let why = fsx::error(&e, "stat", &full);
            let rel = state.rel(&full);
            state.skipped.borrow_mut().push(format!("{rel} ({why})"));
            return Ok(());
        }
    };
    let (m, c) = (fsx::mtime_ms(&st), ctime_ms(&st, &full));
    let fresh = state.hash_fresh && m.max(c) > state.fresh_after_ms;
    let h = if fresh {
        Some(start(hash_file(full.clone())).await.unwrap_or_default())
    } else {
        None
    };
    let stamp = SeedStamp {
        m,
        s: st.len() as f64,
        c,
        absent: false,
        h,
    };
    set_stamp(&mut state.seeded.borrow_mut(), &state.rel(&full), stamp);
    Ok(())
}

/// `Date.now()` of the seed walk.
fn seed_now() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    return date_now() + fsx::coarse_clock::ahead_ms();
    #[cfg(not(any(test, feature = "test-hooks")))]
    date_now()
}

/// Records every seeded file's stamp, so a commit can tell an edit the user made during the run
/// from a file that merely shares the lease's timestamp.
pub(super) async fn snapshot_mtimes(
    inner: Rc<Inner>,
    root: String,
    exclude_root: String,
    hash_fresh: bool,
) -> Result<SeedMap> {
    let state = Rc::new(Walk {
        inner,
        root: root.clone(),
        exclude_root,
        hash_fresh,
        // Measured before the walk, as git measures a racily clean entry.
        fresh_after_ms: seed_now() - SEED_SETTLED_MS,
        seeded: RefCell::default(),
        skipped: RefCell::default(),
    });
    if fsx::exists(&root) {
        start(walk(state.clone(), root.clone())).await?;
    }
    let skipped = state.skipped.take();
    if !skipped.is_empty() {
        let meta: Meta = [
            ("root", MetaValue::from(root.as_str())),
            ("count", MetaValue::from(skipped.len() as f64)),
            (
                "sample",
                MetaValue::from(skipped.into_iter().take(5).collect::<Vec<_>>()),
            ),
        ]
        .into_iter()
        .collect();
        get_logger_safe().warn(
            "Seed snapshot skipped entries it could not stat — commit() will treat them conservatively",
            Some(meta),
        )?;
    }
    Ok(state.seeded.take())
}

/// Let the lease go only once its filesystem's clock has passed every stamp the seed wrote.
pub(super) async fn wait_for_seed_tick(
    workspace_path: String,
    lease_seed: Rc<SeedMap>,
) -> Result<()> {
    let mut newest = f64::NEG_INFINITY;
    for stamp in lease_seed.values() {
        if stamp.c > newest {
            newest = stamp.c;
        }
    }
    if newest == f64::NEG_INFINITY {
        return Ok(());
    }
    let probe = format!("{workspace_path}{LEASE_TICK_SUFFIX}");
    let waited = read_clock(&probe, newest, &workspace_path).await;
    let outcome = match waited {
        Err(error) => {
            let meta: Meta = [
                ("workspacePath", MetaValue::from(workspace_path.as_str())),
                ("error", MetaValue::from(error.to_string())),
            ]
            .into_iter()
            .collect();
            get_logger_safe()
                .warn(
                    "Could not read the lease's filesystem clock — an edit inside the seed's tick can read as untouched",
                    Some(meta),
                )
                .map_err(Into::into)
        }
        done => done,
    };
    // `fsp.rm(probe).catch(() => {})`.
    let _ = fsx::io(fsx::remove_file(&probe)).await;
    yield_now().await;
    outcome
}

/// The `try` of the wait: probes until the clock has passed `newest`.
async fn read_clock(probe: &str, newest: f64, workspace_path: &str) -> Result<()> {
    // Counted, not timed: a test's fake clock must not stop the count.
    let mut poll = 1.0;
    loop {
        fsx::io(fsx::write(
            probe,
            sb_js::number::number_to_string(poll).as_bytes(),
        ))
        .await?;
        let st = fsx::io(std::fs::metadata(probe))
            .await
            .map_err(|e| fsx::error(&e, "stat", probe))?;
        if ctime_ms(&st, probe) > newest {
            return Ok(());
        }
        if poll * SEED_TICK_POLL_MS >= SEED_TICK_WAIT_MS {
            break;
        }
        sleep(SEED_TICK_POLL_MS).await;
        poll += 1.0;
    }
    let meta: Meta = [
        ("workspacePath", MetaValue::from(workspace_path)),
        ("waitedMs", MetaValue::from(SEED_TICK_WAIT_MS)),
    ]
    .into_iter()
    .collect();
    get_logger_safe().warn(
        "The lease's filesystem clock never passed its seed — an edit inside that tick can read as untouched",
        Some(meta),
    )?;
    Ok(())
}
