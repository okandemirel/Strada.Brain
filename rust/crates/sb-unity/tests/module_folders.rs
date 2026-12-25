//! `module-folders.test.ts`. `readDeclaredModuleFolders` and `declarationPathFor` are not
//! ported: their cases ask `read_module_layout` for the folders and the file.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use common::{core, put};
use sb_js::{Regex, path};
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::module_folders::{
    CORE_INSTALL_PATH, DeclaredFolder, DeclaredLayout, FolderOwners, LAYOUT_DECLARATION_FILES,
    LayoutLookup, NodeFs, describe_framework_install, folder_for_component, folders_for_module,
    optional_folder_paths, parse_declared_folders, parse_folder_owners, read_layout_at,
    read_module_layout,
};

/// Every install of `core-declaration-fixture.ts` also writes the `package.json` a real checkout
/// carries; `common::core` does not.
fn manifest(project: &str) {
    common::put(
        project,
        &format!("{}/package.json", core::ROOT),
        r#"{"name":"com.strada.core"}"#,
    );
}

/// `installCoreDeclaration`.
fn install_declaration(project: &str) {
    core::install_declaration(project);
    manifest(project);
}

/// `installCoreLayout`.
fn install_layout(project: &str, with_layout: bool, with_templates: bool) {
    core::install_layout(project, with_layout, with_templates);
    manifest(project);
}

const SAMPLE: &str = r#"
        [SerializeField] private List<FolderEntry> _folders = new List<FolderEntry>
        {
            new FolderEntry { Path = "Scripts", IsMandatory = true },
            new FolderEntry { Path = "Scripts/Services", RequiredComponent = ComponentType.Service },
            new FolderEntry { Path = "Scripts/Editor", RequiredComponent = ComponentType.EditorScripts },
            new FolderEntry { Path = "Tests/Runtime", RequiredComponent = ComponentType.RuntimeTests },
            new FolderEntry { Path = "Art/Models", IsOptional = true },
            new FolderEntry { Path = "Art/Textures", IsOptional = true },
            new FolderEntry { Path = "Prefabs", IsOptional = true },
        };
"#;

fn declaration_file(suffix: &str) -> &'static str {
    LAYOUT_DECLARATION_FILES
        .into_iter()
        .find(|f| f.ends_with(suffix))
        .unwrap()
}

fn older_declaration() -> &'static str {
    declaration_file("DirectoryStructureConfig.cs")
}

fn layout_declaration() -> &'static str {
    declaration_file("ModuleLayout.cs")
}

fn temp_project() -> TempDir {
    TempDir::new().unwrap()
}

fn lookup(project: &TempDir) -> LayoutLookup {
    read_module_layout(&project.path(), &NodeFs).unwrap()
}

fn layout_of(project: &TempDir) -> DeclaredLayout {
    match lookup(project) {
        LayoutLookup::Declared(layout) => layout,
        other => panic!("not declared: {other:?}"),
    }
}

fn paths(project: &TempDir) -> Vec<String> {
    layout_of(project)
        .folders
        .into_iter()
        .map(|f| f.path)
        .collect()
}

fn has(list: &[String], wanted: &str) -> bool {
    list.iter().any(|p| p == wanted)
}

fn folders(source: &str) -> Vec<DeclaredFolder> {
    parse_declared_folders(source).unwrap()
}

fn folder(path: &str, mandatory: bool, optional: bool, component: Option<&str>) -> DeclaredFolder {
    DeclaredFolder {
        path: path.to_owned(),
        mandatory,
        optional,
        component: component.map(str::to_owned),
    }
}

fn sorted(mut owners: FolderOwners) -> FolderOwners {
    owners.sort();
    owners
}

fn owners(pairs: &[(&str, Option<&str>)]) -> FolderOwners {
    pairs
        .iter()
        .map(|(c, o)| ((*c).to_owned(), o.map(str::to_owned)))
        .collect()
}

fn matches(pattern: &str, text: &str) -> bool {
    Regex::new(pattern, "").unwrap().test(text).unwrap()
}

// reading the declared module structure

#[test]
fn reads_path_mandatory_optional_and_component_off_each_entry() {
    let folders = folders(SAMPLE);

    assert_eq!(folders.len(), 7);
    assert_eq!(folders[0], folder("Scripts", true, false, None));
    assert_eq!(
        folders[1],
        folder("Scripts/Services", false, false, Some("Service"))
    );
    assert_eq!(folders[4], folder("Art/Models", false, true, None));
}

#[test]
fn ignores_fields_it_does_not_know_about() {
    let folders = folders(
        r#"new FolderEntry { Path = "Scripts/Widgets", RequiredComponent = ComponentType.Widget, SomethingNew = 3 }"#,
    );
    assert_eq!(
        folders,
        [folder("Scripts/Widgets", false, false, Some("Widget"))]
    );
}

