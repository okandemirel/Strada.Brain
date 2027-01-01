//! `src/skills/skill-loader.test.ts`. The original mocks `node:fs` and `import()`; here the
//! skills are real folders in a sandbox, and the importer is a stand-in that records what it was
//! asked for.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use common::Sandbox;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolCategory, ToolContext, ToolExecutionResult, ToolMetadata, ToolRiskLevel,
};
use sb_contracts::agents::tools::tool_interface::{ITool, get_tool_metadata};
use sb_contracts::skills::types::{SkillInject, SkillManifest, SkillTier};
use sb_extensions::error::SkillError;
use sb_extensions::skills::skill_loader::{
    DiscoverOptions, DiscoveredSkill, LoaderWorld, ToolModule, ToolModuleImporter, discover_skills,
    load_skill_tools,
};
use sb_js::json::{self, Object};
use sb_rt::Task;

/// `import()`: every module asked for, answered with the same exports.
#[derive(Default)]
struct Importer {
    asked: RefCell<Vec<String>>,
    module: RefCell<ToolModule>,
}

impl ToolModuleImporter for Importer {
    fn import(&self, entry_path: &str, _nonce: u64) -> Task<Result<ToolModule, SkillError>> {
        self.asked.borrow_mut().push(entry_path.to_owned());
        let task = Task::pending();
        task.settle(Ok(self.module.borrow().clone()));
        task
    }
}

struct Tree {
    sandbox: Sandbox,
    importer: Rc<Importer>,
}

impl Tree {
    fn new() -> Self {
        Tree {
            sandbox: Sandbox::new(&json::parse("[]").unwrap()),
            importer: Rc::default(),
        }
    }

    fn at(&self, rel: &str) -> String {
        sb_js::path::join(&[&self.sandbox.t, rel])
    }

    fn put(&self, rel: &str, content: &str) {
        let path = self.at(rel);
        std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    /// No managed or bundled folder exists, so only what a case names is scanned.
    fn loader(&self) -> LoaderWorld {
        LoaderWorld {
            world: self.sandbox.world.clone(),
            bundled_dir: self.at("no-bundled"),
            importer: self.importer.clone(),
        }
    }

    fn discover(&self, root: Option<&str>, extra: &[&str]) -> Vec<DiscoveredSkill> {
        let loader = self.loader();
        let root = root.map(|r| self.at(r));
        let extra = extra.iter().map(|e| self.at(e)).collect();
        sb_rt::run(async move {
            discover_skills(loader, root, Some(extra), DiscoverOptions::default()).await
        })
        .unwrap()
    }

    /// The names of the tools, or the refusal.
    fn load(&self, skill: DiscoveredSkill) -> Result<Vec<Rc<dyn ITool>>, String> {
        let loader = self.loader();
        sb_rt::run(async move {
            load_skill_tools(loader, skill)
                .await
                .map_err(|e| e.to_string())
        })
        .unwrap()
    }
}

fn skill_md(fields: &[(&str, &str)]) -> String {
    let mut lines = vec!["---".to_owned()];
    lines.extend(fields.iter().map(|(k, v)| format!("{k}: {v}")));
    lines.push("---".to_owned());
    lines.push(String::new());
    lines.join("\n")
}

fn skill(name: &str, description: &str, path: String) -> DiscoveredSkill {
    DiscoveredSkill {
        manifest: SkillManifest {
            name: name.to_owned(),
            version: "1.0.0".to_owned(),
            description: description.into(),
            author: None,
            homepage: None,
            requires: None,
            capabilities: None,
            inject: None,
            triggers: None,
            read_from: Object::new(),
        },
        tier: SkillTier::Workspace,
        path,
        body: None,
    }
}

#[test]
fn discovers_a_valid_skill_from_a_directory() {
    let tree = Tree::new();
    tree.put(
        "test-project/skills/gmail/SKILL.md",
        &skill_md(&[
            ("name", "gmail"),
            ("version", "1.0.0"),
            ("description", "Gmail integration"),
            ("author", "okandemirel"),
        ]),
    );
    let skills = tree.discover(Some("test-project"), &[]);
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].manifest.name, "gmail");
    assert_eq!(skills[0].manifest.version, "1.0.0");
    assert_eq!(skills[0].tier, SkillTier::Workspace);
    assert_eq!(skills[0].path, tree.at("test-project/skills/gmail"));
}

