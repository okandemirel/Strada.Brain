//! An install from npm, global or inside a project: ask the registry, install, prove it boots,
//! and put the earlier version back when it does not.

use std::fs;
use std::io;
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf, is_separator};
use std::process::{Command, Stdio};

use sb_js::json::{self, Value};
use sb_js::{JsString, path};
use sb_log::logger::{Meta, get_logger_safe};
use sb_rt::{Task, date_now, start};

use crate::core::auto_updater::process::describe_failure;
use crate::core::auto_updater::{AutoUpdater, Check, InstallMethod, UpdateError, js};
use crate::core::update_history::{RollbackOutcome, record_update_event, update_event};

pub(crate) const VERSION_CHECK_TIMEOUT: f64 = 30_000.0;

const BACKUP_MANIFEST: &str = ".strada-update-backup-package.json";
const BACKUP_LOCKFILE: &str = ".strada-update-backup-package-lock.json";
const BACKUP_MODULES: &str = ".strada-update-backup-node_modules";

/// What undoes an install.
#[derive(Clone)]
enum Rollback {
    /// The owning project's files and copy of the package, from the backups.
    Local { owner: String },
    /// The global package at the version it had.
    Global { version: JsString },
}

fn exists(path_text: &str) -> bool {
    Path::new(path_text).exists()
}

fn rename(from: &str, to: &str) -> Result<(), UpdateError> {
    crate::core::crash::point("rename", to);
    fs::rename(from, to).map_err(|e| UpdateError::fs2(&e, "rename", from, to))
}

/// `rmSync(target, { recursive: true, force: true })`.
fn remove_tree(target: &str) -> Result<(), UpdateError> {
    crate::core::crash::point("remove", target);
    let removed = match fs::symlink_metadata(target) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(target),
        Ok(_) => sb_log::node_fs::remove_file(target),
        Err(error) => Err(error),
    };
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(UpdateError::fs(&error, "rm", target))
        }
        _ => Ok(()),
    }
}

/// `std::filesystem::weakly_canonical` of an absolute path: what is there of it with its links
/// resolved, then the rest as it is written.
fn weakly_canonical(target: &Path) -> io::Result<PathBuf> {
    let text = target.to_string_lossy();
    // A drive or a share, which only Windows has.
    let drive = match target.components().next() {
        Some(Component::Prefix(prefix)) => prefix.as_os_str().to_string_lossy(),
        _ => "".into(),
    };
    let below = text.strip_prefix(&*drive).unwrap_or(&text);
    let mut there = PathBuf::from(format!("{drive}{MAIN_SEPARATOR}"));
    let mut parts = below
        .split(is_separator)
        .filter(|p| !p.is_empty())
        .peekable();
    while let Some(part) = parts.peek() {
        let next = there.join(part);
        if !next.exists() {
            break;
        }
        there = next;
        parts.next();
    }
    let there = sb_log::node_fs::canonicalize(&there)?;
    let rest: Vec<&str> = parts.collect();
    let Some(last) = rest.last() else {
        return Ok(there);
    };
    let mut whole = path::join(&[&there.to_string_lossy(), &rest.join("/")]);
    // A path that ends in a folder's name says so.
    if (matches!(*last, "." | "..") || text.ends_with(is_separator))
        && !whole.ends_with(is_separator)
    {
        whole.push(MAIN_SEPARATOR);
    }
    Ok(whole.into())
}

/// The target of a link without the `\\?\` that Windows' `std` puts before an absolute one.
#[cfg(windows)]
fn as_libuv_reads(target: &Path) -> PathBuf {
    let text = target.to_string_lossy();
    match text.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}").into(),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).into(),
    }
}

