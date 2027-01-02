//! docs/contracts/clean-checkout.md for a run of programs: the checkout is watched, and a run
//! that ends with a new `.strada…` entry in it fails, naming the path. The original watches per
//! test file from vitest's worker setup; `cargo test` runs no such hook, so this watches one
//! command.

use std::path::{Path, PathBuf};

#[path = "../../../crates/sb-testkit/src/tests/helpers/checkout_runtime_entries.rs"]
mod checkout_runtime_entries;

pub use checkout_runtime_entries::{
    leaked_entries_message, new_runtime_entries, runtime_entries_in,
};

use crate::support::{Ctx, Failure, Result, command};

/// The watched directories with what they held before the run.
pub struct Watch {
    watched: Vec<(PathBuf, std::collections::BTreeSet<String>)>,
}

fn failed(root: &Path, error: &std::io::Error) -> Failure {
    crate::support::fs_failure(error, "scandir", root)
}

/// Lists each root once, by its real path.
pub fn watch(roots: &[&Path]) -> Result<Watch> {
    let mut watched: Vec<(PathBuf, std::collections::BTreeSet<String>)> = Vec::new();
    for root in roots {
        let real = sb_log::node_fs::canonicalize(root).map_err(|e| failed(root, &e))?;
        if watched.iter().all(|(r, _)| *r != real) {
            let before = runtime_entries_in(&real).map_err(|e| failed(&real, &e))?;
            watched.push((real, before));
        }
    }
    Ok(Watch { watched })
}

impl Watch {
    /// The new entries, as absolute paths.
    pub fn leaked(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for (root, before) in &self.watched {
            let new = new_runtime_entries(root, before).map_err(|e| failed(root, &e))?;
            out.extend(
                new.iter()
                    .map(|e| root.join(e).to_string_lossy().into_owned()),
            );
        }
        Ok(out)
    }
}

/// `cargo xtask clean-checkout -- <program> [args]`.
pub fn main(ctx: &mut Ctx<'_>, args: &[String]) -> Result<i32> {
    let words = match args.split_first() {
        Some((dashes, rest)) if dashes == "--" => rest,
        _ => args,
    };
    let Some((program, rest)) = words.split_first() else {
        ctx.error("usage: cargo xtask clean-checkout -- <program> [args]");
        return Ok(2);
    };
    let watch = watch(&[&ctx.cwd, &ctx.root])?;
    let status = command(program, &ctx.env)
        .args(rest)
        .current_dir(&ctx.cwd)
        .status()
        .map_err(|e| Failure(crate::support::spawn_failure(&e, "spawnSync", program)))?;
    let leaked = watch.leaked()?;
    if !leaked.is_empty() {
        ctx.error(&leaked_entries_message(&leaked));
        return Ok(1);
    }
    Ok(status.code().unwrap_or(1))
}
