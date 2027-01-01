//! `skills/skill-cli.ts`: the `strada skill` commands.

use std::rc::Rc;

use sb_config::preset_cli::Console;
use sb_contracts::skills::types::{SkillConfig, SkillTier};
use sb_extensions::error::SkillError;
use sb_extensions::skills::World;
use sb_extensions::skills::frontmatter_parser::parse_frontmatter;
use sb_extensions::skills::manifest::{raw_capabilities, raw_requires, raw_skill_dependencies};
use sb_extensions::skills::skill_config::{
    read_skill_config, set_skill_enabled, write_skill_config,
};
use sb_extensions::skills::skill_gating::{GateResult, GateWorld, check_gates, is_inherited};
use sb_extensions::skills::skill_installer::{install_skill_from_repo, is_valid_skill_name};
use sb_extensions::skills::skill_loader::{
    DiscoverOptions, DiscoveredSkill, LoaderWorld, discover_skills, workspace_skills_dir,
};
use sb_extensions::skills::skill_pin::{
    pull_skill_checkout, read_current_git_sha, read_pin, record_pinned_commit,
};
use sb_extensions::skills::skill_registry_client::{
    RegistryFetch, fetch_registry, search_registry,
};
use sb_extensions::skills::trust::approval::{approve_workspace_skill, revoke_workspace_skill};
use sb_js::json::{Object, Value, truthy};
use sb_js::{JsString, len16, path, slice16};
use sb_proc::utils::execFileNoThrow::exec_file_no_throw_with;
use sb_rt::start;
use sb_values::cli::{self, Argument, Command, Flag, OptionValue, Widths};

use crate::command_io::{Invocation, Io, Thrown};

const NAME: &[Argument] = &[Argument {
    name: "name",
    required: true,
}];

const PROJECT: &[Flag] = &[Flag {
    long: "--project",
    description: "Project root (default: current directory)",
    value: Some(OptionValue {
        placeholder: "<dir>",
        default: None,
        mandatory: false,
    }),
}];

const fn command(
    name: &'static str,
    description: &'static str,
    arguments: &'static [Argument],
    options: &'static [Flag],
) -> Command {
    Command {
        name,
        description,
        arguments,
        options,
        commands: &[],
    }
}

pub const SKILL_COMMAND: Command = Command {
    name: "skill",
    description: "Manage skills (install, remove, enable, disable, list, update, search, info, trust, untrust)",
    arguments: &[],
    options: &[],
    commands: &[
        command(
            "trust",
            "Approve a workspace skill's current code, or its `inject: always` knowledge, for this project (recorded outside the project)",
            NAME,
            PROJECT,
        ),
        command(
            "untrust",
            "Revoke a workspace skill's approval for this project",
            NAME,
            PROJECT,
        ),
        command(
            "install",
            "Install a skill from a git repository URL",
            &[Argument {
                name: "url",
                required: true,
            }],
            &[],
        ),
        command("remove", "Remove an installed skill by name", NAME, &[]),
        command("enable", "Enable a disabled skill", NAME, &[]),
        command("disable", "Disable a skill without removing it", NAME, &[]),
        command(
            "list",
            "List all discovered skills with status",
            &[],
            &[Flag {
                long: "--json",
                description: "Output as JSON",
                value: None,
            }],
        ),
        command(
            "update",
            "Update an installed skill (or all managed skills)",
            &[Argument {
                name: "name",
                required: false,
            }],
            &[],
        ),
        command(
            "search",
            "Search the remote skill registry",
            &[Argument {
                name: "query",
                required: true,
            }],
            &[],
        ),
        command(
            "info",
            "Show detailed info about a discovered skill",
            NAME,
            &[],
        ),
    ],
};

/// What the commands reach: the skill loader's world and the registry's `fetch`.
pub struct SkillCliDeps {
    pub loader: LoaderWorld,
    pub fetch: Rc<dyn RegistryFetch>,
}

impl SkillCliDeps {
    fn world(&self) -> World {
        self.loader.world.clone()
    }

    fn managed_dir(&self) -> String {
        self.loader.world.strada_home_entry("skills")
    }

    /// `resolveLaunchCwd()`.
    fn launch_cwd(&self) -> String {
        let env: sb_log::runtime_paths::Env = self.loader.world.env.entries().into_iter().collect();
        let home = self
            .loader
            .world
            .env
            .get("HOME")
            .filter(|_| cfg!(unix))
            .unwrap_or_else(sb_log::runtime_paths::home_dir);
        sb_log::runtime_paths::resolve_launch_cwd(&env, &home)
    }

