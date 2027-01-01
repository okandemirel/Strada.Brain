//! `fixtures/sb-app/W10-BOOT2/fake-git.sh` and its neighbours as a Windows program: a spawn there
//! finds an `.exe`, never a script. Named `git` it answers as the script does; by any other
//! name it fails.

use std::path::PathBuf;
use std::process::{Command, exit};

fn main() {
    let own = std::env::current_exe().unwrap();
    if !own.file_stem().is_some_and(|n| n.eq_ignore_ascii_case("git")) {
        exit(1);
    }
    let words: Vec<String> = std::env::args().skip(1).collect();
    let remote = ["fetch", "pull", "push", "ls-remote", "stash", "reset", "merge"];
    if words.iter().any(|w| remote.contains(&w.as_str())) {
        exit(0);
    }
    if words.first().is_some_and(|w| w == "clone") {
        clone(PathBuf::from(words.last().unwrap()));
        exit(0);
    }
    // The rest goes to the real git: the next one on PATH.
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .filter(|dir| Some(dir.as_path()) != own.parent())
        .map(|dir| dir.join("git.exe"))
        .find(|git| git.is_file())
        .unwrap();
    let status = Command::new(real).args(words).status().unwrap();
    exit(status.code().unwrap_or(1));
}

/// The invented package of the script's `clone`.
fn clone(into: PathBuf) {
    std::fs::create_dir_all(into.join("Runtime")).unwrap();
    std::fs::write(
        into.join("package.json"),
        r#"{"name":"com.invented.bell","version":"1.2.3"}"#,
    )
    .unwrap();
    for bell in 1..=60 {
        let text = format!(
            "namespace Invented.Bell.Tower{bell}\n{{\n    public abstract class InventedBellModule{bell} {{ public abstract void Ring(int times); }}\n    public interface IInventedBellPost{bell} {{ void Hang(InventedBellModule{bell} bell); }}\n}}\n"
        );
        std::fs::write(into.join(format!("Runtime/Bell{bell}.cs")), text).unwrap();
    }
}
