//! The original's recorded calls and worlds, run against the port.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use common::{Sandbox, entry, names, object, or_null, repo, text};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_extensions::error::SkillError;
use sb_extensions::plugins::console::inspect_object;
use sb_extensions::plugins::registry::{dependency_list_problem, partition_dependency_graph};
use sb_extensions::skills::project_files::{
    ProjectFiles, ProjectPathResult, ProjectWalk, ProjectWalkLimits, RegularFileRead,
    SearchableText, read_regular_file, resolve_project_path, search_lines_in_worker,
};
use sb_extensions::skills::skill_gating::GateWorld;
use sb_extensions::skills::skill_import_scan::HashedSkillTree;
use sb_extensions::skills::skill_loader::{DiscoverOptions, DiscoveredSkill, LoaderWorld};
use sb_extensions::skills::skill_manager::SkillManager;
use sb_extensions::skills::skill_registry_client::{FetchResponse, RegistryFetch};
use sb_extensions::skills::skill_trust as trust;
use sb_extensions::skills::{
    frontmatter_parser, skill_config, skill_entry_point, skill_gating, skill_import_scan,
    skill_installer, skill_loader, skill_pin, skill_registry_client,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_replay::{
    Case, Outcome, load_here, number, recorded_here, replay, slashed_outcome, to_number,
};
use sb_rt::Task;

fn optional<'a>(input: &'a Value, key: &str) -> Option<&'a Value> {
    input
        .get(key)
        .filter(|v| !matches!(v, Value::Null | Value::Undefined) && v.get("$js").is_none())
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(text).collect()
}

fn list<T: Into<Value>>(items: impl IntoIterator<Item = T>) -> Value {
    Value::from(items.into_iter().map(Into::into).collect::<Vec<Value>>())
}

fn thrown(error: &SkillError) -> Outcome {
    Outcome::error(error.name(), error.to_string())
}

fn tree(value: Option<&Value>) -> Option<HashedSkillTree> {
    value.map(|v| HashedSkillTree {
        files: strings(v.get("files").unwrap()).into_iter().collect(),
        dirs: strings(v.get("dirs").unwrap()).into_iter().collect(),
    })
}

