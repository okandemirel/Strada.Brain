//! Port of `intelligence/strada-core-extractor.test.ts`: the legacy extractor is the C#
//! extractor with the Core configuration. No test here makes a logger.

#![allow(clippy::unwrap_used)]

mod fw_support;

use std::sync::OnceLock;

use fw_support::*;
use sb_codeintel::intelligence::framework::framework_extractor_csharp::CSharpFrameworkExtractor;
use sb_codeintel::intelligence::framework::framework_package_configs::core_package_config;
use sb_replay::TempDir;

fn no_git() {
    static GIT: OnceLock<TempDir> = OnceLock::new();
    GIT.get_or_init(|| install_git(NO_GIT));
}

fn extractor(dir: &TempDir) -> CSharpFrameworkExtractor {
    CSharpFrameworkExtractor::new(real_root(dir), core_package_config(), "local")
}

#[test]
fn extracts_an_empty_snapshot_without_requiring_logger_initialization() {
    no_git();
    let dir = TempDir::new().unwrap();
    let extractor = extractor(&dir);
    run(async move {
        let snapshot = extractor.extract().await.unwrap();

        assert_eq!(snapshot.file_count, 0.0);
        assert_eq!(snapshot.classes, []);
        assert_eq!(snapshot.interfaces, []);
        assert!(snapshot.namespaces.is_empty());
    });
}

#[test]
fn skips_unreadable_files_without_throwing_when_logger_is_not_initialized() {
    no_git();
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.join("Runtime")).unwrap();
    // A link to nothing is found like a file and cannot be read.
    std::os::unix::fs::symlink("nowhere.cs", dir.join("Runtime/Broken.cs")).unwrap();
    let extractor = extractor(&dir);
    run(async move {
        let snapshot = extractor.extract().await.unwrap();

        assert_eq!(snapshot.file_count, 0.0);
        assert_eq!(snapshot.classes, []);
    });
}
