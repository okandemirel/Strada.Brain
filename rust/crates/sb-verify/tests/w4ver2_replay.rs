//! Cases recorded from the original (`fixtures/sb-verify/W4-VER2/record.ts`): `cases.json`, and
//! `heldout.json` of another seed, recorded after the port matched. `review.json` holds a second
//! recorder's cases: links, unreadable files, the census clock, a tool call during `prepare`,
//! injected collaborators, the order of reads, the age of a published build, and the calls the
//! original's suites make. `SB_HELD_OUT` names one more.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::supervisor::supervisor_types::{
    ReviewSeverity, ReviewSource, VerificationStatus, WorkerReviewFinding, WorkerRunResult,
    WorkerRunStatus, WorkerVerificationResult,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_replay::{Case, Outcome, TempDir, object, to_number};
use sb_verify::agents::autonomy::constants::*;
use sb_verify::agents::autonomy::executed_tools::*;
use sb_verify::agents::autonomy::node_tool_offer::select_node_tools;
use sb_verify::agents::autonomy::run_design_doc::RunDesignDoc;
use sb_verify::agents::autonomy::self_verification::*;
use sb_verify::agents::autonomy::strada_conformance::*;
use sb_verify::agents::autonomy::verifier_pipeline_project_checks::*;
use sb_verify::agents::not_delivered_report::not_delivered_report;

static NULL: Value = Value::Null;

fn s(v: &str) -> Value {
    Value::from(v)
}
fn n(v: usize) -> Value {
    Value::from(v as f64)
}
fn b(v: bool) -> Value {
    Value::from(v)
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn arr<T>(items: &[T], each: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(each).collect())
}
fn strings(items: &[String]) -> Value {
    arr(items, |i| s(i))
}
fn opt_bool(v: Option<bool>) -> Value {
    v.map_or(Value::Null, b)
}
/// `null`, and the recorder's `undefined`, are nothing.
fn given(v: &Value) -> Option<&Value> {
    let undefined = v.get("$js").is_some();
    (!matches!(v, Value::Null) && !undefined).then_some(v)
}
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn texts(v: &Value) -> Vec<String> {
    list(v).iter().map(text).collect()
}
fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}
/// An object without the members the recorder wrote as `undefined`.
fn object_of(v: &Value) -> Object {
    let Some(o) = v.as_object() else {
        return Object::default();
    };
    o.iter()
        .filter(|(_, v)| v.get("$js").is_none())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}
fn maybe_object(v: &Value) -> Option<Object> {
    given(v).map(object_of)
}

fn tool_result(content: &Value, is_error: Option<bool>, metadata: Option<Object>) -> ToolResult {
    ToolResult {
        tool_call_id: "t".into(),
        content: content.as_str().cloned().unwrap_or_default(),
        is_error,
        metadata,
    }
}

fn outcome(o: &BatchOutcome) -> Value {
    object([
        ("tool", s(&o.tool)),
        ("success", b(o.success)),
        ("output", js(&o.output)),
    ])
}

fn call(c: &ExecutedToolCall) -> Value {
    object([
        ("toolName", s(&c.tool_name)),
        ("input", Value::Object(c.input.clone())),
        ("isError", b(c.is_error)),
        ("output", js(&c.output)),
    ])
}

fn worker(v: &Value) -> WorkerRunResult {
    let status = |v: &Value| match text(v).as_str() {
        "completed" => WorkerRunStatus::Completed,
        "failed" => WorkerRunStatus::Failed,
        _ => WorkerRunStatus::Blocked,
    };
    WorkerRunResult {
        status: status(field(v, "status")),
        final_summary: JsString::from("s"),
        visible_response: JsString::from("v"),
        provider: "p".to_owned(),
        model: None,
        catalog_version: "c".to_owned(),
        assignment_version: 1.0,
        workspace_id: None,
        touched_files: texts(field(v, "touchedFiles")),
        tool_trace: Vec::new(),
        verification_results: list(field(v, "verificationResults"))
            .iter()
            .map(|r| WorkerVerificationResult {
                name: "n".to_owned(),
                status: if text(field(r, "status")) == "issues" {
                    VerificationStatus::Issues
                } else {
                    VerificationStatus::Clean
                },
                summary: JsString::from("s"),
            })
            .collect(),
        review_findings: list(field(v, "reviewFindings"))
            .iter()
            .map(|r| WorkerReviewFinding {
                source: ReviewSource::Simplify,
                severity: if text(field(r, "severity")) == "error" {
                    ReviewSeverity::Error
                } else {
                    ReviewSeverity::Info
                },
                message: JsString::from("m"),
            })
            .collect(),
        artifacts: Vec::new(),
        reason: None,
    }
}

