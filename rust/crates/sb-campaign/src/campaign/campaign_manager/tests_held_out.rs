//! What the held-out scenarios need beyond the settle ones
//! (`fixtures/sb-campaign/W9-CAM3/held-out-scenarios.json`): a repository, the coverage
//! planner's answers, a vision provider, a reviewer, attachments and a device installer.

use super::*;

use sb_acceptance::campaign::device_run::MobilePlatform;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_providers::agents::review::codex_second_opinion::SecondOpinion;

use crate::campaign::campaign_manager::manager::VisionProvider;
use sb_acceptance::campaign::device_run::{DeviceInstaller, InstallAnswer, SimulatorExport};
use sb_acceptance::campaign::types::PlayerBuildEvidence;

fn ladder(milestones: &[CoverageMilestone]) -> Value {
    let one = |m: &CoverageMilestone| {
        Value::Array(vec![
            m.title.clone().into(),
            or_null(m.evidence.status.clone()),
            or_null(m.coverage_gap.clone()),
            or_null(m.coverage_closed),
        ])
    };
    Value::Array(milestones.iter().map(one).collect())
}

fn texts(all: &[JsString]) -> Value {
    Value::Array(all.iter().cloned().map(Value::from).collect())
}

pub(super) fn resolve(
    world: &World,
    gdd_text: &JsString,
    requirements: &[JsString],
    milestones: &[CoverageMilestone],
    options: Option<&CoverageResolutionOptions>,
) -> Result<CoverageGaps, Error> {
    let said = world
        .scripted("resolve")
        .ok_or_else(|| Error::new("not scripted"))?;
    world.log([
        "resolve".into(),
        gdd_text.clone().into(),
        texts(requirements),
        ladder(milestones),
        or_null(options.and_then(|o| o.revision.clone())),
    ]);
    if let Some(thrown) = get(&said, "throws") {
        return Err(Error::new(string(thrown)));
    }
    let closed = plain(&said, "all").as_deref() == Some("closed");
    let all = requirements.to_vec();
    let (closed, open) = if closed {
        (all, Vec::new())
    } else {
        (Vec::new(), all)
    };
    Ok(CoverageGaps {
        closed,
        open,
        unasked: Vec::new(),
    })
}

/// One answer for every audit, or a list of answers of which the last one stays.
pub(super) fn audit(
    world: &World,
    gdd_text: &JsString,
    milestones: &[CoverageMilestone],
    options: &CoverageIdentityOptions,
) -> Result<Vec<JsString>, Error> {
    let said = world
        .scripted("audit")
        .ok_or_else(|| Error::new("not scripted"))?;
    world.log([
        "audit".into(),
        gdd_text.clone().into(),
        ladder(milestones),
        or_null(options.gdd_sha256.clone()),
        or_null(options.gdd_revision),
        or_null(options.tree_revision.clone()),
    ]);
    moved(world, "audit");
    let answer = match said.as_array() {
        Some(all) if all.first().is_some_and(|first| first.as_array().is_some()) => {
            if all.len() > 1 {
                let rest = Value::Array(all[1..].to_vec());
                world.script.borrow_mut().insert("audit", rest);
            }
            all[0].clone()
        }
        _ => said.clone(),
    };
    if let Some(thrown) = get(&answer, "throws") {
        return Err(Error::new(string(thrown)));
    }
    let all = answer.as_array().unwrap_or_default();
    Ok(all.iter().filter_map(|v| v.as_str().cloned()).collect())
}

/// "commitOn": a call during which the project moves on.
pub(super) fn moved(world: &World, call: &str) {
    if world
        .scripted("commitOn")
        .is_some_and(|on| string(&on) == call)
    {
        let args = ["commit", "--allow-empty", "-qm", "moved"].map(str::to_owned);
        git(world, &world.project.borrow(), &args);
    }
}

pub(super) fn git(world: &World, project: &str, args: &[String]) {
    let at = format!("{} +0000", (sb_rt::date_now() / 1000.0).floor());
    let run = |args: &[&str]| {
        let identity = [
            "user.name=t",
            "user.email=t@example.test",
            "commit.gpgsign=false",
            "init.defaultBranch=main",
        ];
        let out = std::process::Command::new("git")
            .args(identity.iter().flat_map(|setting| ["-c", *setting]))
            .args(args)
            .current_dir(project)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_DATE", &at)
            .env("GIT_COMMITTER_DATE", &at)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&args);
    if args.contains(&"commit") {
        let head = run(&["rev-parse", "HEAD"]);
        world.revisions.borrow_mut().push(head);
    }
}

