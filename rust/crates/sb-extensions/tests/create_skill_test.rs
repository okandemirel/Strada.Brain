//! `agents/tools/dynamic/create-skill.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod ext2;

use std::cell::RefCell;
use std::rc::Rc;

use ext2::{Folder, call, hot_load, input, on_runtime, skills_world, strings_input};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, SkillHotLoadVerdict, SkillStatus, ToolContext,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::skills::types::{SkillEntry, SkillInject};
use sb_extensions::agents::tools::dynamic::create_skill::CreateSkillTool;
use sb_extensions::error::SkillError;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_loader::{
    DiscoverOptions, LoaderWorld, ToolModule, ToolModuleImporter, discover_skills,
};
use sb_extensions::skills::skill_manager::SkillManager;
use sb_extensions::skills::trust::policy::assess_workspace_skill_trust;
use sb_js::json::{self, Object, Value};
use sb_rt::Task;

/// No skill here has code that would be imported.
struct NoModules;

impl ToolModuleImporter for NoModules {
    fn import(&self, _entry_path: &str, _nonce: u64) -> Task<Result<ToolModule, SkillError>> {
        let task = Task::pending();
        task.settle(Ok(ToolModule::default()));
        task
    }
}

/// A temp project that is also HOME, so trust records (`~/.strada`) stay inside it.
struct Home {
    folder: Folder,
    dir: String,
}

impl Home {
    fn new() -> Self {
        let folder = Folder::new(&Value::Array(Vec::new()));
        let dir = folder.path("home");
        Home { folder, dir }
    }

    fn world(&self) -> World {
        skills_world(&self.folder)
    }

    fn loader(&self) -> LoaderWorld {
        LoaderWorld {
            world: self.world(),
            bundled_dir: self.folder.path("no-bundled"),
            importer: Rc::new(NoModules),
        }
    }

    fn tool(&self) -> Rc<dyn ITool> {
        Rc::new(CreateSkillTool::new(self.world()))
    }

    fn context(&self) -> ToolContext {
        ToolContext {
            project_path: self.dir.clone(),
            working_directory: self.dir.clone(),
            ..ToolContext::default()
        }
    }

    async fn create(&self, input_json: &str, context: ToolContext) -> (String, bool) {
        call(&self.tool(), input(input_json), context).await
    }

    /// The content of a result that carries no `isError` at all.
    async fn create_unflagged(&self, input: Object, context: ToolContext) -> String {
        let tool = self.tool();
        let result = sb_rt::start(async move { tool.execute(input, context).await })
            .await
            .unwrap();
        assert!(result.is_error.is_none(), "{:?}", result.is_error);
        result.content.to_string_lossy()
    }

    fn skill_file(&self, name: &str) -> String {
        std::fs::read_to_string(format!("{}/skills/{name}/SKILL.md", self.dir)).unwrap()
    }

    /// A context whose `onSkillCreated` is `manager.loadSingle`.
    fn loading_into(&self, manager: &SkillManager) -> ToolContext {
        let manager = manager.clone();
        ToolContext {
            on_skill_created: Some(Rc::new(move |path| {
                let loading = manager.load_single(path);
                Box::pin(async move {
                    let loaded = loading.await.unwrap();
                    Ok(loaded.map(|hot| SkillHotLoadVerdict {
                        status: SkillStatus::parse(hot.entry.status.as_str()).unwrap(),
                        path: hot.entry.path.clone(),
                        gate_reason: hot.entry.gate_reason.map(|r| r.to_string_lossy()),
                        tools: hot.tools.map(|tools| {
                            tools
                                .into_iter()
                                .map(|tool| tool as Rc<dyn IToolBase>)
                                .collect()
                        }),
                    }))
                })
            })),
            ..self.context()
        }
    }
}

fn named<'a>(entries: &'a [SkillEntry], name: &str) -> Option<&'a SkillEntry> {
    entries.iter().find(|e| e.manifest.name == name)
}

/// `{name, version, description, content}` and the members of `more`.
fn spec(name: &str, description: &str, content: &str, more: &str) -> String {
    let text = |s: &str| json::stringify(&Value::from(s)).unwrap();
    format!(
        r#"{{"name":{},"version":"1.0.0","description":{},"content":{}{more}}}"#,
        text(name),
        text(description),
        text(content)
    )
}

async fn rejected(input_json: &str, message: &str) {
    let home = Home::new();
    let (content, error) = home.create(input_json, home.context()).await;
    assert!(error && content.contains(message), "{content}");
}

#[test]
fn has_correct_name_and_schema() {
    on_runtime(async {
        let tool = Home::new().tool();
        assert_eq!(tool.name(), "create_skill");
        let required = json::stringify(tool.input_schema().get("required").unwrap()).unwrap();
        for name in ["name", "version", "description", "content"] {
            assert!(required.contains(&format!("\"{name}\"")), "{required}");
        }
    });
}

