//! The recorded settles of the whole manager
//! (`fixtures/sb-campaign/W9-CAM3/record-settle.ts`): nothing is stood in for but what lives
//! outside it.

use super::*;

use crate::campaign::campaign_manager::delivery::set_run_ids;
use crate::campaign::campaign_manager::manager::RunAnswer;
use crate::campaign::campaign_manager::scope_service::CompileVerdict;
use sb_acceptance::campaign::types::PlayerBuildEvidence;

fn flag(options: &Value, key: &str) -> bool {
    get(options, key).and_then(Value::as_bool) == Some(true)
}

/// The compiler, builder, suite runner and player the recorder has.
pub(super) fn fakes(options: &mut CampaignManagerOptions, world: &Rc<World>, asked: &Value) {
    let project = options.project_root.clone();
    if flag(asked, "compile") {
        let world = world.clone();
        options.verify_compile = Some(Rc::new(move |_root, run_id| {
            let world = world.clone();
            Box::pin(async move {
                world.log(["compile".into(), or_null(run_id)]);
                let said = world.scripted("compile");
                let flag = |key: &str, unset: bool| {
                    said.as_ref()
                        .and_then(|s| get(s, key))
                        .and_then(Value::as_bool)
                        .unwrap_or(unset)
                };
                Ok(CompileVerdict {
                    ok: flag("ok", true),
                    receipt: said.as_ref().and_then(|s| text(s, "receipt")),
                    ran: flag("ran", true),
                    errors: said
                        .as_ref()
                        .and_then(|s| get(s, "errors"))
                        .and_then(Value::as_number),
                    detail: said.as_ref().and_then(|s| text(s, "detail")),
                    refused: None,
                })
            })
        }));
    }
    if flag(asked, "builder") {
        let (world, project) = (world.clone(), project.clone());
        options.build_player = Some(Rc::new(move |_root, target, run_id| {
            let (world, project) = (world.clone(), project.clone());
            Box::pin(async move {
                let asked_for = target.clone().unwrap_or_else(|| "none".to_owned());
                world.log(["build".into(), or_null(target), or_null(run_id)]);
                let said = world.scripted("build").map(|said| {
                    let own = get(&said, "byTarget").and_then(|all| get(all, &asked_for));
                    own.cloned().unwrap_or(said)
                });
                let Some(said) = said else {
                    return Ok(PlayerBuildEvidence {
                        ran: false,
                        detail: Some("no module".into()),
                        ..PlayerBuildEvidence::default()
                    });
                };
                if let Some(thrown) = get(&said, "throws") {
                    return Err(AppError::new(string(thrown)));
                }
                let artifact = plain(&said, "artifactPath").map(|rel| {
                    let path = std::path::Path::new(&project).join(rel);
                    write_at(&path, "player bytes");
                    JsString::from(path.to_string_lossy().as_ref())
                });
                Ok(PlayerBuildEvidence {
                    ran: get(&said, "ran").and_then(Value::as_bool).unwrap_or(false),
                    ok: get(&said, "ok").and_then(Value::as_bool),
                    target: text(&said, "target"),
                    artifact_path: artifact,
                    size_bytes: get(&said, "sizeBytes").and_then(Value::as_number),
                    reasons: get(&said, "reasons").map(|_| list(&said, "reasons")),
                    detail: text(&said, "detail"),
                    ..PlayerBuildEvidence::default()
                })
            })
        }));
    }
    if flag(asked, "playmode") {
        let (world, project) = (world.clone(), project.clone());
        options.run_playmode_suite = Some(Rc::new(move |_root, run_id| {
            let (world, project) = (world.clone(), project.clone());
            Box::pin(async move {
                world.log(["playmode".into(), run_id.as_str().into()]);
                let said = world.scripted("playmode").unwrap_or(Value::Null);
                if let Some(thrown) = get(&said, "throws") {
                    return Err(AppError::new(string(thrown)));
                }
                if let Some(Value::Object(record)) = get(&said, "record") {
                    let mut record = record.clone();
                    record.insert("runId", Value::from(run_id.as_str()));
                    let body = sb_js::json::stringify(&Value::Object(record)).unwrap();
                    let path =
                        std::path::Path::new(&project).join("Recordings/tests/playmode-last.json");
                    write_at(&path, &body);
                }
                Ok(text(&said, "detail").map(|detail| RunAnswer {
                    receipt: None,
                    detail: Some(detail),
                }))
            })
        }));
    }
    if flag(asked, "player") {
        let world = world.clone();
        options.run_player = Some(Rc::new(move |_root, artifact, _spec, dispatch| {
            let (world, project) = (world.clone(), project.clone());
            Box::pin(async move {
                let artifact = artifact.to_string_lossy();
                let name = artifact.rsplit('/').next().unwrap_or_default().to_owned();
                world.log([
                    "play".into(),
                    artifact.as_str().into(),
                    or_null(dispatch.map(|d| d.run_id)),
                ]);
                held_out::moved(&world, "play");
                let said = world.scripted("player").unwrap_or(Value::Null);
                let own = get(&said, "byArtifact").and_then(|all| get(all, &name));
                let said = own.cloned().unwrap_or(said);
                if let Some(thrown) = get(&said, "throws") {
                    return Err(AppError::new(string(thrown)).into());
                }
                if let Some(verdict) = get(&said, "verdict") {
                    let body = sb_js::json::stringify(verdict).unwrap();
                    let path = std::path::Path::new(&project)
                        .join("Recordings/player-playthrough/playthrough-verdict.json");
                    write_at(&path, &body);
                }
                Ok(None)
            })
        }));
    }
}

pub(super) fn run(case: &Case) -> Outcome {
    let scenario = case.input.clone();
    let mut runs = 0;
    set_run_ids(Some(Box::new(move || {
        runs += 1;
        format!("run-{runs}")
    })));
    // A write refused inside an event listener is a rejection nobody awaits: the kill, which
    // the recorder swallows too.
    let hooks = sb_rt::Hooks {
        rejection: Box::new(|_, _| {}),
        ..sb_rt::Hooks::default()
    };
    crate::campaign::campaign_manager::repo::GIT_ON_THE_SPOT.set(true);
    let out = sb_rt::run_with(hooks, play(scenario, true)).unwrap();
    crate::campaign::campaign_manager::repo::GIT_ON_THE_SPOT.set(false);
    set_run_ids(None);
    Outcome::Ok(out)
}

#[test]
fn every_way_a_task_ends_does_as_the_original() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM3/settle.json");
    assert_replay(&path, run);
}
