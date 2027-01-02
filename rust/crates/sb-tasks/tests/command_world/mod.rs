//! Plays one recorded scenario of the chat command handler on the port.

// Not every test file uses every part.
#![allow(dead_code)]

mod backends;
pub mod run;
pub mod services;
pub mod values;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_status::{CampaignStatusSnapshot, MilestoneStatusSnapshot};
use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_contracts::daemon::real_tree_guardian::{
    PlayVerdict, RealTreeGuardianSnapshot, TreeVerdict,
};
use sb_contracts::tasks::command_handler::{ChatCaller, ChatCommandGate};
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::CommandGate;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_tasks::tasks::command_handler::{
    CampaignStatusSource, ChatChannelAccess, ChatInstanceAuthority, ChatInstanceStanding,
    ChatStandingSource, CommandHandler, CommandHandlerDeps, CommandHandlerOptions,
    GuardianStatusSource, chat_channel_access_from_config, chat_instance_authority,
};
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_verify::agents::autonomy::built_as_specified::{
    ArtInventory, BuiltAsSpecifiedReport, SceneStructure,
};
use sb_verify::agents::write_judge::TrustKind;

use backends::*;
use services::*;
use values::*;

/// What happened, with the log lines written meanwhile in their places.
#[derive(Clone)]
pub struct Trace {
    events: Rc<RefCell<Vec<Value>>>,
    log: Rc<str>,
    seen: Rc<Cell<usize>>,
}

impl Trace {
    /// Everything recorded so far.
    pub fn events(&self) -> Vec<Value> {
        self.events.borrow().clone()
    }

    pub fn new(log: &str) -> Self {
        Trace {
            events: Rc::default(),
            log: log.into(),
            seen: Rc::new(Cell::new(std::fs::read(log).map_or(0, |b| b.len()))),
        }
    }

    fn read_log(&self) {
        let bytes = std::fs::read(&*self.log).unwrap_or_default();
        let new = String::from_utf8(bytes[self.seen.get()..].to_vec()).unwrap();
        self.seen.set(bytes.len());
        for line in new.lines() {
            let entry = sb_js::json::parse(line).unwrap();
            let mut meta: Vec<(String, Value)> = entry
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.to_string_lossy(), v.clone()))
                .filter(|(k, _)| !["level", "message", "timestamp", "service"].contains(&&**k))
                .collect();
            meta.sort_by(|a, b| a.0.cmp(&b.0));
            let meta = if meta.is_empty() {
                Value::Null
            } else {
                Value::Object(meta.into_iter().collect())
            };
            self.events.borrow_mut().push(
                vec![
                    "log".into(),
                    entry.get("level").unwrap().clone(),
                    entry.get("message").unwrap().clone(),
                    meta,
                ]
                .into(),
            );
        }
    }

    pub fn push(&self, event: Vec<Value>) {
        self.read_log();
        self.events.borrow_mut().push(event.into());
    }

    pub fn call(&self, name: &str, args: Vec<Value>) {
        let mut event: Vec<Value> = vec!["call".into(), name.into()];
        event.extend(args);
        self.push(event);
    }

    fn take(&self) -> Vec<Value> {
        self.read_log();
        std::mem::take(&mut *self.events.borrow_mut())
    }
}

struct Standing(Value);

impl ChatStandingSource for Standing {
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<ChatInstanceStanding> {
        let user = caller.user_id.clone().unwrap_or_default();
        get(&self.0, &user).map(|row| {
            let facts = get(row, "facts").unwrap();
            ChatInstanceStanding {
                facts: InstanceFacts {
                    shared: flag(facts, "shared").unwrap(),
                    owner_profile_id: text(facts, "ownerProfileId"),
                },
                role: InstanceRole::parse(&string(row, "role")).unwrap(),
            }
        })
    }
}