fn pure(case: &Case) -> Outcome {
    let input = &case.input;
    let get = |key: &str| text(input.get(key).unwrap());
    let ok = |value: Value| Outcome::Ok(value);
    match case.op.as_str() {
        "frontmatter" => {
            let parsed = frontmatter_parser::parse_frontmatter(&get("raw"));
            ok(object(vec![
                ("data", Value::Object(parsed.data.clone())),
                ("content", parsed.content.clone().into()),
            ]))
        }
        "entry" => {
            let names = strings(input.get("names").unwrap());
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            ok(or_null(
                skill_entry_point::find_skill_entry_point(&names).map(|m| {
                    object(vec![
                        ("name", m.name.as_str().into()),
                        ("exact", m.exact.into()),
                    ])
                }),
            ))
        }
        "validName" => ok(skill_installer::is_valid_skill_name(&get("name")).into()),
        "validUrl" => ok(skill_installer::is_valid_repo_url(&get("url")).into()),
        "imports" => {
            let from = format!("/s/{}", get("from"));
            let hashed = tree(optional(input, "hashed"));
            match skill_import_scan::find_outside_imports(
                "/s",
                &from,
                &get("source"),
                hashed.as_ref(),
            ) {
                Ok(found) => ok(list(found.iter().map(String::as_str))),
                Err(e) => thrown(&e.into()),
            }
        }
        "leaves" => {
            let from = format!("/s/{}", get("from"));
            let hashed = tree(optional(input, "hashed"));
            match skill_import_scan::specifier_leaves_skill(
                "/s",
                &from,
                &get("specifier"),
                hashed.as_ref(),
            ) {
                Ok(leaves) => ok(leaves.into()),
                Err(e) => thrown(&e.into()),
            }
        }
        "isCode" => match skill_import_scan::is_skill_code_file(&get("name")) {
            Ok(code) => ok(code.into()),
            Err(e) => thrown(&e.into()),
        },
        "package" => {
            let from = format!("/s/{}", get("from"));
            let hashed = tree(optional(input, "hashed"));
            match skill_import_scan::find_outside_package_targets(
                "/s",
                &from,
                &get("source"),
                hashed.as_ref(),
            ) {
                Ok(found) => ok(list(found.iter().map(String::as_str))),
                Err(e) => thrown(&e.into()),
            }
        }
        "graph" => {
            let graph: Vec<(String, Option<Value>)> = input
                .get("graph")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| {
                    let pair = pair.as_array().unwrap();
                    (text(&pair[0]), pair.get(1).cloned())
                })
                .collect();
            let partition = match partition_dependency_graph(&graph) {
                Ok(partition) => partition,
                Err(e) => return thrown(&e),
            };
            ok(object(vec![
                ("order", list(partition.order.iter().map(String::as_str))),
                (
                    "unresolvable",
                    list(partition.unresolvable.iter().map(|(name, why)| {
                        list([Value::from(name.as_str()), Value::from(why.clone())])
                    })),
                ),
                (
                    "problems",
                    list(
                        graph.iter().map(|(_, raw)| {
                            or_null(dependency_list_problem(raw.as_ref()).unwrap())
                        }),
                    ),
                ),
            ]))
        }
        "search" => {
            let registry = input.get("registry").unwrap();
            let query = input
                .get("query")
                .unwrap()
                .as_str()
                .unwrap()
                .to_string_lossy();
            match skill_registry_client::search_registry(registry, &query) {
                Ok(found) => {
                    ok(list(found.into_iter().map(|(name, entry)| {
                        list([Value::from(name.as_str()), entry])
                    })))
                }
                Err(e) => thrown(&e),
            }
        }
        "shape" => ok(list(
            skill_gating::requirement_shape_problems(input.get("requires").unwrap()).unwrap(),
        )),
        "console" => {
            let fields: Vec<(String, Value)> = input
                .as_array()
                .unwrap()
                .iter()
                .map(|f| match f {
                    Value::Array(pair) => (text(&pair[0]), pair[1].clone()),
                    _ => panic!("no field"),
                })
                .collect();
            let fields: Vec<(&str, Value)> = fields
                .iter()
                .map(|(k, v)| (k.as_str(), v.clone()))
                .collect();
            ok(inspect_object(&fields).as_str().into())
        }
        "gates" => gates(input),
        "config" => config(input),
        other => panic!("no operation {other}"),
    }
}

/// The world the gates were recorded in: `which` knows `sb-yes` alone.
fn gates(input: &Value) -> Outcome {
    let sandbox = Sandbox::new(&json::parse("[]").unwrap());
    let bin = PathBuf::from(format!("{}/bin", sandbox.t));
    // Windows asks `where` in its place.
    for name in ["which", "where"] {
        sb_replay::stand_in(
            &bin,
            name,
            "case \"$1\" in sb-yes) exit 0;; *) exit 1;; esac\n",
        )
        .unwrap();
    }
    let env = sandbox.world.env.clone();
    env.set("SBT_SET", "1");
    env.set("SBT_EMPTY", "");
    let world = GateWorld {
        host: sandbox.world.host.clone(),
        env,
    };
    let requires = input
        .get("requires")
        .filter(|v| v.get("$js").is_none())
        .cloned();
    let requires = requires.filter(|_| input.get("requires").is_some());
    let config = optional(input, "config")
        .and_then(Value::as_object)
        .cloned();
    let active: Option<HashSet<String>> =
        optional(input, "active").map(|a| strings(a).into_iter().collect());
    let result = sb_rt::run(async move {
        skill_gating::check_gates(&world, requires.as_ref(), config.as_ref(), active.as_ref()).await
    })
    .unwrap();
    match result {
        Ok(result) => {
            let mut reasons: Vec<String> = result.reasons.iter().map(ToString::to_string).collect();
            reasons.sort_by(|a, b| sb_js::cmp16(a, b));
            let mut out = vec![
                ("passed", Value::from(result.passed)),
                ("reasons", list(reasons.iter().map(String::as_str))),
            ];
            if let Some(unevaluated) = &result.unevaluated {
                out.push(("unevaluated", list(unevaluated.iter().cloned())));
            }
            Outcome::Ok(object(out))
        }
        Err(e) => thrown(&e),
    }
}

