//! What the conformance guard's tests share: invented Unity projects on disk, the guard over
//! them and the tool calls it is told about.

#![allow(dead_code, clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::time::SystemTime;

pub use sb_config::config::strada_deps::StradaDepsStatus;
pub use sb_js::JsString;
pub use sb_js::json::{Object, Value};
pub use sb_replay::TempDir;
pub use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};

/// Every package installed, the framework outside the project.
pub fn deps() -> StradaDepsStatus {
    StradaDepsStatus {
        core_installed: true,
        core_path: Some("/core".into()),
        modules_installed: true,
        modules_path: Some("/modules".into()),
        mcp_installed: true,
        mcp_path: Some("/mcp".to_owned()),
        mcp_version: Value::from("1.0.0"),
        ..StradaDepsStatus::default()
    }
}

pub fn root() -> TempDir {
    TempDir::new().unwrap()
}

/// Writes `rel` under `root`, with its folders, and returns the full path.
pub fn write(root: &TempDir, rel: &str, body: impl AsRef<[u8]>) -> String {
    let path = root.join(rel);
    write_at(&path, body);
    path
}

pub fn write_at(path: &str, body: impl AsRef<[u8]>) {
    fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

pub fn mkdir(root: &TempDir, rel: &str) -> String {
    let path = root.join(rel);
    fs::create_dir_all(&path).unwrap();
    path
}

pub fn set_mtime(path: &str, at: SystemTime) {
    // Windows sets a time only through a handle that may write.
    let mut options = fs::File::options();
    options.read(true).write(cfg!(windows));
    #[cfg(windows)]
    {
        // `FILE_FLAG_BACKUP_SEMANTICS`, without which a directory is not opened.
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0200_0000);
    }
    options.open(path).unwrap().set_modified(at).unwrap();
}

/// A captured frame of this run, stamped now: as in the originals, it counts for a guard built
/// afterwards only through the gate's 2 s grace.
pub fn frame(root: &TempDir, rel: &str, body: &str) {
    let path = write(root, rel, body);
    set_mtime(&path, SystemTime::now());
}

pub fn options(root: &TempDir) -> ConformanceGuardOptions {
    ConformanceGuardOptions {
        project_path: Some(root.path()),
        enabled: Some(true),
        ..ConformanceGuardOptions::default()
    }
}

pub fn guard_with(options: ConformanceGuardOptions) -> StradaConformanceGuard {
    StradaConformanceGuard::new(Some(deps()), options)
}

/// The guard over the project in `root`, switched on.
pub fn guard_for(root: &TempDir) -> StradaConformanceGuard {
    guard_with(options(root))
}

pub fn obj<const N: usize>(fields: [(&str, Value); N]) -> Object {
    fields.into_iter().collect()
}

pub fn path_input(path: &str) -> Object {
    obj([("path", Value::from(path))])
}

pub fn track_out(
    guard: &StradaConformanceGuard,
    tool: &str,
    input: &Object,
    is_error: bool,
    output: &str,
) {
    guard
        .track_tool_call(tool, input, is_error, &JsString::from(output), None)
        .unwrap();
}

/// A successful call that printed nothing.
pub fn call(guard: &StradaConformanceGuard, tool: &str, input: &Object) {
    track_out(guard, tool, input, false, "");
}

pub fn wrote(guard: &StradaConformanceGuard, path: &str) {
    call(guard, "file_write", &path_input(path));
}

pub fn edited(guard: &StradaConformanceGuard, path: &str) {
    call(guard, "file_edit", &path_input(path));
}

pub fn read(guard: &StradaConformanceGuard, path: &str) {
    call(guard, "file_read", &path_input(path));
}

pub fn played(guard: &StradaConformanceGuard) {
    call(guard, "unity_playmode_verify", &Object::default());
}

/// `guard.getPrompt()`.
pub fn ask(guard: &StradaConformanceGuard) -> Option<String> {
    guard.get_prompt().unwrap()
}

/// `guard.getPrompt() ?? ""`.
pub fn prompt(guard: &StradaConformanceGuard) -> String {
    ask(guard).unwrap_or_default()
}

pub fn unmet(guard: &StradaConformanceGuard) -> Vec<String> {
    guard.unmet_delivery_conditions().unwrap()
}

#[track_caller]
pub fn has(text: &str, needle: &str) {
    assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
}

#[track_caller]
pub fn lacks(text: &str, needle: &str) {
    assert!(!text.contains(needle), "unwanted {needle:?} in:\n{text}");
}

/// `toEqual([expect.stringContaining(..), ..])`.
#[track_caller]
pub fn each_contains(found: &[String], needles: &[&str]) {
    assert_eq!(found.len(), needles.len(), "{found:?}");
    for (text, needle) in found.iter().zip(needles) {
        has(text, needle);
    }
}

pub const GAME_CONFIG_SCENE: &str = "  _gameConfig: {fileID: 11400000, guid: abc}";

/// `Assets/Modules/<name>Module/` with its config class, `asmdef` and config asset. Returns
/// the config class's path.
pub fn module(root: &TempDir, name: &str, asmdef: &str) -> String {
    let dir = format!("Assets/Modules/{name}Module");
    let config = write(
        root,
        &format!("{dir}/Scripts/{name}ModuleConfig.cs"),
        format!("public class {name}ModuleConfig : ModuleConfig {{}}"),
    );
    write(
        root,
        &format!("{dir}/Scripts/{asmdef}.asmdef"),
        format!("{{\"name\":\"{asmdef}\"}}"),
    );
    write(
        root,
        &format!("{dir}/{name}ModuleConfig.asset"),
        "%YAML 1.1",
    );
    config
}

/// A play-mode test assembly of module `<name>` holding one source file.
pub fn test_assembly(root: &TempDir, name: &str, asmdef: &str, file: &str, body: &str) {
    let dir = format!("Assets/Modules/{name}Module/Tests/Runtime");
    write(
        root,
        &format!("{dir}/{asmdef}.asmdef"),
        format!("{{\"name\":\"{asmdef}\"}}"),
    );
    write(root, &format!("{dir}/{file}"), body);
}

pub fn scene(root: &TempDir, name: &str, body: &str) {
    write(root, &format!("Assets/Scenes/{name}.unity"), body);
}