#[test]
fn treats_component_type_none_as_no_component() {
    let folders = folders(
        r#"new FolderEntry { Path = "Misc", RequiredComponent = ComponentType.None, IsOptional = true }"#,
    );
    assert_eq!(folders.first().unwrap().component, None);
}

#[test]
fn returns_null_when_the_framework_is_not_installed() {
    let empty = temp_project();
    assert_eq!(lookup(&empty), LayoutLookup::NotInstalled);
}

#[test]
fn reads_the_declaration_out_of_an_installed_strada_core() {
    let project = temp_project();
    put(
        &project.path(),
        &format!("{CORE_INSTALL_PATH}/{}", older_declaration()),
        SAMPLE,
    );

    assert!(has(&paths(&project), "Scripts/Services"));
}

// where an installed Strada.Core declares its layout

#[test]
fn reads_module_layout_cs_when_the_config_only_refers_to_it() {
    let project = temp_project();
    install_layout(&project.path(), true, true);

    let paths = paths(&project);
    assert_eq!(paths.len(), 25);
    assert!(has(&paths, "Scripts/Events"));
    assert!(!has(&paths, "Scripts/Signals"));
    assert!(!has(&paths, "Scripts/Commands"));
}

#[test]
fn still_reads_the_literal_list_of_an_older_strada_core() {
    let project = temp_project();
    install_declaration(&project.path());

    let paths = paths(&project);
    assert_eq!(paths.len(), 27);
    assert!(has(&paths, "Scripts/Signals"));
}

#[test]
fn names_the_file_it_read_the_layout_from() {
    let expected = |project: &TempDir, relative: &str| {
        path::join(&[&project.path(), CORE_INSTALL_PATH, relative])
    };
    let current = temp_project();
    install_layout(&current.path(), true, true);
    assert_eq!(
        layout_of(&current).file,
        expected(&current, layout_declaration())
    );

    let older = temp_project();
    install_declaration(&older.path());
    assert_eq!(
        layout_of(&older).file,
        expected(&older, older_declaration())
    );

    // No file to name.
    assert_eq!(lookup(&temp_project()), LayoutLookup::NotInstalled);
}

#[test]
fn takes_the_first_file_that_lists_folders_newest_home_first() {
    let project = temp_project();
    install_declaration(&project.path());
    put(
        &project.path(),
        &format!("{CORE_INSTALL_PATH}/{}", layout_declaration()),
        core::LAYOUT_SOURCE,
    );

    let paths = paths(&project);
    assert!(has(&paths, "Scripts/Events"));
    assert!(!has(&paths, "Scripts/Signals"));
}

#[test]
fn tells_a_missing_framework_apart_from_a_layout_it_cannot_read() {
    assert_eq!(lookup(&temp_project()), LayoutLookup::NotInstalled);

    let project = temp_project();
    install_layout(&project.path(), false, true);
    let LayoutLookup::Unreadable(reason) = lookup(&project) else {
        panic!("not unreadable");
    };
    assert!(matches(r"ModuleLayout\.cs: not found", &reason));
    assert!(matches(
        r"DirectoryStructureConfig\.cs: lists no folder entries",
        &reason
    ));
}

// who files into whose folder

fn declared(source: &str) -> (Vec<DeclaredFolder>, FolderOwners) {
    (folders(source), parse_folder_owners(source).unwrap())
}

fn folder_of(source: &str, component: &str) -> Option<String> {
    let (folders, owners) = declared(source);
    folder_for_component(&folders, &owners, component).map(str::to_owned)
}

fn current_owners() -> FolderOwners {
    sorted(parse_folder_owners(core::LAYOUT_SOURCE).unwrap())
}

#[test]
fn reads_folder_owner_and_only_folder_owner() {
    assert_eq!(
        current_owners(),
        owners(&[
            ("AssemblyDefinition", None),
            ("EntityMediator", Some("View")),
            ("ModuleConfig", None),
            ("Signals", Some("Events")),
        ])
    );
    assert_eq!(declared(core::DECLARATION_SOURCE).1.len(), 0);
}

#[test]
fn reads_folder_owner_written_as_a_switch_expression() {
    let source = "
        public static ComponentType FolderOwner(ComponentType type) => type switch
        {
            ComponentType.Signals => ComponentType.Events,
            ComponentType.EntityMediator => ComponentType.View,
            ComponentType.ModuleConfig or ComponentType.AssemblyDefinition => ComponentType.None,
            _ => type,
        };

        public static ComponentType Successor(ComponentType type) => type switch
        {
            ComponentType.Service => ComponentType.Controller,
            _ => type,
        };
    ";
    assert_eq!(
        sorted(parse_folder_owners(source).unwrap()),
        current_owners()
    );
}