/// The configuration the variables of `env` give, beside the least one needs.
pub fn config_of(env: &Value) -> Rc<sb_config::config::config_types::Config> {
    let mut vars = sb_log::runtime_paths::Env::from([
        (
            "ANTHROPIC_API_KEY".to_owned(),
            concat!("sk-ant-", "test-key-123").to_owned(),
        ),
        (
            "UNITY_PROJECT_PATH".to_owned(),
            env!("CARGO_MANIFEST_DIR").to_owned(),
        ),
    ]);
    for (key, value) in env.as_object().unwrap().iter() {
        let value = value.as_str().unwrap().to_string_lossy();
        vars.insert(key.to_string_lossy(), value);
    }
    sb_config::config::config::load_config(Some(&vars)).unwrap()
}

fn authority(world: &Value) -> Option<Rc<dyn ChatInstanceAuthority>> {
    let source =
        get(world, "source").map(|s| Rc::new(Standing(s.clone())) as Rc<dyn ChatStandingSource>);
    if let Some(env) = get(world, "env") {
        let map = chat_channel_access_from_config(&config_of(env));
        return Some(chat_instance_authority(map, source));
    }
    let channels = get(world, "channels")?.as_object().unwrap();
    let map: BTreeMap<String, ChatChannelAccess> = channels
        .iter()
        .map(|(name, access)| {
            let access = if string(access, "kind") == "gated" {
                ChatChannelAccess::Gated
            } else {
                ChatChannelAccess::Roster {
                    user_ids: strings(access, "userIds"),
                    open_membership: flag(access, "openMembership"),
                    owner_ids: has(access, "ownerIds").then(|| strings(access, "ownerIds")),
                }
            };
            (name.to_string_lossy(), access)
        })
        .collect();
    let source =
        get(world, "source").map(|s| Rc::new(Standing(s.clone())) as Rc<dyn ChatStandingSource>);
    Some(chat_instance_authority(map, source))
}

// ---- campaign and guardian ----

struct Campaign {
    trace: Trace,
    setup: Value,
    gate: Rc<RefCell<Option<ChatCommandGate>>>,
}

impl Campaign {
    fn fail(&self, key: &str) -> Result<(), AppError> {
        match get(&self.setup, "throws").and_then(|t| text(t, key)) {
            Some(message) => Err(values::thrown(message)),
            None => Ok(()),
        }
    }

    fn answer(
        &self,
        method: &str,
        args: Vec<Value>,
        key: &str,
    ) -> LocalFuture<'static, Result<bool, AppError>> {
        self.trace.call(method, args);
        let answer = flag(&self.setup, key).unwrap_or(false);
        Box::pin(std::future::ready(self.fail(key).map(|()| answer)))
    }
}

fn snapshot_of(v: &Value) -> CampaignStatusSnapshot {
    let n = |key: &str| num(v, key).unwrap();
    CampaignStatusSnapshot {
        id: string(v, "id"),
        chat_id: string(v, "chatId"),
        channel_type: string(v, "channelType"),
        state: CampaignState::parse(&string(v, "state")).unwrap(),
        project_root: string(v, "projectRoot"),
        gdd_path: None,
        created_at: n("createdAt"),
        updated_at: n("updatedAt"),
        current_milestone: n("currentMilestone"),
        milestones: items(v, "milestones").iter().map(milestone_of).collect(),
        milestone_time_box_ms: n("milestoneTimeBoxMs"),
        delivery_reported: flag(v, "deliveryReported").unwrap(),
        auto_revive_at: None,
        last_error: None,
        revivable: flag(v, "revivable").unwrap(),
        current_task: None,
        active_tasks: Vec::new(),
        independent_review: None,
        plan_coverage: None,
        scope_gate: None,
        requirements: None,
        requirements_unreadable: None,
    }
}

fn milestone_of(v: &Value) -> MilestoneStatusSnapshot {
    MilestoneStatusSnapshot::bare(
        string(v, "id"),
        js(v, "title").unwrap(),
        MilestoneStatus::parse(&string(v, "status")).unwrap(),
        num(v, "attempts").unwrap(),
        num(v, "maxAttempts").unwrap(),
    )
}

impl CampaignStatusSource for Campaign {
    fn describe_status(&self, chat_id: &str) -> Result<Option<CampaignStatusSnapshot>, AppError> {
        self.trace
            .call("campaign.describeStatus", vec![chat_id.into()]);
        self.fail("describe")?;
        Ok(get(&self.setup, "snapshot").map(snapshot_of))
    }

