//! `scripts/install-git-hooks.mjs`: installs the versioned hooks of `rust/xtask/git-hooks/` into
//! the directory git itself names.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use sb_js::path::{is_absolute, resolve};
use sb_log::node_fs;

use crate::support::{Ctx, Failure, Result, command_in, fs_failure, read_text};

const MARKER: &str = "strada-brain:managed-hook";

/// `None` outside a git checkout, or with no git: nothing to install into.
fn hooks_directory(ctx: &Ctx<'_>) -> Option<String> {
    let output = command_in("git", &ctx.env, &ctx.root)
        .args(["rev-parse", "--git-path", "hooks"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let out = String::from_utf8_lossy(&output.stdout);
    let out = sb_js::trim(&out);
    if is_absolute(out) {
        // Windows' `/hooks` has no drive, and is on the one the command stands on.
        return Some(if cfg!(windows) {
            resolve(&[&ctx.cwd.to_string_lossy(), out], String::new)
        } else {
            out.to_owned()
        });
    }
    Some(resolve(&[&ctx.root.to_string_lossy(), out], String::new))
}

pub fn main(ctx: &mut Ctx<'_>) -> Result<i32> {
    if ctx.var("CI").is_some_and(|v| !v.is_empty()) {
        return Ok(0);
    }
    let Some(hooks) = hooks_directory(ctx) else {
        return Ok(0);
    };
    node_fs::make_dirs(Path::new(&hooks))
        .map_err(|e| fs_failure(&e, "mkdir", Path::new(&hooks)))?;
    for (name, always) in [("pre-commit", true), ("pre-push", false)] {
        let source = PathBuf::from(sb_js::path::join(&[
            &ctx.root.to_string_lossy(),
            "rust/xtask/git-hooks",
            name,
        ]));
        let shown = resolve(&[&hooks, name], String::new);
        let target = Path::new(&shown);
        if !node_fs::exists(&source) {
            ctx.error(&format!(
                "[install-git-hooks] Source not found: {}",
                source.display()
            ));
            return Ok(1);
        }
        if !always && node_fs::exists(target) && !read_text(target)?.contains(MARKER) {
            ctx.log(&format!(
                "[install-git-hooks] Kept your own {name} hook at {shown}; not installing ours over it."
            ));
            continue;
        }
        let from = source.to_string_lossy();
        node_fs::copy_file(&from, &shown).map_err(|e| {
            // Windows' `copyfile` onto a folder is `EPERM`.
            let reason = if cfg!(windows) && target.is_dir() {
                "EPERM: operation not permitted".to_owned()
            } else {
                node_fs::reason(&e)
            };
            let call = format!("copyfile '{from}' -> '{shown}'");
            Failure(format!("{reason}, {}", node_fs::call(&call)))
        })?;
        node_fs::set_mode(target, 0o755).map_err(|e| fs_failure(&e, "chmod", target))?;
        ctx.log(&format!("[install-git-hooks] Installed {name} → {shown}"));
    }
    Ok(0)
}
