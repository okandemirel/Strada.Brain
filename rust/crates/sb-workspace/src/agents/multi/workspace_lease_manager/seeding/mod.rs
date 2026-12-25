//! How a lease is filled: a git worktree or a copy of the tree, and the bounded walk both the
//! seeding and the commit use.

pub(super) mod temp_copy;
pub(super) mod worktree;

use std::cell::Cell;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::rc::Rc;

use sb_rt::{Task, start, try_all};

use crate::error::Result;
use crate::fsx;

/// How many filesystem operations the seed and commit walks keep in flight.
const WALK_CONCURRENCY: usize = 16;

/// `ctimeMs` of a stat.
pub(super) fn ctime_ms(stat: &fs::Metadata) -> f64 {
    fsx::coarse_ms(stat.ctime() as f64 * 1e3 + stat.ctime_nsec() as f64 / 1e6)
}

/// The `worker` of the items: called for one, it returns the running promise.
pub(super) type Worker = Rc<dyn Fn(usize) -> Task<Result<()>>>;

/// Run `worker` over `len` items with at most [`WALK_CONCURRENCY`] in flight.
pub(super) async fn map_with_concurrency(len: usize, worker: Worker) -> Result<()> {
    if len == 0 {
        return Ok(());
    }
    let next = Rc::new(Cell::new(0));
    let runners = (0..WALK_CONCURRENCY.min(len))
        .map(|_| {
            let (next, worker) = (next.clone(), worker.clone());
            start(async move {
                loop {
                    let index = next.replace(next.get() + 1);
                    if index >= len {
                        return Ok(());
                    }
                    worker(index).await?;
                }
            })
        })
        .collect();
    try_all(runners).await.map(|_: Vec<()>| ())
}