fn config(input: &Value) -> Outcome {
    let sandbox = Sandbox::new(&json::parse("[]").unwrap());
    sandbox.world.env.set("STRADA_HOME", &sandbox.t);
    let path = format!("{}/skills.json", sandbox.t);
    std::fs::write(&path, text(input.get("text").unwrap())).unwrap();
    let world = sandbox.world.clone();
    let name = optional(input, "name").map_or_else(|| "t".to_owned(), text);
    let (read, refused) = sb_rt::run(async move {
        let read = skill_config::read_skill_config(world.clone()).await;
        let written = skill_config::set_skill_enabled(world, name, false).await;
        (read, written.err().map(|e| e.to_string()))
    })
    .unwrap();
    let mut shown = read.read_from.clone();
    if !shown.contains_key("entries") {
        shown.insert("entries", Object::new());
    }
    if let Some(unreadable) = &read.unreadable {
        shown.insert("unreadable", unreadable.clone());
    }
    let written = refused
        .is_none()
        .then(|| std::fs::read_to_string(&path).unwrap());
    Outcome::Ok(object(vec![
        ("read", Value::Object(shown)),
        ("written", or_null(written)),
        (
            "refused",
            or_null(refused.map(|m| sb_replay::mask_root(&m, &sandbox.t, "$T"))),
        ),
    ]))
}

/// Answers the registry's one request with what the step says.
struct Fetch {
    step: Value,
    calls: Rc<std::cell::RefCell<Vec<String>>>,
}

impl RegistryFetch for Fetch {
    fn fetch(&self, url: &str, _timeout_ms: f64) -> Task<Result<FetchResponse, String>> {
        self.calls.borrow_mut().push(format!("fetch {url}"));
        let result = match self.step.get("error") {
            Some(error) => Err(text(error)),
            None => Ok(FetchResponse {
                status: to_number(self.step.get("status").unwrap()) as u16,
                status_text: text(self.step.get("statusText").unwrap()),
                body: text(self.step.get("body").unwrap()).into_bytes(),
            }),
        };
        let task = Task::pending();
        task.settle(result);
        task
    }
}

struct Run {
    sandbox: Sandbox,
    loader: LoaderWorld,
    manager: Option<SkillManager>,
}

impl Run {
    fn manager(&mut self, step: &Value) -> SkillManager {
        let manager = self
            .manager
            .get_or_insert_with(|| SkillManager::new(self.loader.clone()))
            .clone();
        if let Some(config) = step.get("appConfig").and_then(Value::as_object) {
            manager.set_app_config(Some(config.clone()));
        }
        if let Some(mode) = step.get("registrar") {
            let mode = mode
                .as_str()
                .map(JsString::to_string_lossy)
                .unwrap_or_default();
            let registered = self.sandbox.calls.clone();
            let removed = self.sandbox.calls.clone();
            let closed = step.get("remover").is_some();
            manager.set_tool_registrar(
                Rc::new(move |tools: &[Rc<dyn ITool>]| {
                    let names: Vec<String> = tools.iter().map(|t| t.name()).collect();
                    registered
                        .borrow_mut()
                        .push(format!("register {}", names.join(",")));
                    match mode.as_str() {
                        "refuse" => Err(SkillError::Thrown("registry is full".into())),
                        "first" => Ok(Some(tools[..1].to_vec())),
                        "none" => Ok(Some(Vec::new())),
                        _ if mode
                            .strip_prefix("fail:")
                            .is_some_and(|of| names[0].starts_with(of)) =>
                        {
                            Err(SkillError::Thrown("no room".into()))
                        }
                        _ => Ok(None),
                    }
                }),
                Rc::new(move |names: &[String]| {
                    removed
                        .borrow_mut()
                        .push(format!("remove {}", names.join(",")));
                    match closed {
                        true => Err(SkillError::Thrown("registry is closed".into())),
                        false => Ok(()),
                    }
                }),
            );
        }
        manager
    }