/// `cpSync(from, to, { recursive: true })`: the modes of files are kept, a link is copied as a
/// link, and what it points to is made absolute.
fn copy_tree(from: &Path, to: &Path, below: bool) -> Result<(), UpdateError> {
    let fail =
        |e: io::Error| UpdateError::fs2(&e, "cp", &from.to_string_lossy(), &to.to_string_lossy());
    let found = fs::symlink_metadata(from).map_err(fail)?;
    if found.is_symlink() {
        let target = fs::read_link(from).map_err(fail)?;
        #[cfg(windows)]
        let target = as_libuv_reads(&target);
        let folder = from.parent().unwrap_or(Path::new("."));
        // Node resolves the link it is handed itself; those below it, the C++ library does.
        let target = if below {
            weakly_canonical(&folder.join(target)).map_err(fail)?
        } else if cfg!(windows) && target.is_absolute() {
            target
        } else {
            let texts = [folder.to_string_lossy(), target.to_string_lossy()];
            path::resolve(&[&texts[0], &texts[1]], String::new).into()
        };
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, to).map_err(fail)?;
        #[cfg(windows)]
        sb_log::node_fs::symlink(&target.to_string_lossy(), &to.to_string_lossy()).map_err(fail)?;
        return Ok(());
    }
    if found.is_dir() {
        fs::create_dir_all(to).map_err(fail)?;
        for entry in fs::read_dir(from).map_err(fail)? {
            let name = entry.map_err(fail)?.file_name();
            copy_tree(&from.join(&name), &to.join(&name), true)?;
        }
        return Ok(());
    }
    crate::core::crash::point("copy", &to.to_string_lossy());
    fs::copy(from, to).map(|_| ()).map_err(fail)
}