    async fn discover(&self, project_root: Option<String>) -> Vec<DiscoveredSkill> {
        start(discover_skills(
            self.loader.clone(),
            project_root,
            None,
            DiscoverOptions::default(),
        ))
        .await
    }

    async fn config(&self) -> SkillConfig {
        start(read_skill_config(self.world())).await
    }

    async fn gates(&self, skill: &DiscoveredSkill) -> Result<GateResult, Thrown> {
        let world = GateWorld {
            env: self.loader.world.env.clone(),
            host: self.loader.world.host.clone(),
        };
        let requires = raw_requires(&skill.manifest);
        start(async move { check_gates(&world, requires.as_ref(), None, None).await })
            .await
            .map_err(thrown)
    }
}

fn thrown(error: SkillError) -> Thrown {
    error.to_string()
}

/// Runs `strada skill <argv>` and returns the exit code. Must run inside `sb_rt`.
pub async fn run(
    argv: &[String],
    widths: Widths,
    console: &mut Console<'_>,
    deps: &SkillCliDeps,
) -> u8 {
    let mut io = Io::new(console);
    let parsed = cli::dispatch(&["strada"], &SKILL_COMMAND, argv, widths);
    let invocation = match io.parsed(parsed) {
        Ok(invocation) => invocation,
        Err(code) => return code,
    };
    let ended = action(&invocation, deps, &mut io).await;
    io.finish(ended)
}

async fn action(
    invocation: &Invocation,
    deps: &SkillCliDeps,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let first = invocation.argument(0);
    match invocation
        .command
        .strip_prefix("skill ")
        .unwrap_or_default()
    {
        "trust" => trust(deps, first, invocation.value("--project"), io).await,
        "untrust" => untrust(deps, first, invocation.value("--project"), io).await,
        "install" => install(deps, first, io).await,
        "remove" => remove(deps, first, io).await,
        "enable" => set_enabled(deps, first, true, io).await,
        "disable" => set_enabled(deps, first, false, io).await,
        "list" => list(deps, invocation.flag("--json"), io).await,
        "update" => update(deps, first, io).await,
        "search" => search(deps, first, io).await,
        "info" => info(deps, first, io).await,
        _ => Ok(()),
    }
}

/// The workspace-tier skill named `name` under `project_root`, or `None` after printing why not.
async fn find_workspace_skill(
    deps: &SkillCliDeps,
    project_root: &str,
    name: &str,
    io: &mut Io<'_, '_>,
) -> Option<String> {
    let managed_dir = deps.managed_dir();
    let canonical = |dir: &str| {
        sb_log::node_fs::canonicalize(dir).map_or_else(
            |_| path::resolve(&[dir], working_directory),
            |real| real.to_string_lossy().into_owned(),
        )
    };
    if canonical(&workspace_skills_dir(project_root)) == canonical(&managed_dir) {
        io.fail(&format!(
            "{project_root} is not a project: its skills/ is the managed skill directory ({managed_dir}), whose skills need no approval. Run this in the project, or pass --project <dir>."
        ));
        return None;
    }
    let discovered = deps.discover(Some(project_root.to_owned())).await;
    let Some(found) = discovered.into_iter().find(|s| s.manifest.name == name) else {
        io.fail(&format!(
            "Skill \"{name}\" not found under {project_root}. Run 'strada skill list' to see available skills."
        ));
        return None;
    };
    if found.tier != SkillTier::Workspace {
        io.fail(&format!(
            "Skill \"{name}\" is a {} skill ({}); trust records apply to workspace skills only.",
            found.tier.as_str(),
            found.path
        ));
        return None;
    }
    Some(found.path)
}

/// `process.cwd()`.
fn working_directory() -> String {
    std::env::current_dir().map_or_else(|_| String::new(), |dir| dir.to_string_lossy().into_owned())
}

fn project_root(deps: &SkillCliDeps, project: Option<&str>) -> String {
    let launch = deps.launch_cwd();
    path::resolve(&[&launch, project.unwrap_or(".")], working_directory)
}