    fn revive_by_command(
        &self,
        chat_id: String,
        user_id: String,
    ) -> LocalFuture<'static, Result<bool, AppError>> {
        self.answer(
            "campaign.reviveByCommand",
            vec![chat_id.into(), user_id.into()],
            "revive",
        )
    }

    fn cancel_by_command(
        &self,
        chat_id: &str,
        user_id: &str,
    ) -> Option<LocalFuture<'static, Result<bool, AppError>>> {
        has(&self.setup, "cancel").then(|| {
            self.answer(
                "campaign.cancelByCommand",
                vec![chat_id.into(), user_id.into()],
                "cancel",
            )
        })
    }

    fn set_command_gate(&self, gate: ChatCommandGate) {
        if has(&self.setup, "gate") {
            self.trace.call("campaign.setCommandGate", Vec::new());
            *self.gate.borrow_mut() = Some(gate);
        }
    }

    fn describe_rows(
        &self,
        chat_id: &str,
        milestone_id: Option<&JsString>,
    ) -> Option<Result<Option<JsString>, AppError>> {
        has(&self.setup, "rows").then(|| {
            self.trace.call(
                "campaign.describeRows",
                vec![
                    chat_id.into(),
                    optional(milestone_id.cloned().map(Value::String)),
                ],
            );
            self.fail("rows").map(|()| js(&self.setup, "rows"))
        })
    }

    fn can_waive(&self) -> bool {
        has(&self.setup, "waive")
    }

    fn waive_by_command(
        &self,
        chat_id: String,
        user_id: String,
        target: JsString,
        reason: JsString,
    ) -> LocalFuture<'static, Result<bool, AppError>> {
        self.answer(
            "campaign.waiveByCommand",
            vec![
                chat_id.into(),
                user_id.into(),
                Value::String(target),
                Value::String(reason),
            ],
            "waive",
        )
    }

    fn rejudge_by_command(
        &self,
        chat_id: &str,
        campaign_id: Option<&JsString>,
    ) -> Option<Result<Option<JsString>, AppError>> {
        has(&self.setup, "rejudge").then(|| {
            self.trace.call(
                "campaign.rejudgeByCommand",
                vec![
                    chat_id.into(),
                    optional(campaign_id.cloned().map(Value::String)),
                ],
            );
            self.fail("rejudge").map(|()| js(&self.setup, "rejudge"))
        })
    }
}

struct Guardian {
    trace: Trace,
    setup: Value,
}

impl GuardianStatusSource for Guardian {
    fn snapshot(&self) -> Result<RealTreeGuardianSnapshot, AppError> {
        self.trace.call("guardian.snapshot", Vec::new());
        if let Some(message) = text(&self.setup, "throws") {
            return Err(values::thrown(message));
        }
        let v = get(&self.setup, "snapshot").unwrap();
        let n = |key: &str| num(v, key).unwrap();
        Ok(RealTreeGuardianSnapshot {
            project_root: string(v, "projectRoot"),
            last_verdict: TreeVerdict::parse(&string(v, "lastVerdict")).unwrap(),
            last_checked_at: n("lastCheckedAt"),
            last_error_count: num(v, "lastErrorCount"),
            last_detail: js(v, "lastDetail").unwrap(),
            fix_task_id: text(v, "fixTaskId"),
            fix_task_started_at: n("fixTaskStartedAt"),
            fix_attempts: n("fixAttempts"),
            max_fix_attempts: n("maxFixAttempts"),
            best_error_count: num(v, "bestErrorCount"),
            attempts_without_progress: n("attemptsWithoutProgress"),
            escalated: flag(v, "escalated").unwrap(),
            blind_streak: n("blindStreak"),
            next_verify_at: n("nextVerifyAt"),
            last_play_verdict: text(v, "lastPlayVerdict")
                .map_or(PlayVerdict::Unknown, |p| PlayVerdict::parse(&p).unwrap()),
            last_play_detail: js(v, "lastPlayDetail").unwrap(),
            last_played_at: n("lastPlayedAt"),
            play_fix_attempts: n("playFixAttempts"),
        })
    }
}