fn global() -> Value {
    let g = get_latest_global_build_state(None);
    object([
        ("pendingFiles", strings(&g.pending_files)),
        ("hasCompilableChanges", b(g.has_compilable_changes)),
        ("lastBuildOk", opt_bool(g.last_build_ok)),
    ])
}

fn verify(steps: &[Value]) -> Result<Value, sb_js::JsError> {
    let mut verifier = SelfVerification::new();
    let mut out = Vec::new();
    for step in steps {
        let step = list(step);
        match text(&step[0]).as_str() {
            "track" => {
                let result = tool_result(&step[3], step[4].as_bool(), maybe_object(&step[5]));
                verifier.track(&text(&step[1]), &object_of(&step[2]), &result)?;
                out.push(Value::Array(vec![
                    b(verifier.needs_verification()),
                    n(verifier.get_clean_verdict_count() as usize),
                    b(verifier.has_unresolved_unity_errors()),
                    b(verifier.build_gate_exhausted()),
                ]));
            }
            "ingest" => verifier.ingest_worker_result(&worker(&step[1])),
            "prompt" => out.push(js(&verifier.get_prompt()?)),
            "state" => {
                let state = verifier.get_state();
                out.push(object([
                    ("pendingFiles", strings(&state.pending_files)),
                    ("touchedFiles", strings(&state.touched_files)),
                    ("hasCompilableChanges", b(state.has_compilable_changes)),
                    ("lastBuildOk", opt_bool(state.last_build_ok)),
                    (
                        "lastVerificationAt",
                        b(state.last_verification_at.is_some()),
                    ),
                    ("unityConsoleErrors", arr(&state.unity_console_errors, js)),
                    (
                        "unityErrorResolutionAttempts",
                        n(state.unity_error_resolution_attempts as usize),
                    ),
                    ("buildGateExhausted", b(state.build_gate_exhausted)),
                ]));
            }
            _ => out.push(global()),
        }
    }
    verifier.dispose();
    Ok(Value::Array(out))
}

fn board() -> Result<Value, sb_js::JsError> {
    let mut many: Vec<SelfVerification> = (0..70).map(|_| SelfVerification::new()).collect();
    for (i, verifier) in many.iter_mut().enumerate() {
        let mut input = Object::default();
        input.insert("path", s(&format!("F{i}.cs")));
        verifier.track(
            "file_write",
            &input,
            &tool_result(&s("ok"), Some(false), None),
        )?;
    }
    for (i, verifier) in many.iter_mut().enumerate() {
        let content = if i % 33 == 5 {
            "build failed"
        } else {
            "Build succeeded"
        };
        verifier.track(
            "dotnet_build",
            &Object::default(),
            &tool_result(&s(content), Some(false), None),
        )?;
    }
    let mut seen = vec![global()];
    for verifier in &many {
        verifier.dispose();
        seen.push(global());
    }
    Ok(Value::Array(seen))
}

/// Three verifiers that build, wait and leave, and the shared state after each step.
async fn aging(steps: Vec<Value>) -> Result<Value, sb_js::JsError> {
    let mut verifiers = [(); 3].map(|()| SelfVerification::new());
    let mut seen = Vec::new();
    for step in &steps {
        let (op, amount) = (text(&list(step)[0]), to_number(&list(step)[1]));
        let ran = |content: &str| tool_result(&s(content), Some(false), None);
        match op.as_str() {
            "wait" => sb_rt::sleep(amount).await,
            "dispose" => verifiers[amount as usize].dispose(),
            _ => {
                let verifier = &mut verifiers[amount as usize];
                let mut input = Object::default();
                input.insert("path", s(&format!("F{amount}.cs")));
                verifier.track("file_write", &input, &ran("ok"))?;
                let red = op == "red";
                let build = ran(if red {
                    "build failed"
                } else {
                    "Build succeeded"
                });
                verifier.track("dotnet_build", &Object::default(), &build)?;
            }
        }
        seen.push(global());
    }
    verifiers.iter().for_each(SelfVerification::dispose);
    Ok(Value::Array(seen))
}