async fn trust(
    deps: &SkillCliDeps,
    name: &str,
    project: Option<&str>,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let root = project_root(deps, project);
    let Some(found) = find_workspace_skill(deps, &root, name, io).await else {
        return Ok(());
    };
    match start(approve_workspace_skill(deps.world(), root, found, None)).await {
        Ok(result) => {
            let sha = JsString::from(result.sha256.as_str());
            io.log(&format!(
                "Skill '{name}' approved for {} (sha256 {}, recorded in {}). Restart to apply.",
                result.project_id,
                sha.slice(0, Some(12)).to_string_lossy(),
                result.record_path
            ));
        }
        Err(error) => io.fail(&error.to_string()),
    }
    Ok(())
}

async fn untrust(
    deps: &SkillCliDeps,
    name: &str,
    project: Option<&str>,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let root = project_root(deps, project);
    let Some(found) = find_workspace_skill(deps, &root, name, io).await else {
        return Ok(());
    };
    let removed = start(revoke_workspace_skill(deps.world(), root, found))
        .await
        .map_err(thrown)?;
    io.log(&if removed {
        format!("Skill '{name}' approval revoked. Restart to apply.")
    } else {
        format!("Skill '{name}' had no approval record for this project.")
    });
    Ok(())
}

/// The folder name an install takes from its URL: the last segment without `.git`.
fn repo_name(url: &str) -> String {
    let url = url.strip_suffix(".git").unwrap_or(url);
    let raw = url.rsplit('/').next().unwrap_or("unknown-skill");
    let kept: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    if kept.is_empty() || kept.chars().all(|c| c == '.') {
        "unknown-skill".to_owned()
    } else {
        kept
    }
}

async fn install(deps: &SkillCliDeps, url: &str, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let name = repo_name(url);
    io.log(&format!("Installing skill \"{name}\" from {url}..."));
    let result = start(install_skill_from_repo(
        deps.world(),
        name.clone(),
        url.to_owned(),
    ))
    .await
    .map_err(thrown)?;
    if !result.success {
        let error = result.error.map(|e| e.to_string_lossy());
        io.fail(error.as_deref().unwrap_or("undefined"));
        return Ok(());
    }
    io.log(&format!("Skill \"{name}\" installed and enabled."));
    Ok(())
}

fn invalid_name(name: &str) -> String {
    format!(
        "Invalid skill name: \"{name}\". Only alphanumeric, hyphen, underscore, and dot are allowed."
    )
}

fn not_found(name: &str) -> String {
    format!("Skill \"{name}\" not found. Run 'strada skill list' to see available skills.")
}

/// `manifest.requires?.skills?.includes(name)`: a text is searched, as `String#includes` does.
fn depends_on(skill: &DiscoveredSkill, name: &str) -> Result<bool, Thrown> {
    Ok(match &raw_skill_dependencies(&skill.manifest) {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Array(items)) => items
            .iter()
            .any(|i| i.as_str().is_some_and(|s| s.to_string_lossy() == name)),
        Some(Value::String(text)) => text.to_string_lossy().contains(name),
        Some(_) => {
            return Err("s.manifest.requires?.skills?.includes is not a function".to_owned());
        }
    })
}

/// `delete config.entries[name]`, where that is something; whether to write the file again. A
/// name the entries only inherit is something too, and deleting it takes nothing away.
fn delete_entry(config: &mut SkillConfig, name: &str) -> Result<bool, Thrown> {
    if let Some(Value::Array(items)) = config.read_from.get_mut("entries") {
        if name == "length" && !items.is_empty() {
            return Err("Cannot delete property 'length' of [object Array]".to_owned());
        }
        let index = name.parse::<usize>().ok().filter(|i| i.to_string() == name);
        let Some(item) = index.and_then(|i| items.get_mut(i)).filter(|v| truthy(v)) else {
            return Ok(name != "length" && is_inherited(name, true));
        };
        *item = Value::Null;
        return Ok(true);
    }
    let before = config.entries.len();
    config.entries.retain(|(entry, _)| entry != name);
    Ok(config.entries.len() != before || is_inherited(name, false))
}

