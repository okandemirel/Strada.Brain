//! Cases recorded from the dependency, setup state, catalog and reload modules
//! (`rust/fixtures/sb-config/W2-CFG2/record.ts`). Project trees are built again, with the fake
//! `git`, `npm` and `which` of the recording on `PATH`. `SB_CASES` names another recording.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_config::common::setup_state::*;
use sb_config::common::web_static_dir::{dir_has_built_assets, resolve_web_static_dir};
use sb_config::config::config_catalog::{
    build_config_catalog_entries, describe_config_entry, summarize_config_catalog,
};
use sb_config::config::package_checkout::{exists_sync, is_incomplete_checkout};
use sb_config::config::strada_deps::*;
use sb_config::core::setup_env_reload::{ReloadEnvOptions, reload_env_after_setup};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::node_fs::symlink;
use sb_log::runtime_paths::{Env, Platform};
#[cfg(unix)]
use sb_replay::assert_replay;
use sb_replay::{Case, Outcome, TempDir, object};
use sb_values::common::setup_contract::{
    PostSetupBootstrap, PostSetupBootstrapAutonomy, SetupProviderFailure, SetupStatusResponse,
};

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(JsString::to_string_lossy)
}

fn need(value: Option<&Value>) -> String {
    text(value).unwrap()
}

fn items(value: Option<&Value>) -> Vec<Value> {
    value.and_then(Value::as_array).unwrap_or_default().to_vec()
}

fn env_of(value: Option<&Value>) -> Env {
    let entries = value.and_then(Value::as_object).into_iter();
    entries
        .flat_map(Object::iter)
        .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
        .collect()
}