/// Makes a file, folder or link; a path that is already something else stays.
fn build(dir: &str, kind: &str, path: &str, content: &str) {
    let full = format!("{dir}/{path}");
    if let Some(parent) = Path::new(&full).parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let _ = match kind {
        "dir" => std::fs::create_dir_all(&full),
        "bytes" => std::fs::write(&full, from_hex(content)),
        "link" => sb_log::node_fs::symlink(content, &full),
        _ => std::fs::write(&full, content),
    };
}

fn from_hex(digits: &str) -> Vec<u8> {
    let pairs = digits.as_bytes().chunks(2);
    pairs
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

fn set_age(path: &str, born: f64, age: f64) {
    // Windows sets a time only through a handle that may write.
    let mut options = std::fs::File::options();
    options.read(true).write(cfg!(windows));
    // Windows opens a folder only with `FILE_FLAG_BACKUP_SEMANTICS`, and takes its time through
    // a handle that may write its attributes (`FILE_WRITE_ATTRIBUTES`).
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0200_0000);
        if Path::new(path).is_dir() {
            options.access_mode(0x0100);
        }
    }
    let open = options.open(path);
    if let Ok(file) = open {
        let at = UNIX_EPOCH + Duration::from_millis((born + age) as u64);
        let _ = file.set_modified(at);
    }
}

/// `dir` as it stands inside a JSON string: a Windows path has its `\\` doubled there.
fn in_json(dir: &str) -> String {
    let quoted = json::stringify(&Value::from(dir)).unwrap();
    let inner = quoted.strip_prefix('"').and_then(|q| q.strip_suffix('"'));
    inner.unwrap().to_owned()
}

fn masked(value: &Value, dir: &str) -> Value {
    let text = json::stringify(value).unwrap();
    // A module root is named with `/` whatever the system, as `moduleRootFor` writes it.
    let text = text
        .replace(&in_json(dir), "$T")
        .replace(&dir.replace('\\', "/"), "$T");
    let shown = json::parse(&text).unwrap();
    if cfg!(windows) {
        slashed(&shown)
    } else {
        shown
    }
}

/// The paths under the folder with `/`, as recorded: the original's `path.join` gives `\\` on
/// Windows.
fn slashed(value: &Value) -> Value {
    match value {
        Value::String(x) if x.to_string_lossy().contains("$T") => {
            Value::from(x.to_string_lossy().replace('\\', "/"))
        }
        Value::Array(items) => Value::Array(items.iter().map(slashed).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), slashed(v))).collect()),
        other => other.clone(),
    }
}

fn unmasked(value: &Value, dir: &str) -> Object {
    let text = json::stringify(&Value::Object(object_of(value))).unwrap();
    object_of(&json::parse(&text.replace("$T", &in_json(dir))).unwrap())
}

fn real_temp() -> (TempDir, String) {
    let temp = TempDir::new().unwrap();
    let real = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let real = real.to_string_lossy().into_owned();
    (temp, real)
}

fn checks(input: &[Value]) -> Value {
    let (_temp, dir) = real_temp();
    for entry in list(&input[0]) {
        let entry = list(entry);
        let content = entry.get(2).and_then(Value::as_str);
        let content = content.map_or_else(String::new, JsString::to_string_lossy);
        build(&dir, &text(&entry[0]), &text(&entry[1]), &content);
    }
    let limits = given(&input[1]).map(|l| ScanLimits {
        entries: to_number(field(l, "entries")) as usize,
        depth: to_number(field(l, "depth")) as usize,
    });
    measure_project_checks(&dir, limits, None, &texts(&input[2]))
        .map_or(Value::Null, |record| masked(&record.to_value(), &dir))
}

fn deps(v: &Value) -> Option<StradaDepsStatus> {
    let v = given(v)?;
    Some(StradaDepsStatus {
        core_installed: flag(field(v, "coreInstalled")),
        core_path: field(v, "corePath").as_str().cloned(),
        modules_installed: flag(field(v, "modulesInstalled")),
        modules_path: field(v, "modulesPath").as_str().cloned(),
        mcp_installed: flag(field(v, "mcpInstalled")),
        mcp_path: field(v, "mcpPath").as_str().map(JsString::to_string_lossy),
        ..StradaDepsStatus::default()
    })
}

/// The run's own record of what the injected collaborators were asked.
type Asked = Rc<RefCell<Vec<Value>>>;

/// A listing that answers what the case names, and notes the call.
fn listing(injected: &Value, name: &'static str, dir: &str, asked: &Asked) -> Option<Listing> {
    let answer = texts(given(field(injected, name))?);
    let (dir, asked) = (dir.to_owned(), asked.clone());
    Some(Rc::new(move |of| {
        let call = Value::Array(vec![s(name), masked(&s(of), &dir)]);
        asked.borrow_mut().push(call);
        answer.clone()
    }))
}