async fn remove(deps: &SkillCliDeps, name: &str, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    if !is_valid_skill_name(name) {
        io.fail(&invalid_name(name));
        return Ok(());
    }
    let skill_dir = path::join(&[&deps.managed_dir(), name]);

    match std::fs::metadata(&skill_dir) {
        Ok(found) if !found.is_dir() => {
            io.fail(&format!("Not a directory: {skill_dir}"));
            return Ok(());
        }
        Ok(_) => {}
        Err(_) => {
            io.fail(&format!("Skill \"{name}\" not found at {skill_dir}"));
            return Ok(());
        }
    }

    // Refused while other skills depend on this one.
    let mut config = deps.config().await;
    let discovered = deps.discover(None).await;
    let mut dependents = Vec::new();
    for skill in &discovered {
        if depends_on(skill, name)? {
            dependents.push(skill.manifest.name.as_str());
        }
    }
    if !dependents.is_empty() {
        io.fail(&format!(
            "Cannot remove \"{name}\": depended on by: {}",
            dependents.join(", ")
        ));
        return Ok(());
    }

    // `rm(dir, { recursive: true, force: true })`: a link goes, not what it points at.
    match std::fs::remove_dir_all(&skill_dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(SkillError::fs(&e, "rm", Some(&skill_dir)).to_string());
        }
        _ => {}
    }

    if delete_entry(&mut config, name)? {
        start(write_skill_config(deps.world(), config))
            .await
            .map_err(thrown)?;
    }

    io.log(&format!("Skill \"{name}\" removed."));
    Ok(())
}

async fn set_enabled(
    deps: &SkillCliDeps,
    name: &str,
    enabled: bool,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let discovered = deps.discover(None).await;
    if !discovered.iter().any(|s| s.manifest.name == name) {
        io.fail(&not_found(name));
        return Ok(());
    }
    start(set_skill_enabled(deps.world(), name.to_owned(), enabled))
        .await
        .map_err(thrown)?;
    let word = if enabled { "enabled" } else { "disabled" };
    io.log(&format!("Skill '{name}' {word}. Restart to apply."));
    Ok(())
}

/// `config.entries[name]?.enabled === false`.
fn disabled(config: &SkillConfig, name: &str) -> bool {
    config
        .entries
        .iter()
        .any(|(entry, e)| entry == name && !e.enabled)
}

struct Row {
    name: String,
    version: String,
    tier: &'static str,
    status: &'static str,
    gate_reason: Option<String>,
}

/// Pads in UTF-16 units; a text that fills its column still gets one space.
fn pad_right(text: &str, len: usize) -> String {
    let used = len16(text);
    let pad = if used >= len { 1 } else { len - used };
    format!("{text}{}", " ".repeat(pad))
}

async fn list(deps: &SkillCliDeps, json: bool, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let config = deps.config().await;
    let discovered = deps.discover(None).await;

    let mut rows = Vec::new();
    for skill in &discovered {
        let name = skill.manifest.name.clone();
        let mut status = "active";
        let mut gate_reason = None;
        let unreadable = config
            .unreadable
            .as_ref()
            .map(JsString::to_string_lossy)
            .filter(|w| !w.is_empty());

        if disabled(&config, &name) {
            status = "disabled";
        } else if let Some(why) = unreadable.filter(|_| skill.tier == SkillTier::Managed) {
            // The same fail-closed rule as `SkillManager::load_all`.
            status = "disabled";
            gate_reason = Some(format!("~/.strada/skills.json could not be read ({why})"));
        } else {
            // There is no app Config here, so `requires.config` comes back unevaluated.
            let gate = deps.gates(skill).await?;
            if !gate.passed {
                status = "gated";
                gate_reason = Some(gate.reasons.join("; "));
            } else if let Some(notes) = gate.unevaluated.filter(|n| !n.is_empty()) {
                gate_reason = Some(notes.join("; "));
            }
        }

        rows.push(Row {
            name,
            version: skill.manifest.version.clone(),
            tier: skill.tier.as_str(),
            status,
            gate_reason: gate_reason.filter(|r| !r.is_empty()),
        });
    }

    if json {
        let rows: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut object = Object::new();
                object.insert("name", row.name.as_str());
                object.insert("version", row.version.as_str());
                object.insert("tier", row.tier);
                object.insert("status", row.status);
                if let Some(reason) = &row.gate_reason {
                    object.insert("gateReason", reason.as_str());
                }
                Value::Object(object)
            })
            .collect();
        return io.print_json(&Value::Array(rows));
    }

    if rows.is_empty() {
        io.log("No skills discovered.");
        return Ok(());
    }

    let line = |name: &str, version: &str, tier: &str, status: &str, reason: &str| {
        format!(
            "{}{}{}{}{reason}",
            pad_right(name, 25),
            pad_right(version, 12),
            pad_right(tier, 12),
            pad_right(status, 12)
        )
    };
    io.log("");
    io.log(&line("Name", "Version", "Tier", "Status", "Reason"));
    io.log(&"-".repeat(75));
    for row in &rows {
        io.log(&line(
            &row.name,
            &row.version,
            row.tier,
            row.status,
            row.gate_reason.as_deref().unwrap_or_default(),
        ));
    }
    io.log("");
    Ok(())
}