fn report_of(v: &Value) -> BuiltAsSpecifiedReport {
    let n = |value: &Value, key: &str| num(value, key).unwrap() as usize;
    let inventory = get(v, "artInventory").unwrap();
    BuiltAsSpecifiedReport {
        measured: flag(v, "measured").unwrap(),
        shipped_scenes: items(v, "shippedScenes")
            .iter()
            .map(|s| SceneStructure {
                scene: string(s, "scene"),
                ..SceneStructure::default()
            })
            .collect(),
        shipped_renderers: n(v, "shippedRenderers"),
        shipped_world_renderers: n(v, "shippedWorldRenderers"),
        shipped_sprite_renderers: n(v, "shippedSpriteRenderers"),
        shipped_mesh_renderers: n(v, "shippedMeshRenderers"),
        shipped_project_refs: n(v, "shippedProjectRefs"),
        shipped_built_in_refs: n(v, "shippedBuiltInRefs"),
        art_inventory: ArtInventory {
            prefabs: n(inventory, "prefabs"),
            models: n(inventory, "models"),
            sprites: n(inventory, "sprites"),
            placeholder_sprites: n(inventory, "placeholderSprites"),
            audio: n(inventory, "audio"),
            short_audio: n(inventory, "shortAudio"),
            duplicate_audio: n(inventory, "duplicateAudio"),
            ..ArtInventory::default()
        },
        bound_placeholder_sprites: n(v, "boundPlaceholderSprites"),
        unbound_prefabs: strings(v, "unboundPrefabs"),
        unbound_models: strings(v, "unboundModels"),
        unbound_sprites: strings(v, "unboundSprites"),
        primitive_scripts: strings(v, "primitiveScripts"),
        primitive_call_sites: n(v, "primitiveCallSites"),
        incomplete: strings(v, "incomplete"),
        ..BuiltAsSpecifiedReport::default()
    }
}

// ---- the world ----

fn build(
    trace: &Trace,
    world: &Value,
    start: f64,
    db: &Db,
    gate: &Rc<RefCell<Option<ChatCommandGate>>>,
) -> Rc<CommandHandler> {
    let chat_work: ChatWork = {
        let db = db.clone();
        Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())))
    };
    let options = get(world, "options");
    let handler = CommandHandler::new(CommandHandlerDeps {
        task_manager: Rc::new(Tasks::new(trace.clone(), world, start)),
        channel: Rc::new(Stub {
            trace: trace.clone(),
            setup: get(world, "channel")
                .cloned()
                .unwrap_or_else(|| object(Vec::new())),
        }),
        provider_manager: get(world, "providers")
            .map(|s| Rc::new(Providers::new(trace.clone(), s)) as _),
        dm_policy: (flag(world, "dmPolicy") != Some(false)).then(|| Rc::new(DMPolicy::new())),
        user_profile_store: get(world, "profiles")
            .map(|s| Rc::new(Profiles::new(trace.clone(), s)) as _),
        soul_loader: get(world, "soul").map(|s| Rc::new(Soul::new(trace.clone(), s)) as _),
        runtime_artifact_manager: get(world, "artifacts").map(|s| {
            Rc::new(Artifacts {
                trace: trace.clone(),
                setup: s.clone(),
            }) as _
        }),
        project_scope_fingerprint: js(world, "projectScope"),
        heartbeat_loop: get(world, "heartbeat")
            .map(|s| Rc::new(Heartbeat::new(trace.clone(), s)) as _),
        chat_work,
        options: CommandHandlerOptions {
            autonomous_default_enabled: options.and_then(|o| flag(o, "autonomousDefaultEnabled")),
            autonomous_default_hours: options.and_then(|o| num(o, "autonomousDefaultHours")),
            instance_authority: authority(world),
        },
    });
    if let Some(s) = get(world, "router") {
        handler.set_provider_router(Rc::new(Router::new(trace.clone(), s)));
    }
    if let Some(s) = get(world, "budget") {
        handler.set_unified_budget_manager(Rc::new(Budget {
            trace: trace.clone(),
            setup: s.clone(),
        }));
    }
    if let Some(s) = get(world, "checkpoint") {
        handler.set_task_checkpoint_store(Rc::new(Checkpoints::new(trace.clone(), s)));
    }
    if let Some(s) = get(world, "orchestrator") {
        handler.set_orchestrator(Rc::new(Resume::new(trace.clone(), s)));
    }
    if let Some(s) = get(world, "vaults") {
        handler.set_vault_registry(Rc::new(Vaults::new(trace.clone(), s)));
    }
    if let Some(path) = text(world, "projectPath") {
        handler.set_project_path(&path);
    }
    if let Some(s) = get(world, "campaign") {
        handler.set_campaign_manager(Some(Rc::new(Campaign {
            trace: trace.clone(),
            setup: s.clone(),
            gate: gate.clone(),
        })));
    }
    if let Some(s) = get(world, "guardian") {
        handler.set_real_tree_guardian(Some(Rc::new(Guardian {
            trace: trace.clone(),
            setup: s.clone(),
        })));
    }
    if let Some(s) = get(world, "measurer") {
        let (trace, setup) = (trace.clone(), s.clone());
        handler.set_delivery_measurer(Some(Rc::new(move |root: &str| {
            trace.call("measure", vec![root.into()]);
            match text(&setup, "throws") {
                Some(message) => Err(values::thrown(message)),
                None => Ok(report_of(get(&setup, "report").unwrap())),
            }
        })));
    }
    handler
}

