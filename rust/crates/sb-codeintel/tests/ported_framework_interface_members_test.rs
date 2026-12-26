//! `intelligence/csharp-deep-parser-members.test.ts`, "the framework knowledge built from the
//! parse".
#![allow(clippy::unwrap_used)]

mod fw_support;

use fw_support::*;
use sb_codeintel::intelligence::framework::framework_extractor_csharp::CSharpFrameworkExtractor;
use sb_codeintel::intelligence::framework::framework_types::{
    FrameworkPackageConfig, InterfaceInfo,
};
use sb_replay::TempDir;
use std::sync::OnceLock;

/// The interfaces the extractor lists for a folder holding `source` alone.
fn interfaces(source: &str, check: impl FnOnce(Vec<InterfaceInfo>) + 'static) {
    static GIT: OnceLock<TempDir> = OnceLock::new();
    GIT.get_or_init(|| install_git(NO_GIT));
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.join("Cellar.cs"), source).unwrap();
    let config = FrameworkPackageConfig {
        package_id: "core".to_owned(),
        display_name: "Orchard".to_owned(),
        source_language: "csharp".to_owned(),
        file_glob: "**/*.cs".to_owned(),
        ignore_globs: Vec::new(),
        repo_url: String::new(),
        version_detection: String::new(),
    };
    let extractor = CSharpFrameworkExtractor::new(real_root(&dir), config, "local");
    run(async move {
        check(extractor.extract().await.unwrap().interfaces);
    });
}

fn info(name: &str, methods: &[&str]) -> InterfaceInfo {
    InterfaceInfo {
        name: name.into(),
        namespace: "Orchard.Cellar".into(),
        methods: methods.iter().map(|m| (*m).into()).collect(),
    }
}

#[test]
fn lists_a_variant_interfaces_methods_and_the_namespace_of_the_type_after_it() {
    interfaces(
        "
namespace Orchard.Cellar
{
    public interface ISink<in T> { void Put(T jar); }
    public interface IShelf { void Plain(); }
}",
        |listed| {
            assert_eq!(
                listed,
                [info("ISink<T>", &["Put"]), info("IShelf", &["Plain"])]
            );
        },
    );
}

#[test]
fn lists_a_generic_method_of_an_interface_and_the_namespace_after_a_generic_class() {
    interfaces(
        "
namespace Orchard.Cellar
{
    public class Shelf { public T Pick<T>() { return default; } }
    public interface ICellar { T Take<T>(); void Plain(); }
}",
        |listed| assert_eq!(listed, [info("ICellar", &["Take", "Plain"])]),
    );
}