async fn update(deps: &SkillCliDeps, name: &str, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let git = exec_file_no_throw_with(
        deps.loader.world.host.clone(),
        "git",
        &["--version".to_owned()],
        None,
        // `process.env`, which is the world's.
        Some(&[]),
        None,
    )
    .await
    .map_err(|e| e.to_string())?;
    if git.exit_code != 0 {
        io.fail("Error: git is not installed or not in PATH.");
        return Ok(());
    }

    let managed_dir = deps.managed_dir();

    if !name.is_empty() {
        if !is_valid_skill_name(name) {
            io.fail(&invalid_name(name));
            return Ok(());
        }
        let skill_dir = path::join(&[&managed_dir, name]);
        if !update_skill_dir(deps, &skill_dir, name, io).await? {
            io.exit_code = 1;
        }
    } else {
        let discovered = deps.discover(None).await;
        let managed: Vec<_> = discovered
            .iter()
            .filter(|s| s.tier == SkillTier::Managed)
            .collect();
        if managed.is_empty() {
            io.log("No managed skills to update.");
            return Ok(());
        }
        for skill in managed {
            update_skill_dir(deps, &skill.path, &skill.manifest.name, io).await?;
        }
    }
    Ok(())
}

async fn update_skill_dir(
    deps: &SkillCliDeps,
    skill_dir: &str,
    name: &str,
    io: &mut Io<'_, '_>,
) -> Result<bool, Thrown> {
    if std::fs::metadata(skill_dir).is_err() {
        io.error(&format!("Skill \"{name}\" not found at {skill_dir}"));
        return Ok(false);
    }

    io.log(&format!("Updating \"{name}\"..."));
    let previous = start(read_pin(skill_dir.to_owned()))
        .await
        .map(|pin| pin.pinned_sha);
    let head = start(read_current_git_sha(deps.world(), skill_dir.to_owned())).await;
    if head.is_none() {
        io.error(&format!(
            "  \"{name}\" at {skill_dir} is not a git checkout; reinstall it to update"
        ));
        return Ok(false);
    }
    let result = pull_skill_checkout(&deps.loader.world, skill_dir)
        .await
        .map_err(|e| e.to_string())?;
    if result.exit_code != 0 {
        let why = if result.stderr.to_string_lossy().is_empty() {
            &result.stdout
        } else {
            &result.stderr
        };
        io.error(&format!(
            "  Failed to update \"{name}\": {}",
            why.to_string_lossy()
        ));
        return Ok(false);
    }

    let output = result.stdout.to_string_lossy();
    let word = if sb_js::trim(&output).contains("Already up to date") {
        "Already up to date."
    } else {
        "Updated."
    };
    io.log(&format!("  {word}"));

    // Pinned again, showing the code transition: the entry point runs on the next load.
    let pinned = start(record_pinned_commit(deps.world(), skill_dir.to_owned())).await;
    // Pinning again is best-effort.
    if let Ok(Some(new)) = pinned {
        let short = |sha: &str| slice16(sha, 0, Some(9)).to_string();
        match previous.filter(|p| !p.is_empty()) {
            Some(previous) if previous != new => io.log(&format!(
                "  Code changed: {} -> {} (re-pinned)",
                short(&previous),
                short(&new)
            )),
            Some(_) => {}
            None => io.log(&format!("  Pinned at {}", short(&new))),
        }
    }
    Ok(true)
}

/// `value[key]`, where reading a member of `undefined` or `null` throws.
fn read<'a>(value: Option<&'a Value>, key: &str) -> Result<Option<&'a Value>, Thrown> {
    match value {
        None | Some(Value::Undefined) => Err(format!(
            "Cannot read properties of undefined (reading '{key}')"
        )),
        Some(Value::Null) => Err(format!("Cannot read properties of null (reading '{key}')")),
        Some(value) => Ok(value.get(key)),
    }
}

/// `String(value)`.
fn text_of(value: Option<&Value>) -> Result<String, Thrown> {
    let value = value.cloned().unwrap_or(Value::Undefined);
    sb_js::template_string(&value, &mut sb_js::DepthGuard::new(64)).map_err(|e| e.message)
}