fn sizes(injected: &Value, dir: &str, asked: &Asked) -> Option<SourceSizes> {
    let name = "readSourceSizes";
    let answer: Vec<SourceSize> = list(given(field(injected, name))?)
        .iter()
        .map(|size| SourceSize {
            path: text(field(size, "path")),
            lines: to_number(field(size, "lines")) as usize,
        })
        .collect();
    let (dir, asked) = (dir.to_owned(), asked.clone());
    Some(Rc::new(move |of| {
        let call = Value::Array(vec![s(name), masked(&s(of), &dir)]);
        asked.borrow_mut().push(call);
        answer.clone()
    }))
}

fn track(guard: &StradaConformanceGuard, step: &[Value], dir: &str) -> Result<(), Error> {
    guard.track_tool_call(
        &text(&step[1]),
        &unmasked(&step[2], dir),
        flag(&step[3]),
        step[4].as_str().unwrap(),
        given(&step[5]).map(|m| unmasked(m, dir)).as_ref(),
    )
}

fn error_of(error: &Error) -> Value {
    object([("threw", s(&error.to_string()))])
}

async fn guard_world(input: Vec<Value>) -> Value {
    let (_temp, dir) = real_temp();
    let born = sb_rt::date_now();
    let options = &input[1];
    let design_doc = given(field(options, "designDoc")).map(|doc| RunDesignDoc {
        text: field(doc, "text").as_str().map(JsString::to_string_lossy),
        path: field(doc, "path").as_str().map(JsString::to_string_lossy),
    });
    let out: Asked = Rc::default();
    let injected = field(options, "injected");
    let guard = Rc::new(StradaConformanceGuard::new(
        deps(&input[0]),
        ConformanceGuardOptions {
            enabled: field(options, "enabled").as_bool(),
            framework_paths_only: field(options, "frameworkPathsOnly").as_bool(),
            // `true`, or what follows the world's folder.
            project_path: match field(options, "projectPath") {
                Value::String(rest) => Some(format!("{dir}{}", rest.to_string_lossy())),
                given => flag(given).then(|| dir.clone()),
            },
            design_doc,
            list_dir: listing(injected, "listDir", &dir, &out),
            list_asmdefs: listing(injected, "listAsmdefs", &dir, &out),
            read_source_sizes: sizes(injected, &dir, &out),
            read_test_sources: listing(injected, "readTestSources", &dir, &out),
        },
    ));
    let mut last: Option<String> = None;
    let mut reading = false;
    for step in list(&input[2]) {
        let step = list(step);
        let result: Result<(), Error> = match text(&step[0]).as_str() {
            "write" => {
                let path = text(&step[1]);
                build(&dir, "file", &path, &text(&step[2]));
                let age = step.get(3).map_or(0.0, to_number);
                set_age(&format!("{dir}/{path}"), born, age);
                Ok(())
            }
            "age" => {
                set_age(
                    &format!("{dir}/{}", text(&step[1])),
                    born,
                    to_number(&step[2]),
                );
                Ok(())
            }
            kind @ ("link" | "dir" | "bytes") => {
                let content = step.get(2).map(text).unwrap_or_default();
                build(&dir, kind, &text(&step[1]), &content);
                Ok(())
            }
            "many" => {
                for i in 0..to_number(&step[2]) as usize {
                    let path = text(&step[1]).replacen('%', &i.to_string(), 1);
                    build(&dir, "file", &path, &text(&step[3]));
                    if let Some(age) = step.get(4) {
                        set_age(&format!("{dir}/{path}"), born, to_number(age));
                    }
                }
                Ok(())
            }
            "rm" => {
                let path = format!("{dir}/{}", text(&step[1]));
                let _ = std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir_all(&path));
                Ok(())
            }
            "clock" => {
                sb_rt::sleep(to_number(&step[1])).await;
                Ok(())
            }
            // The files read since the last such step.
            "reads" => {
                if reading {
                    out.borrow_mut()
                        .push(masked(&strings(&recorded_reads()), &dir));
                }
                reading = true;
                record_reads();
                Ok(())
            }
            "track" => track(&guard, step, &dir),
            // A tool call that comes in while `prepare` reads.
            "race" => {
                let preparing = sb_rt::start({
                    let guard = guard.clone();
                    async move { guard.prepare().await.map_err(|e| e.to_string()) }
                });
                let tracked = track(&guard, list(&step[1]), &dir);
                let prepared = preparing.await.map_err(Error::Fs);
                tracked.and(prepared)
            }
            "prompt" => guard.get_prompt().map(|prompt| {
                let value = prompt
                    .as_deref()
                    .map_or(Value::Null, |p| masked(&s(p), &dir));
                if prompt.is_some() && prompt == last {
                    out.borrow_mut().push(s("="));
                } else {
                    out.borrow_mut().push(value);
                }
                last = prompt;
            }),
            "unmet" => guard
                .unmet_delivery_conditions()
                .map(|unmet| out.borrow_mut().push(masked(&strings(&unmet), &dir))),
            "review" => {
                out.borrow_mut().push(b(guard.needs_conformance_review()));
                Ok(())
            }
            "report" => not_delivered_report(&guard, step[1].as_str().unwrap()).map(|report| {
                let value = report.map_or(Value::Null, |r| {
                    object([("reason", s(&r.reason)), ("text", js(&r.text))])
                });
                out.borrow_mut().push(masked(&value, &dir));
            }),
            "prepare" => sb_rt::start({
                let guard = guard.clone();
                async move { guard.prepare().await.map_err(|e| e.to_string()) }
            })
            .await
            .map_err(Error::Fs),
            _ => count_scene_renderers_impl(&dir).map(|census| {
                out.borrow_mut().push(object([
                    ("scenes", n(census.scenes)),
                    ("gameObjects", n(census.game_objects)),
                    ("renderers", n(census.renderers)),
                ]));
            }),
        };
        if let Err(error) = result {
            out.borrow_mut().push(masked(&error_of(&error), &dir));
        }
    }
    Value::Array(out.take())
}