    async fn discover(
        &self,
        root: Option<String>,
        extra: Vec<String>,
        include_shadowed: bool,
    ) -> Result<Vec<DiscoveredSkill>, SkillError> {
        Ok(skill_loader::discover_skills(
            self.loader.clone(),
            root,
            Some(extra),
            DiscoverOptions { include_shadowed },
        )
        .await)
    }

    async fn step(&mut self, step: &Value) -> Result<Value, SkillError> {
        let world = self.sandbox.world.clone();
        let t = self.sandbox.t.clone();
        let ws = format!("{t}/ws");
        let dir = optional(step, "dir")
            .map(|d| self.sandbox.at(d))
            .unwrap_or_default();
        let path = optional(step, "path")
            .map(|d| self.sandbox.at(d))
            .unwrap_or_default();
        let root = optional(step, "root").map(|d| self.sandbox.at(d));
        let name = step.get("name").map(text).unwrap_or_default();
        Ok(match text(step.get("op").unwrap()).as_str() {
            "discover" => {
                let extra = strings(step.get("extra").unwrap())
                    .iter()
                    .map(|e| format!("{t}/{e}"))
                    .collect();
                let shadowed = matches!(step.get("shadowed"), Some(Value::Bool(true)));
                let found = self.discover(root, extra, shadowed).await?;
                list(
                    found
                        .iter()
                        .filter(|f| f.tier.as_str() != "bundled")
                        .map(|f| {
                            let mut shown = entry(&sb_contracts::skills::types::SkillEntry {
                                manifest: f.manifest.clone(),
                                status: sb_contracts::skills::types::SkillStatus::Active,
                                tier: f.tier,
                                path: f.path.clone(),
                                gate_reason: None,
                                inject_withheld: None,
                                body: f.body.clone(),
                            });
                            // A discovered skill has no status yet.
                            if let Value::Object(shown) = &mut shown {
                                shown.insert("status", Value::Null);
                            }
                            shown
                        }),
                )
            }
            "tools" => {
                let found = self.discover(Some(ws), Vec::new(), false).await?;
                let skill = found.into_iter().find(|f| f.manifest.name == name).unwrap();
                let tools = skill_loader::load_skill_tools(self.loader.clone(), skill).await?;
                names(Some(&tools))
            }
            "loadAll" => {
                let extra = optional(step, "extra")
                    .map(|e| strings(e).iter().map(|e| format!("{t}/{e}")).collect());
                let entries = self.manager(step).load_all(root, extra).await?;
                list(
                    entries
                        .iter()
                        .filter(|e| e.tier.as_str() != "bundled")
                        .map(entry),
                )
            }
            "loadSingle" => match self.manager(step).load_single(path).await? {
                Some(hot) => object(vec![
                    ("entry", entry(&hot.entry)),
                    ("tools", names(hot.tools.as_deref())),
                ]),
                None => Value::Null,
            },
            "dispose" => {
                let manager = self.manager(step);
                manager.dispose().await?;
                number(manager.get_entries().len() as f64)
            }
            "env" => match step.get("quiet") {
                Some(_) => Value::Null,
                None => or_null(world.env.get(&text(step.get("key").unwrap()))),
            },
            "assess" => {
                let v = trust::assess_workspace_skill_trust(world, ws, dir, name, None).await?;
                let mut out = vec![("trusted", Value::from(v.trusted))];
                if let Some(sha) = &v.sha256 {
                    out.push(("sha256", sha.as_str().into()));
                } else {
                    out.push(("sha256", Value::Null));
                }
                if let Some(reason) = &v.reason {
                    out.push(("reason", reason.as_str().into()));
                }
                object(out)
            }
            "assessInject" => {
                match trust::assess_workspace_skill_injection(world, ws, dir, name, None).await? {
                    trust::SkillInjectionVerdict::Approved => {
                        object(vec![("approved", true.into())])
                    }
                    trust::SkillInjectionVerdict::Refused(reason) => object(vec![
                        ("approved", false.into()),
                        ("reason", reason.as_str().into()),
                    ]),
                }
            }
            op @ ("approve" | "approveInject") => {
                let done = if op == "approve" {
                    trust::approve_workspace_skill(world, ws, dir, None).await?
                } else {
                    trust::approve_workspace_skill_injection(world, ws, dir, None).await?
                };
                object(vec![
                    ("projectId", done.project_id.as_str().into()),
                    ("skillKey", done.skill_key.as_str().into()),
                    ("sha256", done.sha256.as_str().into()),
                    ("fileCount", number(done.file_count as f64)),
                    ("recordPath", done.record_path.as_str().into()),
                ])
            }
            "revoke" => trust::revoke_workspace_skill(world, ws, dir).await?.into(),
            "rows" => {
                let project = step.get("project").map(text).unwrap_or_else(|| "ws".into());
                let id = if project.starts_with('/') {
                    project
                } else {
                    trust::project_identity(format!("{t}/{project}")).await
                };
                let store = trust::open_skill_trust_store(
                    &world,
                    trust::SkillTrustStoreOptions::default(),
                )?;
                let rows = store.list(&id);
                let _ = store.close();
                list(rows?.iter().map(|row| {
                    let mut record = vec![("sha256", Value::from(row.record.sha256.as_str()))];
                    if let Some(count) = row.record.file_count {
                        record.push(("fileCount", number(count)));
                    }
                    record.push(("approvedAtIso", row.record.approved_at_iso.as_str().into()));
                    object(vec![
                        ("skillKey", row.skill_key.as_str().into()),
                        ("record", object(record)),
                    ])
                }))
            }
            "scan" => {
                let limits = optional(step, "limits").map(|l| {
                    let n = |key: &str| to_number(l.get(key).unwrap());
                    trust::SkillScanLimits {
                        max_files: n("maxFiles"),
                        max_bytes: n("maxBytes"),
                        max_depth: n("maxDepth"),
                    }
                });
                match trust::scan_skill_content(dir, limits).await? {
                    Some(scan) => {
                        let mut out = vec![
                            ("fileCount", number(scan.file_count as f64)),
                            ("byteCount", number(scan.byte_count as f64)),
                            ("symlinks", list(scan.symlinks.iter().map(String::as_str))),
                            ("entryPoint", or_null(scan.entry_point.as_deref())),
                            (
                                "outsideImports",
                                list(scan.outside_imports.iter().map(String::as_str)),
                            ),
                            ("sha256", or_null(scan.sha256.as_deref())),
                        ];
                        if scan.exceeded.is_none() {
                            out.push(("exceeded", Value::Null));
                        }
                        if let Some(breach) = &scan.exceeded {
                            out.push((
                                "exceeded",
                                object(vec![
                                    ("limit", breach.limit.as_str().into()),
                                    ("max", number(breach.max)),
                                    ("at", breach.at.as_str().into()),
                                ]),
                            ));
                        }
                        object(out)
                    }
                    None => Value::Null,
                }
            }
            "hash" => or_null(trust::hash_skill_content(dir, None).await?),
            "install" => {
                let url = text(step.get("url").unwrap());
                let done = skill_installer::install_skill_from_repo(world, name, url).await?;
                let mut out = vec![("success", Value::from(done.success))];
                if let Some(error) = done.error {
                    out.push(("error", error.into()));
                }
                if let Some(target) = &done.target_dir {
                    out.push(("targetDir", target.as_str().into()));
                }
                if let Some(sha) = &done.pinned_sha {
                    out.push(("pinnedSha", sha.as_str().into()));
                }
                object(out)
            }
            "readPin" => match skill_pin::read_pin(dir).await {
                Some(pin) => object(vec![
                    ("pinnedSha", pin.pinned_sha.as_str().into()),
                    ("pinnedAtIso", pin.pinned_at_iso.clone()),
                ]),
                None => Value::Null,
            },
            "drift" => or_null(skill_pin::describe_pin_drift(world, dir, name).await?),
            "pull" => {
                let out = skill_pin::pull_skill_checkout(&world, &dir).await?;
                object(vec![
                    ("exitCode", number(out.exit_code as f64)),
                    ("stdout", out.stdout.clone().into()),
                    ("stderr", out.stderr.clone().into()),
                ])
            }
            "write" => {
                std::fs::write(path, text(step.get("text").unwrap())).unwrap();
                Value::Null
            }
            "bytes" => {
                let hex = text(step.get("hex").unwrap());
                let once: Vec<u8> = hex
                    .as_bytes()
                    .chunks(2)
                    .map(|two| u8::from_str_radix(std::str::from_utf8(two).unwrap(), 16).unwrap())
                    .collect();
                let times = step.get("times").map_or(1.0, to_number) as usize;
                std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
                std::fs::write(path, once.repeat(times)).unwrap();
                Value::Null
            }
            "sql" => {
                let sql = text(step.get("text").unwrap());
                let db = sb_sqlite::open_database(&format!("{t}/home/trusted-skills.db"))?;
                sb_sqlite::exec(&db, &sql)?;
                Value::Null
            }
            "files" => {
                let mut names: Vec<String> = std::fs::read_dir(path)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().into_string().unwrap())
                    .filter(|n| !n.ends_with("-wal") && !n.ends_with("-shm"))
                    .collect();
                names.sort_by(|a, b| sb_js::cmp16(a, b));
                list(names.iter().map(String::as_str))
            }
            "entries" => {
                let entries = self.manager(step).get_entries();
                list(
                    entries
                        .iter()
                        .filter(|e| e.tier.as_str() != "bundled")
                        .map(entry),
                )
            }
            "rm" => {
                let _ = std::fs::remove_dir_all(&path);
                let _ = std::fs::remove_file(&path);
                Value::Null
            }
            "age" => {
                let ms = to_number(step.get("ms").unwrap());
                let when =
                    std::time::SystemTime::now() - std::time::Duration::from_millis(ms as u64);
                std::fs::File::options()
                    .write(true)
                    .open(path)
                    .and_then(|f| f.set_modified(when))
                    .map_err(|e| SkillError::Thrown(e.to_string()))?;
                Value::Null
            }
            "cache" => {
                or_null(std::fs::read_to_string(format!("{t}/home/skill-registry.json")).ok())
            }
            "fetch" => {
                let fetch = Rc::new(Fetch {
                    step: step.clone(),
                    calls: self.sandbox.calls.clone(),
                });
                let force = matches!(step.get("force"), Some(Value::Bool(true)));
                skill_registry_client::fetch_registry(world, fetch, force).await
            }
            op @ ("resolve" | "resolveNone") => {
                let context = ToolContext {
                    project_path: if op == "resolve" { ws } else { String::new() },
                    ..ToolContext::default()
                };
                let input = if op == "resolve" {
                    text(step.get("input").unwrap())
                } else {
                    "a".into()
                };
                match resolve_project_path(context, input).await? {
                    ProjectPathResult::Ok { full_path } => object(vec![
                        ("ok", true.into()),
                        ("fullPath", full_path.as_str().into()),
                    ]),
                    ProjectPathResult::Refused { error } => {
                        object(vec![("ok", false.into()), ("error", error.as_str().into())])
                    }
                }
            }
            "walk" => {
                let limits = optional(step, "limits").map(|l| ProjectWalkLimits {
                    max_depth: to_number(l.get("maxDepth").unwrap()),
                    max_entries: to_number(l.get("maxEntries").unwrap()),
                });
                let few = limits.as_ref().is_some_and(|l| l.max_entries < 10.0);
                let mut files = ProjectFiles::new(&root.unwrap(), limits);
                let mut walk = ProjectWalk { truncated: false };
                let mut found = Vec::new();
                while let Some(file) = files.next(&mut walk).await? {
                    // `path.relative` separates with `\` on Windows; the recording is Linux's.
                    found.push(if cfg!(windows) {
                        assert!(!file.rel_path.contains('/'), "{}", file.rel_path);
                        file.rel_path.replace('\\', "/")
                    } else {
                        file.rel_path
                    });
                }
                found.sort_by(|a, b| sb_js::cmp16(a, b));
                let found = if few {
                    Value::from(found.len() <= 2)
                } else {
                    list(found.iter().map(String::as_str))
                };
                object(vec![("found", found), ("truncated", walk.truncated.into())])
            }
            "read" => match read_regular_file(path, to_number(step.get("max").unwrap())).await {
                RegularFileRead::Text { text, size } => object(vec![
                    ("kind", "text".into()),
                    ("text", text.as_str().into()),
                    ("size", number(size as f64)),
                ]),
                RegularFileRead::TooLarge { size } => object(vec![
                    ("kind", "too-large".into()),
                    ("size", number(size as f64)),
                ]),
                RegularFileRead::NotAFile => object(vec![("kind", "not-a-file".into())]),
                RegularFileRead::Error { message } => object(vec![
                    ("kind", "error".into()),
                    ("message", message.as_str().into()),
                ]),
            },
            "search" => {
                let files = strings(step.get("files").unwrap())
                    .into_iter()
                    .map(|file| SearchableText {
                        text: std::fs::read_to_string(format!("{t}/{file}")).unwrap(),
                        file,
                    })
                    .collect();
                let max = to_number(step.get("max").unwrap());
                let pattern = text(step.get("pattern").unwrap());
                match search_lines_in_worker(pattern, files, max, None).await? {
                    Some(matches) => list(matches.into_iter().map(|m| {
                        object(vec![
                            ("file", m.file.as_str().into()),
                            ("line", number(m.line as f64)),
                            ("text", m.text.into()),
                        ])
                    })),
                    None => Value::Null,
                }
            }
            other => panic!("no step {other}"),
        })
    }
}

