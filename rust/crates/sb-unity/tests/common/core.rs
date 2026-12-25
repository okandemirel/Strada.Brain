//! The Strada.Core a world installs: the original's fixtures, extracted byte for byte.

#![allow(dead_code)]

pub const ROOT: &str = "Packages/Submodules/Strada.Core";
pub const CONFIG: &str = "Packages/Submodules/Strada.Core/Editor/ModuleGenerator/Config";
pub const TEMPLATES: &str =
    "Packages/Submodules/Strada.Core/Editor/ModuleGenerator/Templates/ModuleSourceTemplates.cs";

pub const DECLARATION_SOURCE: &str = include_str!("../data/core-declaration.cs.txt");
pub const LAYOUT_SOURCE: &str = include_str!("../data/core-layout.cs.txt");
pub const LAYOUT_CONFIG_SOURCE: &str = include_str!("../data/core-layout-config.cs.txt");
pub const TEMPLATES_SOURCE: &str = include_str!("../data/core-templates.cs.txt");

/// `installCoreDeclaration`.
pub fn install_declaration(project: &str) {
    super::put(
        project,
        &format!("{CONFIG}/DirectoryStructureConfig.cs"),
        DECLARATION_SOURCE,
    );
}

/// `installCoreTemplates`.
pub fn install_templates(project: &str, source: &str) {
    super::put(project, TEMPLATES, source);
}

/// `installCoreLayout`.
pub fn install_layout(project: &str, with_layout: bool, with_templates: bool) {
    super::put(
        project,
        &format!("{CONFIG}/DirectoryStructureConfig.cs"),
        LAYOUT_CONFIG_SOURCE,
    );
    if with_layout {
        super::put(project, &format!("{CONFIG}/ModuleLayout.cs"), LAYOUT_SOURCE);
    }
    if with_templates {
        install_templates(project, TEMPLATES_SOURCE);
    }
}
