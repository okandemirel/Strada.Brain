//! `src/skills/`: skills described by a `SKILL.md`, from discovery to install.

use std::path::Path;
use std::rc::Rc;

use sb_log::node_fs::named;
use sb_log::runtime_paths;
use sb_proc::host::Host;
use sb_rt::common::strada_home_entry::resolve_strada_home_entry_in;
use sb_sqlite::Db;

use crate::env::{EnvHost, ProcessEnv};
use crate::error::SkillError;

pub mod bundled;
pub mod frontmatter_parser;
pub mod manager;
pub mod manifest;
pub mod project_files;
pub mod skill_config;
pub mod skill_entry_point;
pub mod skill_env_injector;
pub mod skill_gating;
pub mod skill_import_scan;
pub mod skill_installer;
pub mod skill_loader;
pub mod skill_manager;
pub mod skill_pin;
pub mod skill_registry_client;
pub mod skill_trust;
pub mod trust;

/// What the modules reach the process and the machine through.
#[derive(Clone)]
pub struct World {
    /// `process.env`.
    pub env: Rc<ProcessEnv>,
    /// Runs `which` and `git`; its environment is `env`.
    pub host: Rc<dyn Host>,
    /// The database thread of the trust store.
    pub db: Db,
}

impl World {
    pub fn system(env: Rc<ProcessEnv>, db: Db) -> Self {
        let host = EnvHost::system(env.clone());
        World { env, host, db }
    }

    /// `resolveStradaHomeEntry(name)` as `process.env` stands.
    pub fn strada_home_entry(&self, name: &str) -> String {
        let env: runtime_paths::Env = self.env.entries().into_iter().collect();
        // `os.homedir()`: `process.env.USERPROFILE` on Windows, `HOME` elsewhere.
        let home = self
            .env
            .get(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .unwrap_or_else(runtime_paths::home_dir);
        resolve_strada_home_entry_in(&env, &home, &[name])
    }
}

/// `readFile(path, "utf-8")`, failing as Node words it.
pub(crate) fn read_text(path: &str) -> Result<String, SkillError> {
    use std::io::Read;
    let mut file = std::fs::File::open(named(path)).map_err(|e| {
        // Windows refuses to open a directory; Node opens it and its read fails with `EISDIR`.
        if cfg!(windows)
            && e.kind() == std::io::ErrorKind::PermissionDenied
            && std::fs::metadata(named(path)).is_ok_and(|m| m.is_dir())
        {
            SkillError::fs(&sb_log::node_fs::node_error("EISDIR"), "read", None)
        } else {
            SkillError::fs(&e, "open", Some(path))
        }
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| SkillError::fs(&e, "read", None))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `mkdir(dir, { recursive: true })`.
pub(crate) fn make_dirs(dir: &str) -> Result<(), SkillError> {
    sb_log::node_fs::make_dirs(Path::new(dir)).map_err(|e| SkillError::fs(&e, "mkdir", Some(dir)))
}

/// `mkdir(dir, { recursive: true })` of `fs/promises`.
pub(crate) fn make_dirs_async(dir: &str) -> Result<(), SkillError> {
    if dir.contains('\0') {
        return Err(SkillError::Refused(sb_log::node_fs::null_byte_path(
            "path", dir,
        )));
    }
    sb_log::node_fs::make_dirs_promised(dir, 0o777)
        .map_err(|(e, stopped)| SkillError::fs(&e, "mkdir", Some(&stopped)))
}

/// `writeFile(path, data)`.
pub(crate) fn write_text(path: &str, data: &str) -> Result<(), SkillError> {
    use std::io::Write;
    let mut file =
        sb_log::node_fs::create(path).map_err(|e| SkillError::fs(&e, "open", Some(path)))?;
    file.write_all(data.as_bytes())
        .map_err(|e| SkillError::fs(&e, "write", None))
}

/// `rm(path, { recursive: true, force: true })`.
pub(crate) fn remove_all(path: &str) -> Result<(), SkillError> {
    let removed = match std::fs::symlink_metadata(named(path)) {
        Ok(found) if found.is_dir() => std::fs::remove_dir_all(named(path)),
        Ok(_) => std::fs::remove_file(named(path)),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if sb_log::node_fs::code(&e) != "ENOENT" => {
            Err(SkillError::fs(&e, "rm", Some(path)))
        }
        _ => Ok(()),
    }
}

pub(crate) fn to_iso_now() -> String {
    sb_js::date::to_iso_string(sb_rt::date_now()).unwrap_or_default()
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used)]
mod windows_tests {
    use super::{read_text, remove_all, write_text};

    #[test]
    fn a_file_is_named_as_node_names_it() {
        let dir = sb_replay::TempDir::new().unwrap();
        let of = |name: &str| format!("{}\\{name}", dir.path());
        write_text(&of("a."), "dot").unwrap();
        write_text(&of("a"), "plain").unwrap();
        assert_eq!(read_text(&of("a.")).unwrap(), "dot");
        remove_all(&of("a.")).unwrap();
        assert_eq!(read_text(&of("a")).unwrap(), "plain");
        // `rm` with `force` of a name that cannot be: Node's code for it is `ENOENT`.
        remove_all(&of("a*")).unwrap();
        // The path is told as the system was asked for it.
        let told = read_text(&of("no/./b")).unwrap_err().to_string();
        let end = format!("ENOENT: no such file or directory, open '{}'", of("no\\b"));
        assert_eq!(told, end);
    }
}