thread_local! {
    static BUNDLED: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
}

/// The lines logged after `marker`.
fn logged(marker: &str) -> Value {
    let kept = sb_log::logger::get_log_ring_buffer();
    let from = kept
        .iter()
        .rposition(|line| line.message.to_string_lossy() == marker)
        .unwrap()
        + 1;
    list(kept[from..].iter().map(|line| {
        list([
            Value::from(line.level.name()),
            Value::from(line.message.clone()),
            or_null(line.meta.clone().map(Value::Object)),
        ])
    }))
}

fn scenario(case: &Case) -> Outcome {
    let sandbox = Sandbox::new(case.input.get("files").unwrap());
    let loader = LoaderWorld {
        world: sandbox.world.clone(),
        bundled_dir: format!("{}/src/skills/bundled", repo()),
        importer: Rc::new(common::Importer {
            bundled_dir: format!("{}/src/skills/bundled", repo()),
            bundled: BUNDLED.with(|b| b.borrow().clone()),
        }),
    };
    let steps = case
        .input
        .get("steps")
        .unwrap()
        .as_array()
        .unwrap()
        .to_vec();
    let mut run = Run {
        sandbox,
        loader,
        manager: None,
    };
    let results = sb_rt::run(async move {
        let mut results = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            run.sandbox.calls.borrow_mut().clear();
            let marker = format!("#step {i}");
            let _ = sb_log::logger::get_logger_safe().info(marker.as_str(), None);
            let outcome = match run.step(step).await {
                Ok(value) => ("ok", run.sandbox.mask(&value)),
                Err(e) => ("err", run.sandbox.mask(&e.to_string().as_str().into())),
            };
            let calls = list(run.sandbox.calls.borrow().iter().map(String::as_str));
            let git_log = format!("{}/git.log", run.sandbox.t);
            let git = std::fs::read_to_string(&git_log).unwrap_or_default();
            let _ = std::fs::remove_file(&git_log);
            results.push(object(vec![
                outcome,
                ("calls", run.sandbox.mask(&calls)),
                ("logs", run.sandbox.mask(&logged(&marker))),
                ("git", run.sandbox.mask(&git.as_str().into())),
            ]));
        }
        Value::from(results)
    })
    .unwrap();
    if std::env::var_os("SB_SHOW").is_some() {
        println!("{}", json::stringify(&results).unwrap());
    }
    Outcome::Ok(results)
}