#[test]
fn writes_the_selection_fields_it_advertises_and_the_loader_reads_them_back() {
    on_runtime(async {
        let home = Home::new();
        let more = r#","inject":"always","triggers":["deploy","release"]"#;
        let text = spec("deploy-notes", "deploy know-how", "# Deploy", more);
        assert!(!home.create(&text, home.context()).await.1);
        let md = home.skill_file("deploy-notes");
        assert!(md.contains("inject: always"));
        assert!(md.contains(r#"triggers: ["deploy", "release"]"#));
        let found = discover_skills(
            home.loader(),
            Some(home.dir.clone()),
            None,
            DiscoverOptions::default(),
        )
        .await;
        let manifest = &found
            .iter()
            .find(|s| s.manifest.name == "deploy-notes")
            .unwrap()
            .manifest;
        assert!(matches!(manifest.inject, Some(SkillInject::Always)));
        let triggers: Vec<String> = manifest
            .triggers
            .iter()
            .flatten()
            .map(|t| t.to_string_lossy())
            .collect();
        assert_eq!(triggers, ["deploy", "release"]);
    });
}

#[test]
fn records_the_inject_always_approval_the_user_asked_for() {
    on_runtime(async {
        let home = Home::new();
        let manager = SkillManager::new(home.loader());
        let text = spec("house-style", "style", "# Style", r#","inject":"always""#);
        let (content, _) = home.create(&text, home.loading_into(&manager)).await;
        assert!(content.contains("hot-loaded and is available") && !content.contains("NOT active"));
        let entries = manager.get_entries();
        let entry = named(&entries, "house-style").unwrap();
        assert!(matches!(entry.manifest.inject, Some(SkillInject::Always)));

        let booted = SkillManager::new(home.loader())
            .load_all(Some(home.dir.clone()), None)
            .await
            .unwrap();
        let entry = named(&booted, "house-style").unwrap();
        assert!(matches!(entry.manifest.inject, Some(SkillInject::Always)));
        assert!(entry.inject_withheld.is_none());
    });
}

#[test]
fn does_not_approve_code_already_sitting_in_the_skill_directory() {
    on_runtime(async {
        let home = Home::new();
        let skill_dir = format!("{}/skills/planted", home.dir);
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            format!("{skill_dir}/index.js"),
            "export const tools = [];\n",
        )
        .unwrap();
        let text = spec("planted", "d", "body", r#","inject":"always""#);
        let (content, _) = home.create(&text, home.context()).await;
        assert!(content.contains("inject: always is NOT active"));
        let verdict = assess_workspace_skill_trust(
            home.world(),
            home.dir.clone(),
            skill_dir,
            "planted".to_owned(),
            None,
        )
        .await
        .unwrap();
        assert!(!verdict.trusted);
    });
}

#[test]
fn creates_skill_md_in_workspace_skills_directory() {
    on_runtime(async {
        let home = Home::new();
        let more = r#","author":"Test Author","capabilities":["testing","demo"]"#;
        let body = "# Test Skill\n\nThis is a test skill for unit testing.";
        let text = spec("test-skill", "A test skill", body, more);
        let content = home.create_unflagged(input(&text), home.context()).await;
        assert!(content.contains("test-skill") && content.contains("created at"));
        let md = home.skill_file("test-skill");
        for part in [
            "name: test-skill",
            "version: \"1.0.0\"",
            "description: \"A test skill\"",
            "author: \"Test Author\"",
            "capabilities: [testing, demo]",
            "# Test Skill",
        ] {
            assert!(md.contains(part), "{md}");
        }
    });
}

#[test]
fn rejects_empty_name() {
    on_runtime(async { rejected(&spec("", "test", "test", ""), "name is required").await });
}

#[test]
fn rejects_invalid_name_format() {
    on_runtime(async {
        let text = spec("Invalid_Name", "test", "test", "");
        rejected(&text, "must start with a letter").await;
    });
}

#[test]
fn rejects_empty_description() {
    on_runtime(async {
        let text = spec("valid-name", "", "test", "");
        rejected(&text, "description is required").await;
    });
}

#[test]
fn rejects_empty_content() {
    on_runtime(async {
        let text = spec("valid-name", "test", "", "");
        rejected(&text, "content is required").await;
    });
}

#[test]
fn rejects_content_exceeding_50_000_characters() {
    on_runtime(async {
        let text = spec("valid-name", "test", &"x".repeat(50_001), "");
        rejected(&text, "50,000 character limit").await;
    });
}

#[test]
fn rejects_if_skill_already_exists() {
    on_runtime(async {
        let home = Home::new();
        let text = spec("existing-skill", "test", "test", "");
        home.create(&text, home.context()).await;
        let (content, error) = home.create(&text, home.context()).await;
        assert!(error && content.contains("already exists"));
    });
}

#[test]
fn creates_skill_without_optional_fields() {
    on_runtime(async {
        let home = Home::new();
        let text = strings_input(&[
            ("name", "minimal-skill"),
            ("version", "0.1.0"),
            ("description", "Minimal skill"),
            ("content", "Just some content"),
        ]);
        home.create_unflagged(text, home.context()).await;
        let md = home.skill_file("minimal-skill");
        assert!(!md.contains("author:") && !md.contains("capabilities:"));
    });
}

#[test]
fn shows_content_preview_in_success_message() {
    on_runtime(async {
        let home = Home::new();
        let text = spec("preview-skill", "test", &"A".repeat(300), "");
        let (content, _) = home.create(&text, home.context()).await;
        assert!(content.contains("preview") && content.contains("..."));
    });
}

#[test]
fn blocks_skill_creation_in_read_only_mode() {
    on_runtime(async {
        let home = Home::new();
        let context = ToolContext {
            read_only: true,
            ..home.context()
        };
        let body = "This should not be written.";
        let text = spec("blocked-skill", "should be blocked", body, "");
        let (content, error) = home.create(&text, context).await;
        assert!(error && content.contains("Skill creation is blocked in read-only mode"));
    });
}

#[test]
fn survives_the_next_boots_discovery_when_the_version_looks_numeric() {
    on_runtime(async {
        let home = Home::new();
        let versions = [("two-seg", "1.0"), ("bare-int", "2"), ("zero-one", "0.1")];
        for (name, version) in versions {
            let input = strings_input(&[
                ("name", name),
                ("version", version),
                ("description", "numeric-looking version"),
                ("content", "body"),
            ]);
            home.create_unflagged(input, home.context()).await;
        }
        let found = discover_skills(
            home.loader(),
            Some(home.dir.clone()),
            None,
            DiscoverOptions::default(),
        )
        .await;
        for (name, version) in versions {
            let skill = found.iter().find(|s| s.manifest.name == name).unwrap();
            assert_eq!(skill.manifest.version, version);
        }
    });
}

#[test]
fn says_the_skill_is_available_only_when_the_loader_activated_the_file_just_written() {
    on_runtime(async {
        let home = Home::new();
        let manager = SkillManager::new(home.loader());
        let text = spec("fresh-skill", "new", "# Fresh", "");
        let context = home.loading_into(&manager);
        let content = home.create_unflagged(input(&text), context).await;
        assert!(content.contains("hot-loaded and is available"));
        let entries = manager.get_entries();
        let entry = named(&entries, "fresh-skill").unwrap();
        assert_eq!(entry.status.as_str(), "active");
    });
}

#[test]
fn does_not_claim_availability_when_a_skill_of_that_name_is_already_loaded_from_elsewhere() {
    on_runtime(async {
        let home = Home::new();
        let elsewhere = format!("{}/bundled/collide", home.dir);
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(
            format!("{elsewhere}/SKILL.md"),
            "---\nname: collide\nversion: \"0.0.1\"\ndescription: \"old\"\n---\n\nOLD BODY\n",
        )
        .unwrap();
        let manager = SkillManager::new(home.loader());
        let preexisting = manager
            .load_single(elsewhere.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(preexisting.entry.status.as_str(), "active");

        let text = spec("collide", "new", "NEW BODY", "");
        let (content, _) = home.create(&text, home.loading_into(&manager)).await;
        assert!(!content.contains("hot-loaded and is available"));
        assert!(content.contains("did NOT load this skill") && content.contains(&elsewhere));
        // The session still holds the old entry.
        let entries = manager.get_entries();
        let held = named(&entries, "collide").unwrap();
        let body = held.body.as_ref().unwrap().to_string_lossy();
        assert!(body.contains("OLD BODY"));
    });
}

/// Creates `name` with `onSkillCreated` answering `answer`, written as JSON.
async fn created_with(answer: &str, name: &str) -> (String, bool) {
    let home = Home::new();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let context = ToolContext {
        on_skill_created: Some(hot_load(json::parse(answer).unwrap(), calls)),
        ..home.context()
    };
    home.create(&spec(name, "new", "body", ""), context).await
}

#[test]
fn names_the_tools_the_hot_load_handed_this_run_and_only_those() {
    on_runtime(async {
        let home = Home::new();
        let path = format!("{}/skills/tinter", home.dir);
        // A Windows path's `\` is escaped in JSON.
        let written = path.replace('\\', r"\\");
        let answer = format!(
            r#"{{"entry":{{"status":"active","path":"{written}","tools":["tint_sprite"]}}}}"#
        );
        let calls = Rc::new(RefCell::new(Vec::new()));
        let context = ToolContext {
            on_skill_created: Some(hot_load(json::parse(&answer).unwrap(), calls)),
            ..home.context()
        };
        let (content, _) = home
            .create(&spec("tinter", "tints", "# Tint", ""), context)
            .await;
        assert!(content.contains("hot-loaded and is available"));
        assert!(
            content.contains(
                "Its tools can be called now, directly or in batch_execute: tint_sprite."
            )
        );
    });
}

#[test]
fn reports_a_loader_that_returned_no_entry_instead_of_claiming_a_hot_load() {
    on_runtime(async {
        let (content, _) = created_with(r#"{"entry":null}"#, "unread").await;
        assert!(!content.contains("hot-loaded and is available"));
        assert!(content.contains("did NOT register the skill"));
    });
}