#[test]
fn reads_only_folder_owners_own_body_with_or_without_a_default_arm() {
    let source = "
        public static ComponentType FolderOwner(ComponentType type)
        {
            switch (type)
            {
                case ComponentType.Signals: return ComponentType.Events;
                case ComponentType.ModuleConfig or ComponentType.AssemblyDefinition: return ComponentType.None;
            }
            return type;
        }

        public static ComponentType Successor(ComponentType type)
        {
            switch (type) { case ComponentType.Service: return ComponentType.Controller; }
            return type;
        }
    ";
    assert_eq!(
        sorted(parse_folder_owners(source).unwrap()),
        owners(&[
            ("AssemblyDefinition", None),
            ("ModuleConfig", None),
            ("Signals", Some("Events")),
        ])
    );
}

#[test]
fn gives_a_component_the_folder_its_owner_declares() {
    assert_eq!(
        folder_of(core::LAYOUT_SOURCE, "Signals").as_deref(),
        Some("Scripts/Events")
    );
    assert_eq!(
        folder_of(core::DECLARATION_SOURCE, "Signals").as_deref(),
        Some("Scripts/Signals")
    );
    assert_eq!(
        folder_of(core::LAYOUT_SOURCE, "ModuleConfig").as_deref(),
        Some("Scripts")
    );
}

#[test]
fn has_no_folder_for_a_component_the_layout_no_longer_declares() {
    assert_eq!(folder_of(core::LAYOUT_SOURCE, "Commands"), None);
    assert_eq!(
        folder_of(core::DECLARATION_SOURCE, "Commands").as_deref(),
        Some("Scripts/Commands")
    );
}

#[test]
fn creates_the_owners_folder_for_a_component_that_shares_it() {
    let (folders, owners) = declared(core::LAYOUT_SOURCE);
    let chosen = folders_for_module(&folders, &["Signals"], &[], &owners);
    assert_eq!(chosen, ["Scripts", "Scripts/Events"]);
}

// choosing a module's folders

fn choose(components: &[&str], optional: &[&str]) -> Vec<String> {
    let optional: Vec<String> = optional.iter().map(|f| (*f).to_owned()).collect();
    folders_for_module(
        &folders(SAMPLE),
        components,
        &optional,
        &FolderOwners::new(),
    )
}

#[test]
fn always_creates_the_mandatory_ones() {
    assert_eq!(choose(&[], &[]), ["Scripts"]);
}

#[test]
fn creates_a_components_folder_only_when_that_component_was_selected() {
    assert_eq!(choose(&["Service"], &[]), ["Scripts", "Scripts/Services"]);
}

#[test]
fn leaves_optional_folders_out_unless_they_are_asked_for() {
    let chosen = choose(&["Service"], &[]);
    assert!(!has(&chosen, "Prefabs"));
    assert!(!has(&chosen, "Art/Models"));
}

#[test]
fn creates_an_optional_folder_that_was_asked_for() {
    assert!(has(&choose(&[], &["Prefabs"]), "Prefabs"));
}

#[test]
fn takes_a_parent_folder_to_mean_everything_declared_beneath_it() {
    let chosen = choose(&[], &["Art"]);
    assert!(has(&chosen, "Art/Models"));
    assert!(has(&chosen, "Art/Textures"));
}

#[test]
fn tolerates_a_trailing_slash() {
    assert!(has(&choose(&[], &["Art/"]), "Art/Models"));
}

#[test]
fn lists_the_optional_folders_an_author_may_ask_for() {
    assert_eq!(
        optional_folder_paths(&folders(SAMPLE)),
        ["Art/Models", "Art/Textures", "Prefabs"]
    );
}

// the real Strada.Core declaration

fn core_path_from_env() -> Option<String> {
    std::env::var("STRADA_CORE_PATH")
        .ok()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
}

/// The checkout `STRADA_CORE_PATH` names, or the one beside the repository.
fn core_root() -> String {
    core_path_from_env()
        .unwrap_or_else(|| path::join(&[env!("CARGO_MANIFEST_DIR"), "../../../../Strada.Core"]))
}

/// `None` on a machine without a checkout.
fn real_lookup() -> Option<LayoutLookup> {
    let root = core_root();
    Path::new(&root)
        .exists()
        .then(|| read_layout_at(&root, &NodeFs).unwrap())
}

/// The declared layout of the checkout, or `None` to skip.
fn real_layout() -> Option<DeclaredLayout> {
    real_lookup().map(|lookup| match lookup {
        LayoutLookup::Declared(layout) => layout,
        other => panic!("no declared layout: {other:?}"),
    })
}

#[test]
fn finds_the_checkout_strada_core_path_names() {
    if core_path_from_env().is_none() {
        return;
    }
    let root = core_root();
    assert!(Path::new(&root).exists(), "{root} does not exist");
}