/// A walk that has passed over a folder too deep stops at the next entry, so what it found by
/// then is the listing's order: NTFS lists `a.txt` before `sub`, the recording had them the other
/// way round.
fn as_ntfs_lists(case: &mut Case) {
    if case.name != "projectFiles" {
        return;
    }
    let Outcome::Ok(recorded) = &case.expect else {
        return;
    };
    let text = json::stringify(recorded).unwrap();
    let from = r#""found":["sub/b.txt"],"truncated":true"#;
    assert!(text.contains(from), "{text}");
    let text = text.replace(from, r#""found":["a.txt","sub/b.txt"],"truncated":true"#);
    case.expect = Outcome::Ok(json::parse(&text).unwrap());
}

/// Whether a case was answered by the `/bin/sh` stand-in for `git` or `which`, which Windows
/// cannot run; `hashes` stops at a limit in the walk's order, which is Unix's (`readdir` sorts
/// there only).
fn needs_a_shell_stand_in(case: &Case) -> bool {
    let input = json::stringify(&case.input).unwrap_or_default();
    match case.op.as_str() {
        "gates" => input.contains("\"sb-yes\""),
        "scenario" => {
            let ran_git = matches!(&case.expect, Outcome::Ok(Value::Array(steps))
                if steps.iter().any(|step| step
                    .get("git")
                    .and_then(Value::as_str)
                    .is_some_and(|log| !log.to_string_lossy().is_empty())));
            ran_git || input.contains("bins:") || case.name == "hashes"
        }
        _ => false,
    }
}

#[test]
fn every_recorded_case_plays_the_same() {
    // Another fixture, for inputs made after the port was written.
    let other = std::env::var_os("SB_W7EXT1_FIXTURE").map(PathBuf::from);
    let recorded =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-extensions/W7-EXT1");
    let log = sb_replay::TempDir::new().unwrap();
    sb_log::logger::create_logger("debug", &log.join("log")).unwrap();
    let fixtures = other.map_or_else(
        || {
            ["cases.json", "heldout.json", "checker.json"]
                .map(|f| recorded.join(f))
                .to_vec()
        },
        |other| vec![other],
    );
    for fixture in fixtures.iter().filter(|f| sb_replay::exists(f)) {
        let cases = load_here(fixture).unwrap();
        assert!(!cases.is_empty());
        for case in cases.iter().filter(|c| c.op == "bundled") {
            let Outcome::Ok(tools) = &case.expect else {
                panic!("the bundled skills did not record")
            };
            BUNDLED.with(|b| *b.borrow_mut() = tools.clone());
        }
        let cases: Vec<Case> = cases.into_iter().filter(|c| c.op != "bundled").collect();
        let only = std::env::var("SB_CASE").ok();
        let cases: Vec<Case> = cases
            .into_iter()
            .filter(|c| only.as_ref().is_none_or(|o| c.name.starts_with(o)))
            .collect();
        let mut cases: Vec<Case> = cases
            .into_iter()
            .filter(|c| !(cfg!(windows) && needs_a_shell_stand_in(c)))
            .collect();
        if cfg!(windows) {
            let here = recorded_here(fixture).unwrap();
            cases
                .iter_mut()
                .filter(|case| !here.contains(&case.name))
                .for_each(as_ntfs_lists);
            for case in &mut cases {
                case.expect = slashed_outcome(&case.expect);
            }
        }
        let run = |case: &Case| {
            let got = match case.op.as_str() {
                "scenario" => scenario(case),
                _ => pure(case),
            };
            if cfg!(windows) {
                slashed_outcome(&got)
            } else {
                got
            }
        };
        let report = replay(&cases, run);
        if report.failed > 0 {
            // The report shows the first difference; every case that differs is named.
            let differ: Vec<&str> = cases
                .iter()
                .filter(|c| replay(std::slice::from_ref(*c), run).failed > 0)
                .map(|c| c.name.as_str())
                .collect();
            panic!("{}: {report}\ndiffer: {differ:?}", fixture.display());
        }
    }
}