impl AutoUpdater {
    /// `npm root -g`, run on the spot.
    pub(crate) fn resolve_global_npm_root(&self) -> Option<String> {
        if let Some(resolver) = &self.0.options.global_npm_root_resolver {
            return resolver();
        }
        // As the original, whose call of `npm.cmd` without a shell gets no answer on Windows.
        if self.0.machine.host.platform() == "win32" {
            return None;
        }
        let output = Command::new("npm")
            .args(["root", "-g"])
            .env_clear()
            .envs(&self.0.machine.env)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let trimmed = sb_js::trim(&text);
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    /// The package that owns an install inside a project: the folder above the nearest
    /// `node_modules`, when it has a `package.json`; the root itself for a plain project.
    pub fn resolve_owning_package_root(install_root: &str) -> Option<String> {
        let resolved = path::resolve(&[install_root], || {
            std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let separator = std::path::MAIN_SEPARATOR_STR;
        let segments: Vec<&str> = resolved.split(std::path::MAIN_SEPARATOR).collect();
        let with_manifest =
            |dir: String| exists(&path::join(&[&dir, "package.json"])).then_some(dir);
        if let Some(i) = segments.iter().rposition(|s| *s == "node_modules") {
            let owner = segments
                .get(..i)
                .map(|s| s.join(separator))
                .filter(|o| !o.is_empty())
                .unwrap_or_else(|| separator.to_owned());
            return with_manifest(owner);
        }
        with_manifest(resolved)
    }

    /// The strada-brain version the owner has installed.
    fn get_installed_version_for(&self, owner_root: &str) -> Value {
        let candidates = [
            path::join(&[owner_root, "node_modules", "strada-brain", "package.json"]),
            path::join(&[self.get_install_root(), "package.json"]),
        ];
        candidates
            .iter()
            .filter_map(|file| js::read_json(file))
            .find_map(|pkg| pkg.get("version").filter(|v| js::truthy(Some(v))).cloned())
            .unwrap_or_else(|| Value::from("0.0.0"))
    }

    /// The published version of a dist-tag, falling back to `latest`.
    fn fetch_published_version(
        &self,
        dist_tag: &'static str,
    ) -> Task<Result<Option<String>, UpdateError>> {
        let me = self.clone();
        start(async move {
            let ask = async |tag: &str| {
                let spec = format!("strada-brain@{tag}");
                me.run_command(
                    "npm",
                    &["view", &spec, "version"],
                    VERSION_CHECK_TIMEOUT,
                    None,
                )
                .await
                .map(|output| AutoUpdater::parse_version_from_output(&output))
            };
            let mut version = ask(dist_tag).await?;
            if version.is_none() && dist_tag != "latest" {
                version = ask("latest").await?;
            }
            Ok(version)
        })
    }

    /// The package arm of `checkForUpdate`: part of its body, so no await of its own.
    pub(crate) fn check_npm(
        &self,
        current_version: Value,
    ) -> impl Future<Output = Result<Check, UpdateError>> + use<> {
        let me = self.clone();
        // The original asks in the body of `checkForUpdate` itself.
        let dist_tag = self.0.config.channel.as_str();
        let ask = move |tag: &str| {
            let spec = format!("strada-brain@{tag}");
            me.run_command(
                "npm",
                &["view", &spec, "version"],
                VERSION_CHECK_TIMEOUT,
                None,
            )
        };
        async move {
            let output = ask(dist_tag).await?;
            let mut remote = AutoUpdater::parse_version_from_output(&output);
            if remote.is_none() && dist_tag != "latest" {
                let output = ask("latest").await?;
                remote = AutoUpdater::parse_version_from_output(&output);
            }
            let Some(remote) = remote else {
                return Ok(Check {
                    available: false,
                    current_version,
                    latest_version: Value::Null,
                    latest_revision: None,
                    error: Some("Could not parse the latest published Strada version.".into()),
                });
            };
            Ok(Check {
                available: newer(&current_version, "current", &remote)?,
                current_version,
                latest_version: Value::from(remote.as_str()),
                latest_revision: None,
                error: None,
            })
        }
    }

    fn cleanup_npm_backups(&self, root: &str) {
        for name in [BACKUP_MANIFEST, BACKUP_LOCKFILE, BACKUP_MODULES] {
            // Stale backups are harmless.
            let _ = remove_tree(&path::join(&[root, name]));
        }
    }

    fn roll_back_install(&self, rollback: Rollback) -> Task<Result<(), UpdateError>> {
        let me = self.clone();
        start(async move {
            match rollback {
                Rollback::Local { owner } => {
                    let restored = me.restore_backups(&owner).await;
                    if let Err(error) = &restored {
                        let mut notice = JsString::from("Rollback failed: ");
                        notice.push(&error.message());
                        me.notify(&notice);
                    }
                    me.cleanup_npm_backups(&owner);
                    restored
                }
                Rollback::Global { version } => {
                    let mut spec = JsString::from("strada-brain@");
                    spec.push(&version);
                    let done = me
                        .run_command(
                            "npm",
                            &["install", "-g", &spec.to_string_lossy()],
                            me.step_timeout_ms(),
                            None,
                        )
                        .await;
                    if let Err(error) = &done {
                        let mut notice = JsString::from("Global rollback failed: ");
                        notice.push(&error.message());
                        me.notify(&notice);
                    }
                    done.map(|_| ())
                }
            }
        })
    }

    /// The body of the rollback's `try`.
    fn restore_backups(
        &self,
        owner: &str,
    ) -> impl Future<Output = Result<(), UpdateError>> + use<> {
        let me = self.clone();
        let owner = owner.to_owned();
        async move {
            let at = |name: &str| path::join(&[&owner, name]);
            let (package_backup, lock_backup, modules_backup) =
                (at(BACKUP_MANIFEST), at(BACKUP_LOCKFILE), at(BACKUP_MODULES));
            let modules = path::join(&[&owner, "node_modules", "strada-brain"]);
            if exists(&package_backup) {
                rename(&package_backup, &at("package.json"))?;
            }
            if exists(&lock_backup) {
                rename(&lock_backup, &at("package-lock.json"))?;
            }
            if exists(&modules_backup) {
                if exists(&modules) {
                    remove_tree(&modules)?;
                }
                rename(&modules_backup, &modules)?;
            }
            me.run_command("npm", &["install"], me.step_timeout_ms(), Some(&owner))
                .await?;
            Ok(())
        }
    }

    fn back_up(&self, owner: &str) -> Result<(), UpdateError> {
        let at = |name: &str| path::join(&[owner, name]);
        let modules = path::join(&[owner, "node_modules", "strada-brain"]);
        for (file, backup) in [
            (at("package.json"), at(BACKUP_MANIFEST)),
            (at("package-lock.json"), at(BACKUP_LOCKFILE)),
        ] {
            if exists(&file) {
                crate::core::crash::point("copy", &backup);
                fs::copy(&file, &backup)
                    .map_err(|e| UpdateError::fs2(&e, "copyfile", &file, &backup))?;
            }
        }
        if exists(&modules) {
            // Copied, not renamed: it is the folder this process runs from.
            let backup = at(BACKUP_MODULES);
            remove_tree(&backup)?;
            copy_tree(Path::new(&modules), Path::new(&backup), false)?;
        }
        Ok(())
    }

    /// `strada status` reads this history.
    fn record_npm(&self, kind: &str, from: &Value, to: &Value, reason: Option<JsString>) {
        record_update_event(
            &self.get_update_records_root(),
            update_event(
                date_now(),
                kind,
                Some(from.clone()),
                Some(to.clone()),
                reason.filter(|r| !r.is_empty()),
            ),
        );
    }

    /// Undoes a failed install, on record either way.
    fn roll_back_npm(
        &self,
        rollback: Option<Rollback>,
        from: Value,
        target: Value,
        why: &'static str,
    ) -> Task<Result<RollbackOutcome, UpdateError>> {
        let me = self.clone();
        start(async move {
            let Some(rollback) = rollback else {
                me.record_npm(
                    "failed",
                    &from,
                    &target,
                    Some(
                        format!("{why}; no earlier version recorded to roll back to")
                            .as_str()
                            .into(),
                    ),
                );
                return Ok(RollbackOutcome::None);
            };
            if let Err(error) = me.roll_back_install(rollback).await {
                let mut reason =
                    JsString::from(format!("{why}; the rollback did not complete: ").as_str());
                reason.push(&describe_failure(&error.message(), 300));
                me.record_npm("failed", &target, &from, Some(reason));
                return Err(error);
            }
            me.record_npm("rolled-back", &target, &from, Some(why.into()));
            Ok(RollbackOutcome::RolledBack)
        })
    }

    pub(crate) fn perform_npm_update(
        &self,
        method: InstallMethod,
    ) -> Task<Result<bool, UpdateError>> {
        let me = self.clone();
        start(async move {
            let tag = me.0.config.channel.as_str();
            let install = |t: &str| {
                let spec = format!("strada-brain@{t}");
                let mut args = vec!["install".to_owned()];
                if method == InstallMethod::NpmGlobal {
                    args.push("-g".to_owned());
                }
                args.push(spec);
                args
            };

            let mut rollback = None;
            // For a local install every command and backup belongs to the owning package.
            let mut owner_root: Option<String> = None;
            // The version a failed health check holds back.
            let pending = me.0.pending_version.borrow().clone();
            let mut target = js::present(Some(&pending))
                .cloned()
                .unwrap_or_else(|| format!("strada-brain@{tag}").as_str().into());
            let mut from = me.current_version_value();

            if method == InstallMethod::NpmLocal {
                let Some(owner) = Self::resolve_owning_package_root(me.get_install_root()) else {
                    me.notify(
                        &format!(
                            "Cannot update: no package.json owns {}, so there is no project to install into.",
                            me.get_install_root()
                        )
                        .as_str()
                        .into(),
                    );
                    return Ok(false);
                };
                owner_root = Some(owner.clone());

                // Versions are compared before anything is touched.
                let installed = me.get_installed_version_for(&owner);
                let published = me
                    .fetch_published_version(if tag == "latest" { "latest" } else { "stable" })
                    .await?;
                if let Some(published) = &published
                    && !newer(&installed, "current", published)?
                {
                    let mut notice = JsString::from("Strada ");
                    notice.push(&js::text(&installed));
                    notice.push_str(&format!(
                        " in {owner} is already at or ahead of the published {published} — nothing to install."
                    ));
                    me.notify(&notice);
                    return Ok(false);
                }
                if let Some(published) = published {
                    target = published.as_str().into();
                }
                from = installed;
                me.back_up(&owner)?;
                rollback = Some(Rollback::Local { owner });
            } else {
                let listed = me
                    .run_command(
                        "npm",
                        &["list", "-g", "strada-brain", "--json"],
                        VERSION_CHECK_TIMEOUT,
                        None,
                    )
                    .await;
                // Best effort only.
                let current_global = listed
                    .ok()
                    .and_then(|text| json::parse(&text).ok())
                    .and_then(|data| {
                        data.get("dependencies")?
                            .get("strada-brain")?
                            .get("version")
                            .cloned()
                    })
                    .filter(|v| js::truthy(Some(v)));
                if let Some(version) = current_global {
                    rollback = Some(Rollback::Global {
                        version: js::text(&version),
                    });
                    from = version;
                }
            }

            // A local install goes into the owning project; a global one takes no folder.
            let cwd = owner_root.clone();
            let run_install = |t: &str| {
                let args = install(t);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                me.run_command("npm", &args, me.step_timeout_ms(), cwd.as_deref())
            };

            if let Err(install_error) = run_install(tag).await {
                if tag != "latest" {
                    if run_install("latest").await.is_err() {
                        me.roll_back_npm(rollback, from, target, "npm install failed")
                            .await?;
                        return Err(install_error);
                    }
                } else {
                    me.roll_back_npm(rollback, from, target, "npm install failed")
                        .await?;
                    return Err(UpdateError::new(
                        "npm install failed for strada-brain@latest",
                    ));
                }
            }

            if let Err(health_error) = me.run_post_update_health_check().await {
                let mut meta = Meta::new();
                meta.insert("step", "the post-update health check");
                meta.insert(
                    "detail",
                    Value::String(describe_failure(&health_error.message(), 1200)),
                );
                let _ = get_logger_safe().warn("Auto-update step failed", Some(meta));
                let mut notice = JsString::from("Update installed but health check failed: ");
                notice.push(&describe_failure(&health_error.message(), 600));
                notice.push_str(". Rolling back...");
                me.notify(&notice);
                let outcome = match me
                    .roll_back_npm(
                        rollback,
                        from,
                        target.clone(),
                        "the post-update health check failed",
                    )
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        let mut notice = JsString::from("Rollback failed: ");
                        notice.push(&error.message());
                        me.notify(&notice);
                        RollbackOutcome::Incomplete
                    }
                };
                // The package installed, so this is the version failing, not the registry.
                me.hold_back(
                    &target,
                    "the post-update health check",
                    &health_error,
                    outcome,
                )?;
                return Err(health_error);
            }

            // From the owner's folder, which is where the backups were written.
            me.cleanup_npm_backups(owner_root.as_deref().unwrap_or(me.get_install_root()));

            me.record_npm("pulled", &from, &me.current_version_value(), None);
            Ok(true)
        })
    }
}

/// `isNewerVersion(current, remote)`, where `current` may not be text.
fn newer(current: &Value, name: &str, remote: &str) -> Result<bool, UpdateError> {
    match current.as_str() {
        Some(current) => Ok(AutoUpdater::is_newer_version(
            &current.to_string_lossy(),
            remote,
        )),
        None => Err(UpdateError::type_error(&format!(
            "{name}.split is not a function"
        ))),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use sb_js::json::Value;
    use sb_replay::{Case, Outcome, assert_replay};

    use super::*;

    fn texts(value: Option<&Value>) -> Vec<String> {
        let all = value.and_then(Value::as_array).unwrap();
        let text = |v: &Value| v.as_str().unwrap().to_string_lossy();
        all.iter().map(text).collect()
    }

    /// `fixtures/sb-app/W10-WIN3/record-copy-links.ts`.
    #[test]
    fn the_recorded_links_of_a_copy_replay_equal() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-app/W10-WIN3/copy-links.json");
        let report = assert_replay(&fixture, |case: &Case| {
            let temp = sb_replay::TempDir::new().unwrap();
            let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
            let named = root.to_str().unwrap();
            let at = |name: &str| path::join(&[named, name]);
            for file in texts(case.input.get("files")) {
                fs::create_dir_all(path::dirname(&at(&file))).unwrap();
                fs::write(at(&file), &file).unwrap();
            }
            let links = case.input.get("links").and_then(Value::as_object).unwrap();
            for (link, to) in links.iter() {
                let to = to.as_str().unwrap().to_string_lossy().replace("$R", named);
                sb_log::node_fs::symlink(&to, &at(&link.to_string_lossy())).unwrap();
            }
            if case.op == "remove" {
                remove_tree(&at("pkg")).unwrap();
                let there = fs::symlink_metadata(at("pkg")).is_ok();
                return Outcome::ok(vec![Value::from(there), Value::from(exists(&at("src/f")))]);
            }
            copy_tree(Path::new(&at("pkg")), Path::new(&at("copy")), false).unwrap();
            let links = texts(case.input.get("ask")).into_iter().map(|link| {
                let link = at(&link.replacen("pkg", "copy", 1));
                let to = fs::read_link(&link).unwrap();
                #[cfg(windows)]
                let to = as_libuv_reads(&to);
                let to = to.to_string_lossy().replace(named, "$R");
                Value::from(vec![Value::from(to), Value::from(exists(&link))])
            });
            Outcome::ok(links.collect::<Vec<_>>())
        });
        assert_eq!(report.total, 14, "{report}");
    }
}