/// A project outside git is named by a hash over its files' times: numbered as they appear.
fn trees_masked(world: &World, s: &str) -> String {
    let mut parts = s.split("fp:");
    let mut out = parts.next().unwrap_or_default().to_owned();
    let hash = |part: &str, digits: usize| -> Option<(String, String)> {
        let (hash, rest) = part.split_at_checked(digits)?;
        hash.bytes()
            .all(|b| b.is_ascii_hexdigit())
            .then(|| (hash.to_owned(), rest.to_owned()))
    };
    for part in parts {
        if let Some((hash, rest)) = hash(part, 64) {
            let mut trees = world.trees.borrow_mut();
            let known = trees.iter().position(|t| *t == hash);
            let at = known.unwrap_or_else(|| {
                trees.push(hash);
                trees.len() - 1
            });
            out.push_str(&format!("<tree {}>{rest}", at + 1));
        } else if let Some((_, rest)) = hash(part, 5) {
            // A report shows the first five characters.
            out.push_str(&format!("<tree>{rest}"));
        } else {
            out.push_str(&format!("fp:{part}"));
        }
    }
    out
}

/// The names of the scenario's commits, which carry this run's clock, as their places in it.
pub(super) fn revisions_masked(world: &World, value: Value) -> Value {
    let revisions = world.revisions.borrow();
    let text = |s: &str| {
        let mut out = trees_masked(world, s);
        for (i, sha) in revisions.iter().enumerate() {
            let n = i + 1;
            out = out.replace(sha, &format!("<revision {n}>"));
            for (digits, mask) in [(12, "rev "), (8, "re"), (7, "r")] {
                let short = sha.get(..digits).unwrap();
                out = out.replace(short, &format!("<{mask}{n}>"));
            }
        }
        out
    };
    fn walk(value: &Value, text: &dyn Fn(&str) -> String) -> Value {
        match value {
            Value::String(s) => text(&s.to_string_lossy()).into(),
            Value::Array(all) => Value::Array(all.iter().map(|v| walk(v, text)).collect()),
            Value::Object(all) => Value::Object(
                all.iter()
                    .map(|(k, v)| (k.to_string_lossy(), walk(v, text)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    walk(&value, &text)
}

struct Eye(Rc<World>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Eye {
    fn name(&self) -> String {
        "eye".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.0.log(["look".into()]);
        let said = self.0.scripted("vision").unwrap_or(Value::Null);
        if let Some(thrown) = get(&said, "throws") {
            return Err(AppError::new(string(thrown)));
        }
        Ok(ProviderResponse {
            text: text(&said, "text").unwrap_or_default(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

/// A device that answers as "install" says; `exports`: a simulator export can be asked for.
struct FakeDevice {
    world: Rc<World>,
    exports: bool,
}

impl DeviceInstaller for FakeDevice {
    fn names_a_device(&self) -> bool {
        false
    }

    fn install(
        &self,
        _: &str,
        artifact: &JsString,
        platform: MobilePlatform,
        run_id: &str,
    ) -> sb_rt::Task<Result<InstallAnswer, AppError>> {
        self.world.log([
            "install".into(),
            artifact.clone().into(),
            platform.as_str().into(),
            run_id.into(),
        ]);
        let said = self.world.scripted("install");
        let said = said.and_then(|all| get(&all, platform.as_str()).cloned());
        let answer = said
            .map(|said| InstallAnswer {
                content: text(&said, "content").unwrap_or_default(),
                note: text(&said, "note"),
                ..InstallAnswer::default()
            })
            .ok_or_else(|| AppError::new("no device answers"));
        sb_rt::start(async { answer })
    }

    fn simulator_export(&self, _: &str) -> Option<SimulatorExport> {
        if !self.exports {
            return None;
        }
        let said = self.world.scripted("simulator").unwrap();
        if let Some(why) = text(&said, "unavailable") {
            return Some(SimulatorExport::Unavailable(why));
        }
        let world = self.world.clone();
        Some(SimulatorExport::Build(Rc::new(move |run_id| {
            world.log(["simulator".into(), run_id.into()]);
            let said = said.clone();
            sb_rt::start(async move {
                match get(&said, "throws") {
                    Some(thrown) => Err(AppError::new(string(thrown))),
                    None => Ok(PlayerBuildEvidence {
                        ran: get(&said, "ran").and_then(Value::as_bool) == Some(true),
                        ok: get(&said, "ok").and_then(Value::as_bool),
                        artifact_path: text(&said, "artifactPath"),
                        detail: text(&said, "detail"),
                        ..PlayerBuildEvidence::default()
                    }),
                }
            })
        })))
    }
}

pub(super) fn fakes(
    options: &mut CampaignManagerOptions,
    world: &Rc<World>,
    asked: &Value,
    side: &Side,
) {
    let wants = |key: &str| get(asked, key).is_some();
    options.receipts_expected = get(asked, "receiptsExpected").and_then(Value::as_bool);
    if wants("vision") {
        options.vision_provider = Some(VisionProvider {
            provider: Rc::new(Eye(world.clone())),
            name: "eye".to_owned(),
        });
    }
    if wants("installer") {
        options.device_installer = Some(Rc::new(FakeDevice {
            world: world.clone(),
            exports: get(asked, "installer").is_some_and(|v| string(v) == "simulator"),
        }));
    }
    if wants("attach") {
        let world = world.clone();
        options.attach = Some(Rc::new(move |chat_id, file| {
            world.log([
                "attached".into(),
                chat_id.into(),
                file.r#type.as_str().into(),
                file.name.into(),
                or_null(file.url),
                or_null(file.mime_type),
                or_null(file.size),
            ]);
            Box::pin(async { Ok(()) })
        }));
    }
    if wants("reviewer") {
        let (world, side) = (world.clone(), side.clone());
        options.independent_reviewer = Some(Rc::new(move |_root, prompt| {
            let (world, side) = (world.clone(), side.clone());
            Box::pin(async move {
                world.log(["review".into(), prompt.into()]);
                let said = world.scripted("review").unwrap_or_else(|| {
                    object([
                        ("ok", true.into()),
                        ("model", "reader".into()),
                        ("text", "VERDICT: READY".into()),
                        ("ms", 5.0.into()),
                    ])
                });
                if let Some(thrown) = get(&said, "throws") {
                    return Err(AppError::new(string(thrown)));
                }
                if let Some(sql) = world.scripted("reviewSql") {
                    side.exec(&side.fill(&string(&sql)));
                }
                moved(&world, "review");
                Ok(SecondOpinion {
                    ok: get(&said, "ok").and_then(Value::as_bool) == Some(true),
                    model: plain(&said, "model").unwrap_or_default(),
                    text: text(&said, "text").unwrap_or_default(),
                    ms: get(&said, "ms").and_then(Value::as_number).unwrap_or(0.0),
                    error: text(&said, "error"),
                })
            })
        }));
    }
}

fn replayed(fixture: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign")
        .join(fixture);
    assert_replay(&path, |case| match settle::run(case) {
        Outcome::Ok(steps) => Outcome::Ok(changes_of(&steps)),
        other => other,
    });
}

#[test]
fn the_held_out_settles_do_as_the_original() {
    replayed("W9-CAM3/held-out.json");
}

/// Messages, documents, the gate, a person's commands and what follows a revival
/// (`fixtures/sb-campaign/W9-CAMT3/make-held-out.py`).
#[test]
fn the_held_out_conversations_do_as_the_original() {
    replayed("W9-CAMT3/held-out.json");
}

/// What a step stored, or "=" where it left the step before's.
fn changes_of(steps: &Value) -> Value {
    let steps = steps.as_array().unwrap();
    let changed = steps.iter().enumerate().map(|(at, step)| {
        let before = at.checked_sub(1).map(|at| &steps[at]);
        let Value::Object(step) = step else {
            return step.clone();
        };
        let mut out = step.clone();
        for key in ["rows", "packages"] {
            if before.is_some_and(|before| get(before, key) == step.get(key)) {
                out.insert(key, Value::from("="));
            }
        }
        Value::Object(out)
    });
    Value::Array(changed.collect())
}
