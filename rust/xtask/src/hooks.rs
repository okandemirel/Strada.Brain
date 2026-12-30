//! `scripts/install-git-hooks.mjs`: installs the versioned hooks of `rust/xtask/git-hooks/` into
//! the directory git itself names.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::support::{Ctx, Failure, Result, command, read_text};

const MARKER: &str = "strada-brain:managed-hook";

/// `None` outside a git checkout, or with no git: nothing to install into.
fn hooks_directory(ctx: &Ctx<'_>) -> Option<PathBuf> {
    let output = command("git", &ctx.env)
        .args(["rev-parse", "--git-path", "hooks"])
        .current_dir(&ctx.root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let out = String::from_utf8_lossy(&output.stdout);
    Some(ctx.root.join(sb_js::trim(&out)))
}

#[cfg(unix)]
fn make_executable(file: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> std::io::Result<()> {
    Ok(())
}

pub fn main(ctx: &mut Ctx<'_>) -> Result<i32> {
    if ctx.var("CI").is_some_and(|v| !v.is_empty()) {
        return Ok(0);
    }
    let Some(hooks) = hooks_directory(ctx) else {
        return Ok(0);
    };
    std::fs::create_dir_all(&hooks)?;
    for (name, always) in [("pre-commit", true), ("pre-push", false)] {
        let source = ctx.root.join("rust/xtask/git-hooks").join(name);
        let target = hooks.join(name);
        if !source.exists() {
            ctx.error(&format!(
                "[install-git-hooks] Source not found: {}",
                source.display()
            ));
            return Ok(1);
        }
        if !always && target.exists() && !read_text(&target)?.contains(MARKER) {
            ctx.log(&format!(
                "[install-git-hooks] Kept your own {name} hook at {}; not installing ours over it.",
                target.display()
            ));
            continue;
        }
        std::fs::copy(&source, &target)
            .map_err(|e| Failure(format!("{e}, copyfile '{}'", target.display())))?;
        make_executable(&target)?;
        ctx.log(&format!(
            "[install-git-hooks] Installed {name} → {}",
            target.display()
        ));
    }
    Ok(0)
}
