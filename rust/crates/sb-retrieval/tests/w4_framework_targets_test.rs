//! `framework-vault-targets.test.ts`. The two cases that read `src/core/bootstrap.ts` as text
//! wait for the boot code to be ported.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use sb_config::config::strada_deps::{
    StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_contracts::vault::vault_interface::IVault;
use sb_js::JsString;
use sb_js::json::Value;
use sb_retrieval::vault::framework_vault_targets::{
    FrameworkTargetState, FrameworkVaultTarget, framework_vault_targets,
};
use sb_retrieval::vault::unity_project_vault::UnityProjectVault;
use sb_rt::run;
use w4::vaults::*;

const BRAIN: &str = "/repos/Strada.Brain";

fn deps() -> StradaDepsStatus {
    StradaDepsStatus {
        core_installed: true,
        core_path: Some(JsString::from("/repos/Strada.Core")),
        modules_installed: true,
        modules_path: Some(JsString::from("/repos/Strada.Modules")),
        mcp_installed: true,
        mcp_path: Some("/repos/Strada.MCP".to_owned()),
        ..StradaDepsStatus::default()
    }
}

fn targets(deps: &StradaDepsStatus) -> Vec<FrameworkVaultTarget> {
    framework_vault_targets(Some(deps), Some(BRAIN))
}

fn named(targets: &[FrameworkVaultTarget], name: &str) -> FrameworkVaultTarget {
    targets.iter().find(|t| t.name == name).cloned().unwrap()
}

fn names(targets: &[FrameworkVaultTarget]) -> Vec<&str> {
    targets.iter().map(|t| t.name.as_str()).collect()
}

fn keeps(target: &FrameworkVaultTarget, path: &str) -> bool {
    (target.include_path.as_ref().unwrap())(path)
}

#[test]
fn covers_the_frameworks_a_plan_is_written_against_and_this_system_itself() {
    assert_eq!(
        names(&targets(&deps())),
        [
            "Strada.Brain",
            "Strada.Core",
            "Strada.Modules",
            "Strada.MCP"
        ]
    );
}

#[test]
fn skips_a_package_that_is_not_installed() {
    let deps = StradaDepsStatus {
        modules_installed: false,
        ..deps()
    };
    assert!(!names(&targets(&deps)).contains(&"Strada.Modules"));
}

#[test]
fn indexes_a_shared_folder_once() {
    let deps = StradaDepsStatus {
        core_path: Some(JsString::from("/repos/shared")),
        mcp_path: Some("/repos/shared/".to_owned()),
        ..deps()
    };
    let shared = targets(&deps)
        .iter()
        .filter(|t| t.root_path == "/repos/shared")
        .count();
    assert_eq!(shared, 1);
}

#[test]
fn survives_a_boot_with_no_framework_information_at_all() {
    assert!(framework_vault_targets(None, None).is_empty());
    assert!(framework_vault_targets(None, Some("  ")).is_empty());
}

fn checkout(path: &str) -> Option<StradaFrameworkCheckout> {
    Some(StradaFrameworkCheckout {
        path: path.to_owned(),
        source: StradaDepInstallSource::SiblingCheckout,
        version: Value::String(JsString::from("1.0.0")),
        commit: Some("abc1234".to_owned()),
    })
}

#[test]
fn registers_modules_from_its_checkout_when_the_project_does_not_have_it() {
    let deps = StradaDepsStatus {
        modules_installed: false,
        modules_path: None,
        modules_checkout: checkout("/work/Strada.Modules"),
        ..deps()
    };
    let modules = named(&targets(&deps), "Strada.Modules");
    assert_eq!(modules.root_path, "/work/Strada.Modules");
    assert!(modules.state == Some(FrameworkTargetState::Available));
}

#[test]
fn prefers_the_copy_the_project_compiles_against_over_the_checkout() {
    let deps = StradaDepsStatus {
        core_checkout: checkout("/work/Strada.Core"),
        modules_checkout: checkout("/work/Strada.Modules"),
        ..deps()
    };
    let all = targets(&deps);
    for name in ["Strada.Core", "Strada.Modules"] {
        let target = named(&all, name);
        assert_eq!(target.root_path, format!("/repos/{name}"));
        assert!(target.state == Some(FrameworkTargetState::Installed));
    }
}