fn answer(op: &str, input: &[Value]) -> Result<Value, sb_js::JsError> {
    Ok(match op {
        "shell" => s(shell_verification(&text(&input[0]))?.as_str()),
        "conclusive2" => b(verification_is_conclusive(
            &text(&input[0]),
            ConclusiveOptions {
                shell: flag(&input[1]),
                needs_verdict: flag(&input[2]),
            },
        )?),
        "outputVerdict" => {
            s(
                verifier_output_verdict(&text(&input[0]), flag(&input[1]), &text(&input[2]))?
                    .as_str(),
            )
        }
        "reports" => {
            let tool_input = maybe_object(&input[1]);
            let result = given(&input[2]);
            let metadata = result.and_then(|r| maybe_object(field(r, "metadata")));
            let result = result.map(|r| VerdictResult {
                is_error: field(r, "isError").as_bool(),
                content: given(field(r, "content")),
                metadata: metadata.as_ref(),
            });
            b(tool_reports_verdict(
                &text(&input[0]),
                tool_input.as_ref(),
                result,
            )?)
        }
        "testFile" => {
            let path = text(&input[0]);
            Value::Array(vec![
                b(looks_like_test_file(&path)?),
                b(is_test_source_path(&path)),
                inert_kind(&path).map_or(Value::Null, |k| s(&k)),
            ])
        }
        "paths" => strings(&extract_file_paths(&object_of(&input[0]))?),
        "generated" => strings(&generator_written_files(
            &text(&input[0]),
            flag(&input[1]),
            maybe_object(&input[2]).as_ref(),
        )?),
        "stall" => {
            let name = text(&input[0]);
            Value::Array(vec![
                b(is_verification_tool_name(&name)),
                b(runs_verification_check(&name)),
                s(stall_class_of(&name, input[1].as_bool()).as_str()),
            ])
        }
        "writeTool" => b(looks_like_write_tool(&text(&input[0]), given(&input[1]))),
        "batchResults" => parse_batch_results(input[0].as_str().unwrap())
            .map_or(Value::Null, |r| arr(&r, outcome)),
        "expand" => {
            let result = tool_result(&input[2], input[3].as_bool(), maybe_object(&input[4]));
            arr(
                &expand_executed_tool_calls(&text(&input[0]), &object_of(&input[1]), &result),
                call,
            )
        }
        "offer" => {
            let offered = texts(&input[1]);
            let offer = select_node_tools(&text(&input[0]), &offered, |t| t.as_str());
            object([
                ("offered", arr(&offer.offered, |t| object([("name", s(t))]))),
                ("named", strings(&offer.named)),
                ("withheld", n(offer.withheld)),
                ("narrowed", b(offer.narrowed)),
            ])
        }
        "verify" => verify(list(&input[0]))?,
        "board" => board()?,
        "checks" => checks(input),
        "notEntered" => s(not_entered_as(&text(&input[0]))),
        "guard" => {
            let input = input.to_vec();
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                guard_world(input).await
            })
            .unwrap()
        }
        other => panic!("unknown op {other}"),
    })
}