/// Starts every call of `calls` at once and counts `ticks` turns of the queue beside them, as its
/// twin does.
async fn together(handler: &Rc<CommandHandler>, trace: &Trace, step: &Value) {
    let mut settled = Vec::new();
    for (at, call) in items(step, "calls").iter().enumerate() {
        let chat = text(call, "chat").unwrap_or_else(|| "c1".to_owned());
        let (user, channel) = (text(call, "user"), text(call, "channel"));
        let handler = handler.clone();
        let running = if text(call, "op").as_deref() == Some("recover") {
            let text = js(call, "text").unwrap_or_default();
            sb_rt::start(async move {
                let answer = handler.try_handle_implicit_recovery(chat, text, user, channel);
                answer.await.map(Value::from)
            })
        } else {
            let command = TaskCommand::parse(&string(call, "command")).unwrap();
            let args = js_strings(call, "args");
            sb_rt::start(async move {
                let done = handler.handle(chat, command, args, user, channel);
                done.await.map(|()| Value::Null)
            })
        };
        let trace = trace.clone();
        settled.push(sb_rt::start(async move {
            let at = Value::from(at as f64);
            trace.push(match running.await {
                Ok(value) => vec!["done".into(), at, value],
                Err(e) => vec!["threw".into(), at, e.name.into(), e.message.into()],
            });
        }));
    }
    for tick in 1..=num(step, "ticks").unwrap() as usize {
        sb_rt::yield_now().await;
        trace.push(vec!["tick".into(), (tick as f64).into()]);
    }
    for one in settled {
        one.await;
    }
}

async fn step_of(
    handler: &Rc<CommandHandler>,
    trace: &Trace,
    step: &Value,
    db: &Db,
    gate: &Rc<RefCell<Option<ChatCommandGate>>>,
) -> Result<(), AppError> {
    let chat = text(step, "chat").unwrap_or_else(|| "c1".to_owned());
    let user = text(step, "user");
    let channel = text(step, "channel");
    let args = js_strings(step, "args");
    let command = string(step, "command");
    let caller = ChatCaller {
        chat_id: chat.clone(),
        user_id: user.clone(),
        channel_type: channel.clone().filter(|c| !c.is_empty()),
    };
    let parsed = TaskCommand::parse(&command);
    match text(step, "op").as_deref().unwrap_or("handle") {
        "handle" => match parsed {
            Some(command) => {
                sb_rt::start(Box::pin({
                    let handler = handler.clone();
                    async move { handler.handle(chat, command, args, user, channel).await }
                }))
                .await?;
            }
            None => {
                let member = if command == "constructor" {
                    "constructor"
                } else {
                    "__proto__"
                };
                handler
                    .handle_object_member(chat, member, args, user, channel)
                    .await?;
            }
        },
        "recover" => {
            let text = js(step, "text").unwrap_or_default();
            let answer = handler
                .try_handle_implicit_recovery(chat, text, user, channel)
                .await?;
            trace.push(vec!["ret".into(), answer.into()]);
        }
        "gate" => {
            let answer = handler.command_gate(caller, parsed.unwrap(), args).await?;
            trace.push(vec!["ret".into(), answer.into()]);
        }
        "campaignGate" => {
            let gate = gate.borrow().clone().unwrap();
            let args = args.iter().map(JsString::to_string_lossy).collect();
            let answer = gate(caller, parsed.unwrap(), args).await?;
            trace.push(vec!["ret".into(), answer.into()]);
        }
        "advance" => advance(num(step, "ms").unwrap()).await,
        "together" => together(handler, trace, step).await,
        "waiting" => {
            let lineage = chat_work_store(db)
                .unwrap()
                .lineage_of(&string(step, "task"))
                .unwrap();
            trace.push(vec!["waiting".into(), optional(lineage.map(|l| l.sender))]);
        }
        other => panic!("unknown op {other}"),
    }
    Ok(())
}