#[test]
fn scopes_a_framework_vault_to_runtime_editor_documentation_and_readmes() {
    let all = targets(&deps());
    let core = named(&all, "Strada.Core");
    let modules = named(&all, "Strada.Modules");
    let mcp = named(&all, "Strada.MCP");
    for kept in [
        "Runtime/ECS/Query/QueryBuilder.cs",
        "Editor/Headless/SceneSpec.cs",
        "Documentation~/DI.md",
        "README.md",
    ] {
        assert!(keeps(&core, kept), "{kept}");
    }
    for dropped in [
        "docs/retro.md",
        "analysis/heap-profile.md",
        "notes/scratch.md",
        "plans/todo.md",
        "reports/summary.md",
        "SecurityReports/scan.md",
        "dist/index.js",
        "Tests/Runtime/QueryTests.cs",
        "CHANGELOG.md",
    ] {
        assert!(!keeps(&core, dropped), "{dropped}");
    }
    assert!(keeps(
        &modules,
        "ScreenModule/Runtime/Services/IScreenService.cs"
    ));
    assert!(keeps(&modules, "ScreenModule/README.md"));
    assert!(keeps(&mcp, "src/tools/scene/scene-build.ts"));
    assert!(keeps(&mcp, "unity-package/com.strada.mcp/Editor/Bridge.cs"));
    assert!(!keeps(&mcp, "notes/campaign.md"));
    assert!(!keeps(&mcp, "dist/index.js"));
    assert!(named(&all, "Strada.Brain").include_path.is_none());
}

#[test]
fn leaves_out_the_run_note_folders_at_the_package_root_only() {
    let all = targets(&deps());
    let core = named(&all, "Strada.Core");
    let modules = named(&all, "Strada.Modules");
    let mcp = named(&all, "Strada.MCP");
    for kept in [
        "src/tools/analysis/code-quality.ts",
        "src/tools/analysis/rag-index.ts",
        "src/reports/summary.ts",
        "src/docs/index.ts",
    ] {
        assert!(keeps(&mcp, kept), "{kept}");
    }
    for kept in [
        "Runtime/Reports/ReportService.cs",
        "Runtime/Analysis/FrameStats.cs",
        "Editor/Plans/PlanWindow.cs",
        "Documentation~/notes/DI.md",
    ] {
        assert!(keeps(&core, kept), "{kept}");
    }
    assert!(keeps(&modules, "ScreenModule/Runtime/Docs/ScreenDocs.cs"));
    for dropped in [
        "analysis/heap-profile.md",
        "docs/plans/todo.md",
        "notes/Runtime/x.cs",
        "reports/Editor/y.md",
        "plans/README.md",
    ] {
        assert!(!keeps(&core, dropped), "{dropped}");
        assert!(!keeps(&mcp, dropped), "{dropped}");
    }
    assert!(!keeps(
        &modules,
        "ScreenModule/Tests/Runtime/FakeScreenService.cs"
    ));
    assert!(!keeps(
        &mcp,
        "unity-package/com.strada.mcp/Tests/Editor/BridgeTests.cs"
    ));
    assert!(!keeps(&mcp, "src/tests/helpers.ts"));
}

#[test]
fn a_scoped_vault_indexes_only_what_its_scope_keeps_at_init_and_on_a_later_write() {
    let folder = Folder::new();
    folder.write(
        "Runtime/Service.cs",
        "namespace Fw { public class Service {} }\n",
    );
    folder.write("docs/leak.md", "# working notes\n");
    folder.write("README.md", "# Framework\n");
    let deps = StradaDepsStatus {
        core_path: Some(JsString::from(folder.root.as_str())),
        ..deps()
    };
    let target = named(&framework_vault_targets(Some(&deps), None), "Strada.Core");
    run(async move {
        let mut vault_deps = unity_deps(
            &folder,
            "generic:fwtest",
            &Embedding::new(),
            &Vectors::new(false),
        );
        vault_deps.include_path = target.include_path;
        let vault = UnityProjectVault::new(vault_deps).unwrap();
        vault.init().await.unwrap();
        assert_eq!(paths(&vault), ["README.md", "Runtime/Service.cs"]);
        folder.write("docs/later.md", "# another note\n");
        let changed = vault.clone().reindex_file("docs/later.md".to_owned()).await;
        assert!(!changed.unwrap());
        assert!(!paths(&vault).contains(&"docs/later.md".to_owned()));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}