/// Puts `from` as `to` in every string.
fn swap(value: &Value, from: &str, to: &str) -> Value {
    let swapped = |s: &JsString| {
        let (from, to): (Vec<u16>, Vec<u16>) =
            (from.encode_utf16().collect(), to.encode_utf16().collect());
        let units = s.units();
        let mut out = Vec::new();
        let mut at = 0;
        while at < units.len() {
            if units[at..].starts_with(&from) {
                out.extend_from_slice(&to);
                at += from.len();
            } else {
                out.push(units[at]);
                at += 1;
            }
        }
        JsString::from_units(out)
    };
    match value {
        Value::String(s) => Value::from(swapped(s)),
        Value::Array(list) => Value::Array(list.iter().map(|v| swap(v, from, to)).collect()),
        Value::Object(o) => {
            let mut out = Object::new();
            for (key, v) in o.iter() {
                out.insert(swapped(key), swap(v, from, to));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// A string of more than 5000 units as the recording holds it: its length and its ends.
fn shorten(value: &Value) -> Value {
    match value {
        Value::String(s) if s.len() > 5000 => {
            let mut out = s.slice(0, Some(100));
            out.push_str(&format!("<{} units>", s.len()));
            out.push(&s.slice(-100, None));
            Value::from(out)
        }
        Value::Array(list) => Value::Array(list.iter().map(shorten).collect()),
        Value::Object(o) => {
            let mut out = Object::new();
            for (key, v) in o.iter() {
                out.insert(key.clone(), shorten(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn build(input: &Value, root: &str) {
    let fill = |s: String| s.replace("<tmp>", root);
    fs::create_dir_all(format!("{root}/bin")).unwrap();
    for entry in items(input.get("files")) {
        let entry = entry.as_array().unwrap();
        let full = PathBuf::from(format!("{root}/{}", need(entry.first())));
        match text(entry.get(1)) {
            None => fs::create_dir_all(full).unwrap(),
            Some(content) => {
                fs::create_dir_all(full.parent().unwrap()).unwrap();
                // Node writes a lone surrogate as U+FFFD, and so does the lossy text.
                fs::write(full, fill(content)).unwrap();
            }
        }
    }
    for entry in items(input.get("links")) {
        let entry = entry.as_array().unwrap();
        let full = format!("{root}/{}", need(entry.first()));
        fs::create_dir_all(Path::new(&full).parent().unwrap()).unwrap();
        symlink(&fill(need(entry.get(1))), &full).unwrap();
    }
    // A script names the world's folder with `/`, which `sh` on Windows reads too.
    let sh = root.replace('\\', "/");
    for (name, body) in input
        .get("scripts")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Object::iter)
    {
        let body = body.as_str().unwrap().to_string_lossy();
        let bin = PathBuf::from(format!("{root}/bin"));
        let body = format!("{}\n", body.replace("<tmp>", &sh));
        sb_replay::stand_in(&bin, &name.to_string_lossy(), &body).unwrap();
    }
}

fn overrides(value: Option<&Value>) -> Option<StradaDependencyOverrides> {
    let value = value.filter(|v| v.as_object().is_some())?;
    let get = |name: &str| text(value.get(name));
    Some(StradaDependencyOverrides {
        core_repo_url: get("coreRepoUrl"),
        modules_repo_url: get("modulesRepoUrl"),
        mcp_repo_url: get("mcpRepoUrl"),
        mcp_path: get("mcpPath"),
        mcp_allow_project_local: value.get("mcpAllowProjectLocal").and_then(Value::as_bool),
        core_path: get("corePath"),
        modules_path: get("modulesPath"),
    })
}

fn check_options(call: &Value) -> Option<StradaDepsCheckOptions> {
    text(call.get("installRoot")).map(|root| StradaDepsCheckOptions {
        install_root: Some(root),
    })
}

fn ok(value: Value) -> Value {
    object([("ok", value)])
}

fn err(message: impl ToString) -> Value {
    object([("err", message.to_string().into())])
}

fn optional(out: &mut Object, name: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        out.insert(name, value.into());
    }
}

fn recommendation(r: &McpRecommendation) -> Value {
    let mut out = Object::new();
    out.insert("recommended", Value::Bool(r.recommended));
    out.insert("reason", Value::from(r.reason.clone()));
    let features = r.feature_list.iter().map(|f| Value::from(f.as_str()));
    out.insert("featureList", Value::Array(features.collect()));
    optional(&mut out, "discoveryHint", r.discovery_hint.as_deref());
    optional(&mut out, "installHint", r.install_hint);
    Value::Object(out)
}

async fn perform(call: Value, host: Rc<DepsHost>, root: String) -> Value {
    let log = format!("{root}/log");
    let _ = fs::remove_file(&log);
    let project = text(call.get("project"));
    let config = overrides(call.get("config"));
    let config = config.as_ref();
    let project_text = project.clone().unwrap_or_default();
    match need(call.get("f")).as_str() {
        "check" => {
            let options = check_options(&call);
            ok(check_strada_deps(&host, &project_text, config, options.as_ref()).to_value())
        }
        "detect" => {
            let options = check_options(&call);
            ok(detect_strada_mcp(&host, config, project.as_deref(), options.as_ref()).to_value())
        }
        "support" => {
            let scan = text(call.get("scan"));
            let options = ProjectSupportOptions {
                unity_project_path: project,
                config: config.cloned(),
                deps: scan.map(|p| check_strada_deps(&host, &p, config, None)),
                unity_editor_path: text(call.get("editor")),
            };
            match evaluate_project_support(&host, &options) {
                Ok(verdict) => {
                    let lines = format_project_matrix(&verdict);
                    ok(object([
                        ("verdict", verdict.to_value()),
                        (
                            "lines",
                            Value::Array(lines.into_iter().map(Value::from).collect()),
                        ),
                    ]))
                }
                Err(e) => err(e.message),
            }
        }
        "recommend" => {
            let status = check_strada_deps(&host, &project_text, config, None);
            match build_mcp_recommendation(&status, overrides(call.get("given")).as_ref()) {
                Ok(r) => ok(recommendation(&r)),
                Err(e) => err(e.message),
            }
        }
        "trust" => {
            let install = need(call.get("install"));
            let trust = assess_strada_mcp_load_trust(&host, &install, project.as_deref(), config);
            let mut out = Object::new();
            out.insert("trusted", Value::Bool(trust.trusted));
            optional(&mut out, "reason", trust.reason.as_deref());
            ok(Value::Object(out))
        }
        "version" => {
            let read = read_unity_project_version(&host, &project_text).unwrap();
            let mut out = Object::new();
            let version = read.version.as_deref().map_or(Value::Null, Value::from);
            out.insert("version", version);
            out.insert("path", Value::from(read.path.as_str()));
            optional(&mut out, "problem", read.problem);
            ok(Value::Object(out))
        }
        "incomplete" => {
            let dir = if Path::new(&project_text).has_root() {
                project_text
            } else {
                format!("{}/{project_text}", host.cwd)
            };
            ok(Value::Bool(is_incomplete_checkout(&dir, exists_sync)))
        }
        which => {
            let failed = |e: JsString| object([("kind", "err".into()), ("error", e.into())]);
            let done = |v: Value| object([("kind", "ok".into()), ("value", v)]);
            let result = if which == "install" {
                let package = match need(call.get("pkg")).as_str() {
                    "core" => FrameworkKind::Core,
                    _ => FrameworkKind::Modules,
                };
                install_strada_dep(host.clone(), project_text.clone(), package, config.cloned())
                    .await
                    .map_or_else(failed, |path| done(path.into()))
            } else {
                let target = match need(call.get("target")).as_str() {
                    "assets" => McpInstallTarget::Assets,
                    _ => McpInstallTarget::Packages,
                };
                install_strada_mcp_submodule(
                    host.clone(),
                    project_text.clone(),
                    target,
                    config.cloned(),
                )
                .await
                .map_or_else(failed, |plan| {
                    done(object([
                        ("target", plan.target.as_str().into()),
                        ("submodulePath", plan.submodule_path.into()),
                        ("unityPackagePath", plan.unity_package_path.into()),
                        ("manifestPath", plan.manifest_path.into()),
                        ("manifestDependency", plan.manifest_dependency.into()),
                        ("npmInstallRan", Value::Bool(plan.npm_install_ran)),
                    ]))
                })
            };
            let manifest = if Path::new(&project_text).has_root() {
                format!("{project_text}/Packages/manifest.json")
            } else {
                format!("{root}/{project_text}/Packages/manifest.json")
            };
            let written = fs::read(manifest).ok();
            object([
                ("result", result),
                ("log", fs::read_to_string(log).unwrap_or_default().into()),
                (
                    "manifest",
                    written.map_or(Value::Null, |b| String::from_utf8_lossy(&b).as_ref().into()),
                ),
            ])
        }
    }
}

fn sh_root(root: &str) -> String {
    root.replace('\\', "/")
}

/// As the recorder masks it on Windows: a string that names the world's folder is read with `/`.
fn slashed(value: &Value) -> Value {
    match value {
        Value::String(s) if s.to_string_lossy().contains("<tmp>") => swap(value, "\\", "/"),
        Value::Array(list) => Value::Array(list.iter().map(slashed).collect()),
        Value::Object(o) => {
            let mut out = Object::new();
            for (key, v) in o.iter() {
                out.insert(key.clone(), slashed(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn world(input: &Value) -> Outcome {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    build(input, &root);
    let path = if cfg!(windows) {
        sb_js::path::join(&[&root, "bin"])
    } else {
        format!("{root}/bin:/usr/bin:/bin")
    };
    let mut env = Env::from([
        ("PATH".to_owned(), path),
        (
            "STRADA_INSTALL_ROOT".to_owned(),
            format!("{root}/home/Strada.Brain"),
        ),
    ]);
    for (key, value) in env_of(input.get("env")) {
        env.insert(key, value.replace("<tmp>", &root));
    }
    let host = Rc::new(DepsHost {
        env,
        cwd: root.clone(),
        install_root: "/nowhere".to_owned(),
        platform: if cfg!(windows) {
            Platform::Win32
        } else {
            Platform::Posix
        },
    });
    let calls = items(input.get("calls"));
    let calls: Vec<Value> = calls.iter().map(|c| swap(c, "<tmp>", &root)).collect();
    let at = root.clone();
    let results = sb_rt::run(async move {
        let mut results = Vec::new();
        for call in calls {
            results.push(perform(call, host.clone(), at.clone()).await);
        }
        Value::Array(results)
    })
    .unwrap();
    let mut results = swap(&results, &root, "<tmp>");
    if cfg!(windows) {
        results = slashed(&swap(&results, &sh_root(&root), "<tmp>"));
    }
    Outcome::Ok(shorten(&results))
}

fn failures(value: Option<&Value>) -> Option<Vec<SetupProviderFailure>> {
    let list = value?.as_array()?;
    Some(
        list.iter()
            .map(|f| SetupProviderFailure {
                provider_id: need(f.get("providerId")),
                provider_name: need(f.get("providerName")),
                detail: need(f.get("detail")),
            })
            .collect(),
    )
}

fn bootstrap(value: Option<&Value>) -> Option<PostSetupBootstrap> {
    let value = value.filter(|v| v.as_object().is_some())?;
    value.get("language")?;
    Some(PostSetupBootstrap {
        language: need(value.get("language")),
        autonomy: value.get("autonomy").map(|a| PostSetupBootstrapAutonomy {
            enabled: true,
            hours: a.get("hours").and_then(Value::as_number),
        }),
    })
}

fn bootstrap_value(b: &PostSetupBootstrap) -> Value {
    let mut out = Object::new();
    out.insert("language", Value::from(b.language.as_str()));
    if let Some(autonomy) = &b.autonomy {
        let mut inner = Object::new();
        inner.insert("enabled", Value::Bool(autonomy.enabled));
        optional(&mut inner, "hours", autonomy.hours.map(Value::Number));
        out.insert("autonomy", Value::Object(inner));
    }
    Value::Object(out)
}

fn failure_list(list: &[SetupProviderFailure]) -> Value {
    Value::Array(
        list.iter()
            .map(|f| {
                object([
                    ("providerId", f.provider_id.as_str().into()),
                    ("providerName", f.provider_name.as_str().into()),
                    ("detail", f.detail.as_str().into()),
                ])
            })
            .collect(),
    )
}

fn status_of(value: &Value) -> SetupStatusResponse {
    SetupStatusResponse {
        state: need(value.get("state")),
        detail: text(value.get("detail")),
        ready_url: text(value.get("readyUrl")),
        provider_failures: failures(value.get("providerFailures")),
        provider_warnings: failures(value.get("providerWarnings")),
        post_setup_bootstrap: bootstrap(value.get("postSetupBootstrap")),
    }
}

/// `{ state }`, or what `createSetupStatus` gives for the other states.
fn created(s: &SetupStatusResponse) -> Value {
    let mut out = Object::new();
    out.insert("state", Value::from(s.state.as_str()));
    optional(&mut out, "detail", s.detail.as_deref());
    optional(&mut out, "readyUrl", s.ready_url.as_deref());
    Value::Object(out)
}

fn or_undefined<T>(value: Option<&T>, make: impl Fn(&T) -> Value) -> Value {
    value.map_or(Value::Undefined, make)
}

fn view(status: &SetupStatusResponse) -> Value {
    derive_setup_bootstrap_view(status).map_or(Value::Null, |v| {
        object([
            ("saveStatus", v.save_status.as_str().into()),
            ("detail", v.detail.into()),
            (
                "readyUrl",
                or_undefined(v.ready_url.as_ref(), |u| u.as_str().into()),
            ),
            ("shouldPoll", Value::Bool(v.should_poll)),
            ("canRetry", Value::Bool(v.can_retry)),
        ])
    })
}

fn transition(input: &Value) -> Outcome {
    let current = status_of(input.get("current").unwrap());
    let t = input.get("transition").unwrap();
    let detail = text(t.get("detail"));
    let ready_url = text(t.get("readyUrl"));
    let kind = need(t.get("type"));
    let transition = match kind.as_str() {
        "reset" => SetupStatusTransition::Reset,
        "config_saved" => SetupStatusTransition::ConfigSaved {
            detail,
            ready_url,
            provider_warnings: failures(t.get("providerWarnings")),
            post_setup_bootstrap: bootstrap(t.get("postSetupBootstrap")),
        },
        "bootstrap_starting" => SetupStatusTransition::BootstrapStarting { detail, ready_url },
        "bootstrap_ready" => SetupStatusTransition::BootstrapReady { ready_url, detail },
        _ => SetupStatusTransition::BootstrapFailed {
            detail: detail.unwrap(),
        },
    };
    let next = transition_setup_status(&current, transition);
    let shown = if kind == "reset" {
        created(&next)
    } else {
        let string = |s: &String| Value::from(s.as_str());
        object([
            ("state", next.state.as_str().into()),
            ("detail", or_undefined(next.detail.as_ref(), string)),
            ("readyUrl", or_undefined(next.ready_url.as_ref(), string)),
            (
                "providerWarnings",
                or_undefined(next.provider_warnings.as_ref(), |l| failure_list(l)),
            ),
            (
                "postSetupBootstrap",
                or_undefined(next.post_setup_bootstrap.as_ref(), bootstrap_value),
            ),
        ])
    };
    Outcome::Ok(object([
        ("next", shown),
        ("view", view(&next)),
        ("before", view(&current)),
        (
            "detail",
            get_setup_status_detail(&current.state, current.detail.as_deref()).into(),
        ),
    ]))
}

fn descriptor(key: &str) -> Value {
    let found = describe_config_entry(key);
    object([
        ("category", found.category.into()),
        ("tier", found.tier.as_str().into()),
        ("description", found.description.into()),
    ])
}

fn catalog(input: &Value) -> Outcome {
    let entries = build_config_catalog_entries(input.get("config").unwrap().as_object().unwrap());
    let summary = summarize_config_catalog(&entries);
    let entries = entries.iter().map(|e| {
        object([
            ("key", e.key.as_str().into()),
            ("value", e.value.clone()),
            ("category", e.category.as_str().into()),
            ("tier", e.tier.as_str().into()),
            ("description", e.description.as_str().into()),
        ])
    });
    Outcome::Ok(object([
        ("entries", Value::Array(entries.collect())),
        (
            "summary",
            object([
                ("core", Value::Number(summary.core)),
                ("advanced", Value::Number(summary.advanced)),
                ("experimental", Value::Number(summary.experimental)),
            ]),
        ),
    ]))
}

/// The candidates can be relative, so this runs from the tree; no other case reads the working
/// directory of the process.
fn static_dirs(input: &Value) -> Outcome {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    build(input, &root);
    let before = std::env::current_dir().unwrap();
    std::env::set_current_dir(&root).unwrap();
    let given: Vec<String> = items(input.get("candidates"))
        .iter()
        .map(|c| need(Some(c)).replace("<tmp>", &root))
        .collect();
    let each = given.iter().map(|d| Value::Bool(dir_has_built_assets(d)));
    let out = object([
        ("each", Value::Array(each.collect())),
        ("resolved", resolve_web_static_dir(&given).into()),
    ]);
    std::env::set_current_dir(before).unwrap();
    Outcome::Ok(swap(&out, &root, "<tmp>"))
}

fn reload(input: &Value) -> Outcome {
    let dir = TempDir::new().unwrap();
    let file = dir.join(".env");
    if let Some(content) = text(input.get("text")) {
        fs::write(&file, content).unwrap();
    }
    let mut env = env_of(input.get("env"));
    let own = input.get("processEnv").and_then(Value::as_bool) == Some(true);
    let mut process = Env::new();
    if let Some(key) = text(input.get("dotenvKey")) {
        let target = if own { &mut env } else { &mut process };
        target.insert("DOTENV_KEY".to_owned(), key);
    }
    let removed: Vec<String> = items(input.get("removedKeys"))
        .iter()
        .map(|k| need(Some(k)))
        .collect();
    reload_env_after_setup(ReloadEnvOptions {
        path: &file,
        env: &mut env,
        process_env: (!own).then_some(&process),
        removed_keys: &removed,
        home_dir: "/nowhere",
    })
    .unwrap();
    let mut entries: Vec<(String, String)> = env.into_iter().collect();
    entries.sort();
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(key, Value::from(value));
    }
    Outcome::Ok(Value::Object(out))
}

fn unity(input: &Value) -> Outcome {
    let parse = |name| parse_unity_version(&need(input.get(name))).unwrap();
    let (left, right) = (parse("a"), parse("b"));
    let parts = |v: &Option<UnityVersionParts>| {
        v.as_ref().map_or(Value::Null, |v| {
            object([
                ("major", Value::Number(v.major)),
                ("minor", Value::Number(v.minor)),
                ("patch", Value::Number(v.patch)),
                ("suffix", v.suffix.as_str().into()),
            ])
        })
    };
    let order = left
        .as_ref()
        .zip(right.as_ref())
        .map_or(Value::Null, |(a, b)| {
            Value::Number(f64::from(compare_unity_versions(a, b)))
        });
    Outcome::Ok(object([
        ("left", parts(&left)),
        ("right", parts(&right)),
        ("order", order),
    ]))
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    match case.op.as_str() {
        "world" => world(input),
        "create" => {
            let state = text(input.get("state")).unwrap_or_else(|| "collecting".to_owned());
            Outcome::Ok(created(&create_setup_status(&state)))
        }
        "href" => Outcome::Ok(build_setup_retry_href().into()),
        "welcome" => {
            Outcome::Ok(build_post_setup_welcome_message(&need(input.get("language"))).into())
        }
        "transition" => transition(input),
        "bootstrap" => Outcome::Ok(bootstrap_value(&build_post_setup_bootstrap(&env_of(
            input.get("config"),
        )))),
        "catalog" => catalog(input),
        "describe" => Outcome::Ok(descriptor(&need(input.get("key")))),
        "static" => static_dirs(input),
        "reload" => reload(input),
        "unity" => unity(input),
        "invocation" => {
            let command = match need(input.get("command")).as_str() {
                "git" => Installer::Git,
                _ => Installer::Npm,
            };
            let platform = match need(input.get("platform")).as_str() {
                "win32" => Platform::Win32,
                _ => Platform::Posix,
            };
            let found = installer_invocation(command, platform, &Env::new());
            let prompt = found.env.get("GIT_TERMINAL_PROMPT");
            Outcome::Ok(object([
                ("file", found.file.into()),
                ("shell", Value::Bool(found.shell)),
                ("timeout", Value::Number(found.timeout)),
                ("prompt", prompt.map_or(Value::Null, |p| p.as_str().into())),
            ]))
        }
        "checkout" => {
            let kind = match need(input.get("kind")).as_str() {
                "core" => FrameworkKind::Core,
                _ => FrameworkKind::Modules,
            };
            let given = input.get("checkout").unwrap();
            let source = if need(given.get("source")) == "configured-path" {
                StradaDepInstallSource::ConfiguredPath
            } else {
                StradaDepInstallSource::SiblingCheckout
            };
            let checkout = StradaFrameworkCheckout {
                path: need(given.get("path")),
                source,
                version: Value::Null,
                commit: text(given.get("commit")),
            };
            Outcome::Ok(object([
                ("line", describe_framework_checkout(kind, &checkout).into()),
                ("install", describe_framework_install(kind).into()),
            ]))
        }
        other => Outcome::error("unknown op", other),
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-config/W2-CFG2")
        .join(name)
}

#[test]
fn the_recorded_cases_replay_equal() {
    let cases = std::env::var_os("SB_CASES").map_or_else(|| fixture("cases.json"), PathBuf::from);
    #[cfg(unix)]
    assert_replay(&cases, run);
    // On Windows each case is the one `cases.windows.json` recorded there, where it differs.
    #[cfg(not(unix))]
    {
        let cases = sb_replay::load_here(&cases).unwrap();
        // The recorder's `<ComSpec>`: this machine's spelling of the command processor.
        let shell = std::env::var("ComSpec").expect("ComSpec");
        let shell = shell.replace('\\', r"\\");
        let report = sb_replay::replay(&cases, |case| match run(case) {
            // Only a value that names it: a trip through JSON drops its undefined members.
            Outcome::Ok(value) => match sb_js::json::stringify(&value) {
                Ok(text) if text.contains(&shell) => {
                    let text = text.replace(&shell, "<ComSpec>");
                    Outcome::Ok(sb_js::json::parse(&text).expect("json"))
                }
                _ => Outcome::Ok(value),
            },
            other => other,
        });
        assert!(report.total > 0 && report.failed == 0, "{report}");
    }
}

/// Package folders spelled with capitals: a file system that folds case answers otherwise.
#[cfg(target_os = "linux")]
#[test]
fn the_trees_with_capitals_replay_equal() {
    // Held apart by the fixture: its worlds read nothing of the process.
    assert_replay(&fixture("case_sensitive.json"), run);
}