/// `Array#join(", ")`.
fn joined(items: &[Value]) -> Result<String, Thrown> {
    let parts = items
        .iter()
        .map(|item| match item {
            Value::Undefined | Value::Null => Ok(String::new()),
            other => text_of(Some(other)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(parts.join(", "))
}

async fn search(deps: &SkillCliDeps, query: &str, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    io.log("Fetching skill registry...");
    let registry = start(fetch_registry(deps.world(), deps.fetch.clone(), false)).await;
    let results = search_registry(&registry, query).map_err(thrown)?;

    if results.is_empty() {
        io.log(&format!("No skills found matching \"{query}\"."));
        return Ok(());
    }

    io.log(&format!(
        "\nFound {} skill(s) matching \"{query}\":\n",
        results.len()
    ));
    for (name, entry) in &results {
        let entry = Some(entry);
        io.log(&format!(
            "  {name} (v{})",
            text_of(read(entry, "version")?)?
        ));
        io.log(&format!("    {}", text_of(read(entry, "description")?)?));
        io.log(&format!("    repo: {}", text_of(read(entry, "repo")?)?));
        let tags = read(entry, "tags")?;
        match tags {
            Some(Value::Array(items)) if !items.is_empty() => {
                io.log(&format!("    tags: {}", joined(items)?));
            }
            Some(Value::String(text)) if !text.to_string_lossy().is_empty() => {
                return Err("entry.tags.join is not a function".to_owned());
            }
            _ => {
                // `entry.tags.length` of nothing throws.
                read(tags, "length")?;
            }
        }
        io.log("");
    }
    Ok(())
}

async fn info(deps: &SkillCliDeps, name: &str, io: &mut Io<'_, '_>) -> Result<(), Thrown> {
    let discovered = deps.discover(None).await;
    let Some(skill) = discovered.iter().find(|s| s.manifest.name == name) else {
        io.fail(&not_found(name));
        return Ok(());
    };

    let config = deps.config().await;
    let gate = deps.gates(skill).await?;
    let enabled = !disabled(&config, name);
    let manifest = &skill.manifest;

    io.log(&format!("\nSkill: {}", manifest.name));
    io.log(&format!("Version: {}", manifest.version));
    io.log(&format!(
        "Description: {}",
        manifest.description.to_string_lossy()
    ));
    if let Some(author) = manifest.author.as_ref().map(JsString::to_string_lossy)
        && !author.is_empty()
    {
        io.log(&format!("Author: {author}"));
    }
    if let Some(homepage) = manifest.homepage.as_ref().filter(|h| !h.is_empty()) {
        io.log(&format!("Homepage: {homepage}"));
    }
    io.log(&format!("Tier: {}", skill.tier.as_str()));
    io.log(&format!("Path: {}", skill.path));
    io.log(&format!("Enabled: {enabled}"));
    let notes = gate.unevaluated.clone().unwrap_or_default();
    let verdict = if gate.passed { "passed" } else { "FAILED" };
    let unevaluated = if notes.is_empty() {
        String::new()
    } else {
        format!(" ({} not evaluated)", notes.len())
    };
    io.log(&format!("Gates: {verdict}{unevaluated}"));
    if !gate.passed {
        for reason in &gate.reasons {
            io.log(&format!("  - {reason}"));
        }
    }
    for note in &notes {
        io.log(&format!("  - {note}"));
    }
    let capabilities = raw_capabilities(manifest);
    if !capabilities.is_empty() {
        io.log(&format!("Capabilities: {}", joined(&capabilities)?));
    }
    if let Some(requires) = raw_requires(manifest) {
        // Frontmatter may hold a scalar where a list belongs; it is printed as it is.
        for (label, key) in [
            ("Requires bins", "bins"),
            ("Requires env", "env"),
            ("Requires config", "config"),
            ("Requires skills", "skills"),
        ] {
            match requires.get(key) {
                None | Some(Value::Undefined) => {}
                Some(Value::Array(items)) if items.is_empty() => {}
                Some(Value::Array(items)) => io.log(&format!("{label}: {}", joined(items)?)),
                Some(value) => {
                    let text = sb_js::json::stringify(value).map_err(|e| e.message)?;
                    io.log(&format!("{label}: {text}"));
                }
            }
        }
    }

    // The body of SKILL.md, where it can be read.
    if let Ok(raw) = std::fs::read(path::join(&[&skill.path, "SKILL.md"])) {
        let content = parse_frontmatter(&String::from_utf8_lossy(&raw)).content;
        let body = sb_js::trim(&content);
        if !body.is_empty() {
            io.log(&format!("\n{body}"));
        }
    }

    io.log("");
    Ok(())
}