#[test]
fn declares_its_layout_where_this_reader_looks() {
    let Some(lookup) = real_lookup() else {
        return;
    };
    assert!(matches!(lookup, LayoutLookup::Declared(_)), "{lookup:?}");
}

#[test]
fn parses_and_declares_scripts_mandatory() {
    let Some(layout) = real_layout() else {
        return;
    };
    assert!(layout.folders.len() > 10);
    let scripts = layout.folders.iter().find(|f| f.path == "Scripts").unwrap();
    assert!(scripts.mandatory);
}

#[test]
fn keeps_code_under_scripts_and_authored_assets_at_the_root() {
    let Some(layout) = real_layout() else {
        return;
    };
    let find = |wanted: &str| layout.folders.iter().rev().find(|f| f.path == wanted);
    for code in ["Scripts/Services", "Scripts/Systems", "Scripts/Editor"] {
        assert!(find(code).is_some(), "{code} not declared");
    }
    for asset in ["Prefabs", "Resources", "Art/Models"] {
        assert!(
            find(asset).is_some_and(|f| f.optional),
            "{asset} not declared as an optional root folder"
        );
    }
}

#[test]
fn agrees_with_the_fixture_the_tests_build_projects_from() {
    let Some(layout) = real_layout() else {
        return;
    };
    let fixture_source = if path::basename(&layout.file) == path::basename(layout_declaration()) {
        core::LAYOUT_SOURCE
    } else {
        core::DECLARATION_SOURCE
    };
    let shape = |list: &[DeclaredFolder]| {
        let mut out: Vec<String> = list
            .iter()
            .map(|f| {
                let component = f.component.as_deref().unwrap_or("-");
                format!("{}|{}|{}|{component}", f.path, f.mandatory, f.optional)
            })
            .collect();
        out.sort();
        out
    };

    assert_eq!(shape(&folders(fixture_source)), shape(&layout.folders));
    assert_eq!(
        sorted(parse_folder_owners(fixture_source).unwrap()),
        sorted(layout.folder_owners.clone())
    );
}

// describeFrameworkInstall

fn describe(project: &TempDir) -> String {
    describe_framework_install(Some(&project.path()), &NodeFs)
        .unwrap()
        .unwrap()
}

#[test]
fn announces_the_framework_when_its_layout_can_be_read() {
    let installers: [fn(&str); 2] = [|p| install_layout(p, true, true), install_declaration];
    for install in installers {
        let project = temp_project();
        install(&project.path());
        let msg = describe(&project);
        assert!(msg.contains("Strada.Core framework detected"));
        assert!(msg.contains("strada_create_"));
    }
}

#[test]
fn does_not_announce_a_framework_whose_layout_cannot_be_read() {
    let project = temp_project();
    install_layout(&project.path(), false, true);
    let msg = describe(&project);
    assert!(!msg.contains("detected"));
    assert!(msg.contains("module layout could not be read"));
    assert!(msg.contains("ModuleLayout.cs"));
}

#[test]
fn still_says_it_is_a_strada_project_when_only_the_layout_cannot_be_read() {
    let project = temp_project();
    install_layout(&project.path(), false, true);
    let msg = describe(&project);
    assert!(msg.contains("this is a Strada project"));
    assert!(msg.contains("Runtime/"));
}

#[test]
fn calls_an_empty_framework_directory_an_incomplete_checkout() {
    let project = temp_project();
    std::fs::create_dir_all(project.join(CORE_INSTALL_PATH)).unwrap();
    assert_eq!(lookup(&project), LayoutLookup::Incomplete);
    let msg = describe(&project);
    assert!(!matches("is installed", &msg));
    assert!(matches("checkout is incomplete", &msg));
    assert!(msg.contains("git submodule update --init"));
    assert!(msg.contains("this is a Strada project"));
}

#[test]
fn keeps_unreadable_for_a_populated_checkout_whose_layout_file_moved() {
    let project = temp_project();
    std::fs::create_dir_all(project.join(&format!("{CORE_INSTALL_PATH}/Runtime"))).unwrap();
    put(
        &project.path(),
        &format!("{CORE_INSTALL_PATH}/package.json"),
        r#"{"name":"com.strada.core"}"#,
    );

    assert!(matches!(lookup(&project), LayoutLookup::Unreadable(_)));
    let msg = describe(&project);
    assert!(!matches("checkout is incomplete", &msg));
    assert!(!msg.contains("git submodule update"));
    assert!(msg.contains("module layout could not be read"));
}

#[test]
fn reports_absence_without_a_framework_directory() {
    assert!(describe(&temp_project()).contains("No Strada.Core"));
}

#[test]
fn is_silent_without_a_configured_unity_project() {
    assert_eq!(describe_framework_install(None, &NodeFs).unwrap(), None);
}
