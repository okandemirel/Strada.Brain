//! `src/vault/discovery.test.ts`. `listIndexableFiles` is the `files` of `scan_indexable_files`.

#![allow(clippy::unwrap_used)]

use std::fs;

use sb_contracts::vault::vault_interface::{VaultFile, VaultFileLang};
use sb_replay::TempDir;
use sb_retrieval::vault::discovery::scan_indexable_files;
use sb_retrieval::vault::path_policy::MAX_INDEXABLE_FILE_BYTES;

/// `symlinkSync`, on either system.
fn symlink(
    target: impl AsRef<std::path::Path>,
    link: impl AsRef<std::path::Path>,
) -> std::io::Result<()> {
    sb_log::node_fs::symlink(
        target.as_ref().to_str().unwrap(),
        link.as_ref().to_str().unwrap(),
    )
}

fn write(path: &str, content: impl AsRef<[u8]>) {
    fs::write(path, content).unwrap();
}

/// The tree and the folder a link in it points to, both removed on drop.
fn build_fixture_tree() -> (TempDir, TempDir) {
    let (root, outside) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write(&root.join("a.md"), "# a");
    fs::create_dir(root.join("src")).unwrap();
    write(&root.join("src/b.ts"), "export const b = 1;");
    fs::create_dir(root.join("node_modules")).unwrap();
    write(&root.join("node_modules/x.md"), "# dep");
    fs::create_dir(root.join(".git")).unwrap();
    write(&root.join(".git/y.md"), "# git");
    fs::create_dir(root.join(".strada")).unwrap();
    write(&root.join(".strada/z.md"), "# strada");
    write(&root.join("secrets.json"), "{}");
    write(&root.join("appsettings.production.json"), "{}");
    write(
        &root.join("big.md"),
        vec![0x61; MAX_INDEXABLE_FILE_BYTES as usize + 1],
    );
    write(&outside.join("outside.md"), "# outside");
    symlink(outside.join("outside.md"), root.join("linked.md")).unwrap();
    write(&root.join("image.png"), [0x89, 0x50, 0x4e, 0x47]);
    (root, outside)
}

fn list(root: &str) -> Vec<VaultFile> {
    let root = root.to_owned();
    sb_rt::run(async move { scan_indexable_files(&root).await.files }).unwrap()
}

fn sorted_paths(files: &[VaultFile]) -> Vec<&str> {
    let mut paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    paths
}

#[test]
fn includes_indexable_files_with_their_language() {
    let (root, _outside) = build_fixture_tree();
    let files = list(&root.path());
    let lang = |path: &str| {
        files
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.lang.clone())
    };
    assert_eq!(lang("a.md"), Some(VaultFileLang::Markdown));
    assert_eq!(lang("src/b.ts"), Some(VaultFileLang::Typescript));
}

#[test]
fn excludes_ignored_secret_oversized_linked_and_unknown_files() {
    let (root, _outside) = build_fixture_tree();
    let files = list(&root.path());
    let paths = sorted_paths(&files);
    for dir in ["node_modules/", ".git/", ".strada/"] {
        assert!(!paths.iter().any(|p| p.starts_with(dir)), "{dir}");
    }
    for name in [
        "secrets.json",
        "appsettings.production.json",
        "big.md",
        "linked.md",
        "image.png",
    ] {
        assert!(!paths.contains(&name), "{name}");
    }
    // Nothing unexpected slipped through.
    assert_eq!(paths, ["a.md", "src/b.ts"]);
}

#[test]
fn indexes_sources_that_merely_start_with_secret_or_credential() {
    let root = TempDir::new().unwrap();
    fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
    for name in [
        "SecretDoorTrigger.cs",
        "CredentialsPanel.cs",
        "DoorTrigger.cs",
        "secrets.md",
        "Credentials.cs",
    ] {
        write(
            &root.join(&format!("Assets/Scripts/{name}")),
            format!("// {name}\n"),
        );
    }
    let files = list(&root.path());
    assert_eq!(
        sorted_paths(&files),
        [
            "Assets/Scripts/CredentialsPanel.cs",
            "Assets/Scripts/DoorTrigger.cs",
            "Assets/Scripts/SecretDoorTrigger.cs",
        ]
    );
}

#[test]
fn returns_root_relative_paths_with_forward_slashes() {
    let (root, _outside) = build_fixture_tree();
    for f in list(&root.path()) {
        assert!(!f.path.starts_with('/'));
        assert!(!f.path.contains('\\'));
        assert!(!f.path.contains(&root.path()));
    }
}

// -- found by comparing with the original --------------------------------------------------------

/// The turns of the loop a walk of `root` takes: one for each `await` of a file call.
async fn turns(root: String) -> usize {
    let walk = sb_rt::start(async move { scan_indexable_files(&root).await });
    let ended = std::rc::Rc::new(std::cell::Cell::new(false));
    let end = ended.clone();
    drop(sb_rt::start(async move {
        walk.await;
        end.set(true);
    }));
    let mut count = 0;
    while !ended.get() {
        sb_rt::set_immediate().await;
        count += 1;
    }
    count
}

#[test]
fn each_directory_and_file_of_the_walk_is_awaited_from_the_system() {
    sb_rt::run(async {
        let root = TempDir::new().unwrap();
        write(&root.join("a.md"), "# a");
        let flat = turns(root.path()).await;
        fs::create_dir_all(root.join("src/deep")).unwrap();
        write(&root.join("src/deep/b.md"), "# b");
        fs::create_dir(root.join("src/empty")).unwrap();
        fs::create_dir(root.join("node_modules")).unwrap();
        // Three more directories are read and one more file is looked at.
        assert_eq!(turns(root.path()).await, flat + 4);
        // A root that is not there is a walk of one read, without the file of the flat one.
        assert_eq!(turns(root.join("none")).await, flat - 1);
    })
    .unwrap();
}