#[test]
fn reads_inject_and_triggers_from_the_frontmatter() {
    let tree = Tree::new();
    let md = skill_md(&[
        ("name", "orchard-ledger"),
        ("version", "1.0.0"),
        ("description", "Orchard ledger notes"),
        ("inject", "on-mention"),
        ("triggers", r#"["orchard", "ledger"]"#),
    ]);
    tree.put(
        "test-project/skills/orchard-ledger/SKILL.md",
        &format!("{md}# Orchard ledger body\n"),
    );
    let skills = tree.discover(Some("test-project"), &[]);
    assert_eq!(skills.len(), 1);
    assert_eq!(
        skills[0].manifest.inject,
        Some(SkillInject::from("on-mention"))
    );
    assert_eq!(
        skills[0].manifest.triggers,
        Some(vec!["orchard".into(), "ledger".into()])
    );
    let body = skills[0].body.as_ref().unwrap().to_string_lossy();
    assert!(body.contains("Orchard ledger body"));
}

#[test]
fn skips_skills_with_missing_name_field() {
    let tree = Tree::new();
    tree.put(
        "extra-skills/bad-skill/SKILL.md",
        &skill_md(&[("version", "1.0.0"), ("description", "No name")]),
    );
    assert!(tree.discover(None, &["extra-skills"]).is_empty());
}

#[test]
fn higher_tier_overrides_lower_tier_for_same_skill_name() {
    let tree = Tree::new();
    for (dir, version, description) in [
        ("project/skills", "2.0.0", "Workspace version"),
        ("extra-skills", "1.0.0", "Extra version"),
    ] {
        tree.put(
            &format!("{dir}/my-skill/SKILL.md"),
            &skill_md(&[
                ("name", "my-skill"),
                ("version", version),
                ("description", description),
            ]),
        );
    }
    let skills = tree.discover(Some("project"), &["extra-skills"]);
    let mine: Vec<_> = skills
        .iter()
        .filter(|s| s.manifest.name == "my-skill")
        .collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].manifest.version, "2.0.0");
    assert_eq!(mine[0].tier, SkillTier::Workspace);
}

#[test]
fn returns_empty_array_when_no_directories_contain_skills() {
    assert!(Tree::new().discover(Some("nonexistent"), &[]).is_empty());
}

#[test]
fn namespaces_tools_correctly_with_skill_prefix() {
    let tree = Tree::new();
    tree.put("skills/gmail/SKILL.md", "x");
    tree.put("skills/gmail/index.js", "x");
    let dir = tree.at("skills/gmail");
    let _ = tree.load(skill("gmail", "Gmail", dir.clone()));
    // Only the listed entry point was taken, never a name the listing lacks.
    assert_eq!(
        *tree.importer.asked.borrow(),
        [sb_js::path::join(&[&dir, "index.js"])]
    );
}

#[test]
fn returns_empty_array_when_no_entry_point_exists() {
    let tree = Tree::new();
    tree.put("skills/empty/SKILL.md", "x");
    let tools = tree
        .load(skill("empty-skill", "No entry", tree.at("skills/empty")))
        .unwrap();
    assert!(tools.is_empty());
    assert!(tree.importer.asked.borrow().is_empty());
}

#[test]
fn refuses_an_entry_point_whose_exact_case_name_is_not_in_the_listing() {
    let tree = Tree::new();
    tree.put("skills/cased/SKILL.md", "x");
    tree.put("skills/cased/Index.js", "x");
    let refused = tree
        .load(skill("cased", "Cased entry", tree.at("skills/cased")))
        .err()
        .unwrap();
    assert!(
        refused.contains("\"Index.js\" is not named exactly index.ts or index.js"),
        "{refused}"
    );
    assert!(tree.importer.asked.borrow().is_empty());
}

/// A tool that declares its metadata through `getMetadata()` alone.
struct SetColor;

#[async_trait(?Send)]
impl IToolBase for SetColor {
    fn name(&self) -> String {
        "set_color".to_owned()
    }
    fn description(&self) -> String {
        "sets an object color".to_owned()
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Ok(ToolExecutionResult::default())
    }
}

impl ITool for SetColor {
    fn get_metadata(&self) -> Result<Option<ToolMetadata>, AppError> {
        Ok(Some(ToolMetadata {
            name: "set_color".to_owned(),
            description: "d".to_owned(),
            category: ToolCategory::Custom,
            risk_level: ToolRiskLevel::Dangerous,
            is_read_only: false,
            requires_confirmation: true,
            examples: None,
            version: None,
            author: None,
            dependencies: None,
            tags: None,
        }))
    }
}

#[test]
fn keeps_metadata_a_class_tool_declares_through_get_metadata() {
    let tree = Tree::new();
    tree.put("skills/paint/SKILL.md", "x");
    tree.put("skills/paint/index.js", "x");
    tree.importer.module.borrow_mut().tools = Some(vec![Rc::new(SetColor)]);
    let tools = tree
        .load(skill("paint", "Paint", tree.at("skills/paint")))
        .unwrap();
    let names: Vec<String> = tools.iter().map(|t| t.name()).collect();
    assert_eq!(names, ["skill_paint_set_color"]);
    let metadata = get_tool_metadata(tools[0].as_ref()).unwrap().unwrap();
    assert!(!metadata.is_read_only);
    assert!(metadata.requires_confirmation);
}

/// `extra.` and `s.` are folders of their own to Node; the system alone looks into `extra` and
/// `s`.
#[cfg(windows)]
#[test]
fn skills_are_found_and_loaded_under_the_names_node_gives_them() {
    use sb_js::path::named;
    let tree = Tree::new();
    let (extra, dir) = (tree.at("extra."), tree.at("extra./s."));
    std::fs::create_dir(named(&extra)).unwrap();
    std::fs::create_dir(named(&dir)).unwrap();
    let md = skill_md(&[
        ("name", "dotted"),
        ("version", "1.0.0"),
        ("description", "d"),
    ]);
    std::fs::write(named(&format!("{dir}\\SKILL.md")), md).unwrap();
    std::fs::write(named(&format!("{dir}\\index.js")), "x").unwrap();
    let skills = tree.discover(None, &["extra."]);
    assert_eq!(skills.len(), 1);
    tree.load(skill("dotted", "d", dir)).unwrap();
    assert_eq!(tree.importer.asked.borrow().len(), 1);
}