/// Moves the clock and lets everything that is due by then run, as its twin does.
async fn advance(ms: f64) {
    sb_rt::sleep(ms).await;
    for _ in 0..8 {
        sb_rt::set_immediate().await;
    }
}

/// Where every scenario starts, as its twin does: the age of a task with an absolute time is in
/// the replies.
const START: f64 = 1_990_000_000_000.0;

/// The clock of the original stands still, so there every shell command takes `0ms`.
fn without_durations(steps: &Value) -> Value {
    let text = sb_js::json::stringify(steps).unwrap();
    let mut parts = text.split("Duration: ");
    let mut out = parts.next().unwrap().to_owned();
    for part in parts {
        let after = part.trim_start_matches(|c: char| c.is_ascii_digit());
        out.push_str("Duration: 0");
        out.push_str(after);
    }
    sb_js::json::parse(&out).unwrap()
}

pub async fn play(input: Value, trace: Trace) -> Value {
    let world = get(&input, "world").cloned();
    let world = world.unwrap_or_else(|| object(Vec::new()));
    // A shell command runs in real time; under a virtual clock its time limit is over at once.
    if flag(&world, "realTime") != Some(true) {
        sb_rt::use_virtual_time();
        sb_rt::pass_virtual_time((START - sb_rt::date_now()) as u64);
    }
    let start = sb_rt::date_now();
    let world = placed(&world, start);
    let db = Db::spawn().unwrap();
    let chat = chat_work_store(&db).unwrap();
    chat.reset_trust("ann").unwrap();
    for (row_at, row) in items(&world, "trust").iter().enumerate() {
        let kind = TrustKind::parse(&string(row, "kind")).unwrap();
        let person = text(row, "person").unwrap_or_else(|| "ann".to_owned());
        for yes in 0..num(row, "yes").unwrap() as usize {
            let task = format!("trust_{row_at}_{yes}");
            chat.r#use(
                Some(&task),
                &string(row, "project"),
                &person,
                kind,
                true,
                &[],
            )
            .unwrap();
            if flag(row, "settled") == Some(true) {
                chat.settle(
                    &task,
                    sb_records::tasks::chat_work_store::Outcome::Completed,
                )
                .unwrap();
            }
        }
    }
    let gate: Rc<RefCell<Option<ChatCommandGate>>> = Rc::default();
    let handler = build(&trace, &world, start, &db, &gate);

    let entry = |op: String, events: Vec<Value>| {
        object(vec![
            ("op", Some(op.into())),
            ("trace", Some(events.into())),
        ])
    };
    let mut steps = vec![entry("setup".to_owned(), trace.take())];
    for step in items(&input, "steps") {
        if let Err(error) = step_of(&handler, &trace, step, &db, &gate).await {
            trace.push(vec![
                "threw".into(),
                error.name.into(),
                error.message.into(),
            ]);
        }
        advance(1.0).await;
        let op = text(step, "op").unwrap_or_else(|| "handle".to_owned());
        steps.push(entry(op, trace.take()));
    }
    let steps = normalized(&Value::from(steps), start);
    if flag(&world, "realTime") == Some(true) {
        return without_durations(&steps);
    }
    steps
}