fn run(case: &Case) -> Outcome {
    // The recording's clock stands still for the verifiers: equal publication times.
    let answered = if case.op == "aging" {
        let steps = list(&list(&case.input)[0]).to_vec();
        sb_rt::run(async move {
            sb_rt::use_virtual_time();
            aging(steps).await
        })
        .unwrap()
    } else if matches!(case.op.as_str(), "verify" | "board") {
        let (op, input) = (case.op.clone(), list(&case.input).to_vec());
        sb_rt::run(async move {
            sb_rt::use_virtual_time();
            answer(&op, &input)
        })
        .unwrap()
    } else {
        answer(&case.op, list(&case.input))
    };
    match answered {
        Ok(v) => Outcome::Ok(v),
        Err(e) => e.into(),
    }
}

/// `g-414` walks into a link to the folder above until the system refuses the path. Linux follows
/// 40 links in one path, where the recording's walk ends; this system is asked for its number, and
/// the three files of the deepest round are recorded again for each link past 40.
fn as_deep_as_this_system_goes(case: &mut Case) {
    const ROUND: &str = "Magnet.png/Art/";
    let Outcome::Ok(Value::Array(recorded)) = &case.expect else {
        return;
    };
    let followed = links_followed();
    let mut steps = recorded.to_vec();
    let mut reads = list(&steps[0]).to_vec();
    let deepest: Vec<String> = reads
        .iter()
        .filter_map(Value::as_str)
        .map(|path| path.to_string_lossy())
        .filter(|path| path.matches("Magnet.png").count() == 40)
        .collect();
    assert_eq!(deepest.len(), 3, "{deepest:?}");
    let mut at = 1 + reads
        .iter()
        .rposition(|path| {
            path.as_str()
                .is_some_and(|p| p.to_string_lossy() == deepest[2])
        })
        .unwrap();
    for depth in 41..=followed {
        for path in &deepest {
            let deeper = path.replacen(ROUND, &ROUND.repeat(depth - 39), 1);
            reads.insert(at, Value::from(deeper.as_str()));
            at += 1;
        }
    }
    steps[0] = Value::from(reads);
    case.expect = Outcome::Ok(Value::from(steps));
}

/// How many links to folders this system follows in one path.
fn links_followed() -> usize {
    let dir = sb_replay::TempDir::new().unwrap();
    std::fs::create_dir(dir.join("a")).unwrap();
    // Wine makes no link: none is followed, and the case stays as recorded.
    let _ = sb_log::node_fs::symlink("..", &dir.join("a/up"));
    let mut path = dir.join("a");
    (0..200)
        .take_while(|_| {
            path.push_str("/up/a");
            std::fs::metadata(&path).is_ok()
        })
        .count()
}

/// On Windows a recorded path's own `\` (one a step gave as it is) is read as the answer is,
/// which [`slashed`] wrote with `/`.
fn assert_recorded(path: &Path) {
    if !cfg!(windows) {
        sb_replay::assert_replay(path, run);
        return;
    }
    let mut cases = sb_replay::load_here(path).unwrap();
    assert!(!cases.is_empty(), "{}: no cases", path.display());
    for case in &mut cases {
        if let Outcome::Ok(recorded) = &mut case.expect {
            *recorded = slashed(recorded);
        }
        if case.name == "g-414" {
            as_deep_as_this_system_goes(case);
        }
    }
    let report = sb_replay::replay(&cases, run);
    if report.failed > 0 {
        // The report shows the first difference; every case that differs is named.
        let differ: Vec<&str> = cases
            .iter()
            .filter(|c| sb_replay::replay(std::slice::from_ref(*c), run).failed > 0)
            .map(|c| c.name.as_str())
            .collect();
        panic!("{}: {report}\ndiffer: {differ:?}", path.display());
    }
}

#[test]
fn recorded_cases_replay() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-verify/W4-VER2");
    assert_recorded(&fixtures.join("cases.json"));
    let held_out = fixtures.join("heldout.json");
    if sb_replay::exists(&held_out) {
        assert_recorded(&held_out);
    }
    assert_recorded(&fixtures.join("review.json"));
    if let Ok(more) = std::env::var("SB_HELD_OUT") {
        assert_recorded(Path::new(&more));
    }
}
