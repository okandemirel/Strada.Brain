//! `channels/web/instance-access.test.ts`. `tasks/command-detector.ts` is not ported: the one
//! case that calls it classifies hand-built results of what it gives (see ported-tests.txt).

use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_contracts::tasks::types::{ClassificationResult, ParsedCommand, TaskCommand};
use sb_js::JsString;
use sb_js::len16;
use sb_security::channels::web::instance_access::{
    AccessCode, AccessDecision, AccessRequest, CommandAuthorization, InstanceActor,
    InstanceResource, InstanceSurface, SurfaceScope, command_privilege, decide_instance_access,
    describe_access_model, instance_role_of, owner_only_proxy_surface, surface_policy,
};

const OWNER: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const GUEST: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

fn shared() -> InstanceFacts {
    InstanceFacts {
        shared: true,
        owner_profile_id: Some(OWNER.to_owned()),
    }
}

fn solo() -> InstanceFacts {
    InstanceFacts {
        shared: false,
        owner_profile_id: Some(OWNER.to_owned()),
    }
}

fn unowned() -> InstanceFacts {
    InstanceFacts {
        shared: false,
        owner_profile_id: None,
    }
}

fn issued(id: &str) -> bool {
    id == OWNER || id == GUEST
}

fn actor(profile_id: Option<&str>, role: InstanceRole) -> InstanceActor {
    InstanceActor {
        profile_id: profile_id.map(str::to_owned),
        chat_id: None,
        role,
    }
}

fn owner_actor() -> InstanceActor {
    actor(Some(OWNER), InstanceRole::Owner)
}

fn guest_actor() -> InstanceActor {
    actor(Some(GUEST), InstanceRole::Guest)
}

fn anon_actor() -> InstanceActor {
    actor(None, InstanceRole::Unidentified)
}

fn profile(id: &str) -> InstanceResource {
    InstanceResource {
        profile_id: Some(id.to_owned()),
        chat_id: None,
    }
}

fn chat(id: &str) -> InstanceResource {
    InstanceResource {
        profile_id: None,
        chat_id: Some(id.to_owned()),
    }
}

fn empty() -> InstanceResource {
    InstanceResource {
        profile_id: None,
        chat_id: None,
    }
}

fn decide(
    surface: InstanceSurface,
    actor: &InstanceActor,
    resource: Option<&InstanceResource>,
    instance: &InstanceFacts,
    what: Option<&str>,
) -> AccessDecision {
    decide_instance_access(&AccessRequest {
        surface,
        actor,
        resource,
        instance,
        what,
    })
}

fn scoped_to(scope: SurfaceScope) -> Vec<InstanceSurface> {
    InstanceSurface::ALL
        .iter()
        .copied()
        .filter(|&s| surface_policy(s).scope == scope)
        .collect()
}

fn owner_only() -> Vec<InstanceSurface> {
    scoped_to(SurfaceScope::OwnerOnly)
}

fn own_identity() -> Vec<InstanceSurface> {
    scoped_to(SurfaceScope::OwnIdentity)
}

fn names(surfaces: &[InstanceSurface]) -> Vec<&'static str> {
    surfaces.iter().map(|s| s.as_str()).collect()
}

fn has(text: &str, part: &str) {
    assert!(text.contains(part), "{part:?} not in {text:?}");
}

// ── Roles ──

#[test]
fn names_the_first_identity_owner_and_every_other_issued_identity_a_guest() {
    let role = |id| instance_role_of(id, &shared(), issued);
    assert_eq!(role(Some(OWNER)), InstanceRole::Owner);
    assert_eq!(role(Some(GUEST)), InstanceRole::Guest);
    assert_eq!(role(Some("telegram-chat-4711")), InstanceRole::Unidentified);
    assert_eq!(role(None), InstanceRole::Unidentified);
}

#[test]
fn names_nobody_owner_on_an_instance_that_has_recorded_no_owner() {
    assert_eq!(
        instance_role_of(Some(OWNER), &unowned(), issued),
        InstanceRole::Guest
    );
}

// ── Owner-only surfaces ──

#[test]
fn covers_setup_writes_and_instance_control() {
    assert_eq!(names(&owner_only()), ["instance:control", "setup:write"]);
}

#[test]
fn lets_the_owner_act_and_refuses_a_guest_by_name() {
    for surface in owner_only() {
        assert!(decide(surface, &owner_actor(), None, &shared(), None).allowed);

        let refused = decide(surface, &guest_actor(), None, &shared(), Some("x"));
        assert!(!refused.allowed);
        assert_eq!(refused.code.as_str(), "deny:guest-owner-only");
        // The refusal names WHICH identity was refused, WHY, and who may.
        has(&refused.reason, GUEST);
        has(&refused.reason, "guest");
        has(&refused.reason, OWNER);
    }
}

#[test]
fn refuses_an_unattributed_action_once_the_instance_is_shared() {
    for surface in owner_only() {
        let on_shared = decide(surface, &anon_actor(), None, &shared(), None);
        assert!(!on_shared.allowed);
        assert_eq!(on_shared.code.as_str(), "deny:unidentified");
        has(&on_shared.reason, "shared");
    }
}

#[test]
fn refuses_an_unattributed_action_once_an_owner_is_recorded_shared_or_not() {
    for surface in owner_only() {
        let decision = decide(surface, &anon_actor(), None, &solo(), Some("x"));
        assert!(!decision.allowed);
        assert_eq!(decision.code.as_str(), "deny:unidentified");
        has(&decision.reason, "owner");
        has(&decision.reason, OWNER);
    }
}

#[test]
fn still_grants_an_unattributed_action_where_no_owner_was_ever_recorded() {
    for surface in owner_only() {
        let decision = decide(surface, &anon_actor(), None, &unowned(), None);
        assert!(decision.allowed);
        assert_eq!(decision.code.as_str(), "allow:sole-identity");
    }
}

// ── Own-identity surfaces ──

#[test]
fn covers_boards_chat_confirmations_attachments_canvases_and_task_control() {
    assert_eq!(
        names(&own_identity()),
        [
            "monitor:frames",
            "chat:frames",
            "confirmation:answer",
            "attachment:read",
            "canvas:state",
            "task:control",
        ]
    );
}

#[test]
fn lets_an_identity_act_on_its_own() {
    for surface in own_identity() {
        let own = decide(
            surface,
            &guest_actor(),
            Some(&profile(GUEST)),
            &shared(),
            None,
        );
        assert!(own.allowed);
        assert_eq!(own.code.as_str(), "allow:self");
    }
}

#[test]
fn refuses_a_guest_another_identitys() {
    for surface in own_identity() {
        let other = decide(
            surface,
            &guest_actor(),
            Some(&profile(OWNER)),
            &shared(),
            Some("thing-1"),
        );
        assert!(!other.allowed);
        assert_eq!(other.code.as_str(), "deny:other-identity");
        has(&other.reason, GUEST);
        has(&other.reason, OWNER);
        has(&other.reason, "thing-1");
    }
}

#[test]
fn gives_the_owner_no_power_to_read_a_guests() {
    for surface in own_identity() {
        // Deliberate: owner powers change the instance; they do not read people.
        let decision = decide(
            surface,
            &owner_actor(),
            Some(&profile(GUEST)),
            &shared(),
            None,
        );
        assert!(!decision.allowed);
        assert_eq!(decision.code.as_str(), "deny:other-identity");
    }
}

#[test]
fn still_carries_traffic_that_belongs_to_no_identity_here() {
    let decision = decide(
        InstanceSurface::MonitorFrames,
        &guest_actor(),
        Some(&empty()),
        &shared(),
        None,
    );
    assert!(decision.allowed);
    assert_eq!(decision.code.as_str(), "allow:unattributed");
}

#[test]
fn matches_on_chat_id_when_that_is_the_scope_the_surface_knows() {
    let guest_in_b = InstanceActor {
        chat_id: Some("chat-b".to_owned()),
        ..guest_actor()
    };
    let own = decide(
        InstanceSurface::TaskControl,
        &guest_in_b,
        Some(&chat("chat-b")),
        &shared(),
        None,
    );
    assert!(own.allowed);

    let other = decide(
        InstanceSurface::TaskControl,
        &guest_in_b,
        Some(&chat("chat-a")),
        &shared(),
        None,
    );
    assert!(!other.allowed);
    has(&other.reason, "chat-a");
}

// ── The anonymous fallback ──

#[test]
fn refuses_an_anonymous_request_for_an_owned_resource_once_an_owner_is_recorded() {
    for surface in own_identity() {
        let decision = decide(
            surface,
            &anon_actor(),
            Some(&profile(OWNER)),
            &solo(),
            Some("thing-1"),
        );
        assert!(!decision.allowed);
        assert_eq!(decision.code.as_str(), "deny:other-identity");
    }
}

#[test]
fn still_serves_an_anonymous_request_where_no_owner_was_ever_recorded() {
    for surface in own_identity() {
        let decision = decide(
            surface,
            &anon_actor(),
            Some(&profile("some-session")),
            &unowned(),
            None,
        );
        assert!(decision.allowed);
        assert_eq!(decision.code.as_str(), "allow:sole-identity");
    }
}

// ── No silent fallthrough ──

#[test]
fn returns_a_coded_identity_naming_reason_for_every_surface_actor_and_resource() {
    let actors = [owner_actor(), guest_actor(), anon_actor()];
    let resources = [
        None,
        Some(empty()),
        Some(profile(OWNER)),
        Some(profile(GUEST)),
        Some(chat("chat-x")),
    ];
    for &surface in InstanceSurface::ALL {
        for actor in &actors {
            for resource in &resources {
                for instance in [shared(), solo()] {
                    let d = decide(surface, actor, resource.as_ref(), &instance, None);
                    let at = format!("{}/{}", surface.as_str(), actor.role.as_str());
                    assert_eq!(d.surface, surface, "{at}");
                    assert!(len16(&d.reason) > 20, "{at}");
                    let prefix = if d.allowed { "allow:" } else { "deny:" };
                    let code: AccessCode = d.code;
                    assert!(code.as_str().starts_with(prefix), "{at}/{}", code.as_str());
                    if let Some(id) = &actor.profile_id {
                        assert!(d.reason.contains(id.as_str()), "{at}");
                    }
                }
            }
        }
    }
}

#[test]
fn publishes_the_model_as_a_table_with_a_row_per_surface() {
    let table = describe_access_model();
    assert_eq!(table.len(), InstanceSurface::ALL.len());
    for row in &table {
        assert!(!row.owner.is_empty());
        assert!(!row.guest.is_empty());
    }
    assert_eq!(
        table
            .iter()
            .find(|r| r.surface.as_str() == "setup:write")
            .map(|r| r.guest),
        Some("nothing")
    );
}

// ── Dashboard proxy classification ──

fn proxy(path: &str) -> Option<&'static str> {
    owner_only_proxy_surface(path).map(InstanceSurface::as_str)
}

fn all_are(paths: &[&str], surface: Option<&str>) {
    for path in paths {
        assert_eq!(proxy(path), surface, "{path}");
    }
}

#[test]
fn classifies_setup_settings_writes_as_owner_only_setup_writes() {
    all_are(
        &[
            "/api/settings/env",
            "/api/config",
            "/api/providers/switch",
            "/api/budget/config",
            "/api/vaults",
            "/api/vaults/v1/sync",
            "/api/personality/switch",
        ],
        Some("setup:write"),
    );
}

#[test]
fn classifies_daemon_lifecycle_and_autonomous_mode_as_instance_control() {
    all_are(
        &[
            "/api/daemon/start",
            "/api/daemon/stop",
            "/api/user/autonomous",
            "/api/deployment/check",
        ],
        Some("instance:control"),
    );
}

#[test]
fn classifies_what_strada_daemon_changes_from_a_shell_as_instance_control() {
    all_are(
        &[
            "/api/daemon/trigger",
            "/api/daemon/circuit/reset",
            "/api/daemon/budget/reset",
            "/api/daemon/digest/send",
            "/api/daemon/notify",
            "/api/agents/123e4567-e89b-42d3-a456-426614174000/stop",
            "/api/agents/123e4567-e89b-42d3-a456-426614174000/start",
            "/api/agents/123e4567-e89b-42d3-a456-426614174000/budget",
            "/api/delegations/tier",
            "/api/consolidation/run",
            "/api/consolidation/undo",
        ],
        Some("instance:control"),
    );
    // Their reads stay reads — the job a long change starts included.
    all_are(
        &[
            "/api/agents",
            "/api/daemon/notifications",
            "/api/daemon/audit",
            "/api/daemon/digest/preview",
            "/api/consolidation/preview",
            "/api/daemon/jobs/0f8fad5b-d9cb-469f-a165-70867728950e",
        ],
        None,
    );
}

#[test]
fn leaves_per_identity_surfaces_unclassified_so_they_stay_open_to_guests() {
    all_are(
        &[
            "/api/metrics",
            "/api/canvas",
            "/api/monitor/state",
            "/api/chat/history",
            "/api/skills/list",
            "/api/settingsnot",
        ],
        None,
    );
}

// ── Unattributable resources ──

#[test]
fn marks_only_monitor_frames_as_shared_by_all_when_nothing_owns_them() {
    let shareable: Vec<InstanceSurface> = InstanceSurface::ALL
        .iter()
        .copied()
        .filter(|&s| surface_policy(s).unattributed_is_public)
        .collect();
    assert_eq!(names(&shareable), ["monitor:frames"]);
}

#[test]
fn refuses_an_attachment_no_identity_is_recorded_for_on_a_shared_instance() {
    for actor in [owner_actor(), guest_actor(), anon_actor()] {
        let d = decide(
            InstanceSurface::AttachmentRead,
            &actor,
            Some(&empty()),
            &shared(),
            Some("tok"),
        );
        let role = actor.role.as_str();
        assert!(!d.allowed, "{role}");
        assert_eq!(d.code.as_str(), "deny:unattributable", "{role}");
        has(&d.reason, "no identity is recorded");
        has(&d.reason, "tok");
    }
}

#[test]
fn still_serves_it_on_a_single_identity_instance() {
    let d = decide(
        InstanceSurface::AttachmentRead,
        &anon_actor(),
        Some(&empty()),
        &solo(),
        None,
    );
    assert!(d.allowed);
    assert_eq!(d.code.as_str(), "allow:sole-identity");
}

#[test]
fn still_broadcasts_an_unattributed_monitor_frame_on_a_shared_instance() {
    let d = decide(
        InstanceSurface::MonitorFrames,
        &guest_actor(),
        Some(&empty()),
        &shared(),
        None,
    );
    assert!(d.allowed);
    assert_eq!(d.code.as_str(), "allow:unattributed");
}

// ── Privileged chat commands ──

fn privilege(command: TaskCommand, args: &[&str]) -> CommandAuthorization {
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    command_privilege(command, &args)
}

/// The owner-only surface a command needs, or `None` when it needs none.
fn surface_of(command: TaskCommand, args: &[&str]) -> Option<&'static str> {
    match privilege(command, args) {
        CommandAuthorization::OwnerOnly { surface } => Some(surface.as_str()),
        CommandAuthorization::Open | CommandAuthorization::Task { .. } => None,
    }
}

/// True when a command needs no authorization at all.
fn is_open(command: TaskCommand, args: &[&str]) -> bool {
    privilege(command, args) == CommandAuthorization::Open
}

fn task(id: &str) -> CommandAuthorization {
    CommandAuthorization::Task {
        task_id: id.to_owned(),
    }
}

#[test]
fn classifies_daemon_control_provider_switch_and_autonomous_mode_as_instance_control() {
    use TaskCommand::{Autonomous, Campaign, Daemon, Model, Run};
    let cases: [(TaskCommand, &[&str]); 10] = [
        (Daemon, &["stop"]),
        (Daemon, &["start"]),
        (Autonomous, &["on", "24"]),
        (Autonomous, &["off"]),
        (Autonomous, &["trust", "reset"]),
        (Model, &["pin", "openai/gpt-5"]),
        (Model, &["openai"]),
        (Campaign, &["revive"]),
        // Arbitrary shell in the shared project, as the daemon — always.
        (Run, &["rm", "-rf", "build"]),
        (Run, &[]),
    ];
    for (command, args) in cases {
        assert_eq!(
            surface_of(command, args),
            Some("instance:control"),
            "{} {args:?}",
            command.as_str()
        );
    }
}

#[test]
fn classifies_configuration_writes_as_setup_writes() {
    use TaskCommand::{Persona, Routing, Token, Vault};
    let cases: [(TaskCommand, &[&str]); 5] = [
        (Routing, &["preset", "performance"]),
        (Token, &["1000000"]),
        (Persona, &["switch", "mentor"]),
        (Vault, &["init", "/tmp/x"]),
        (Vault, &["sync"]),
    ];
    for (command, args) in cases {
        assert_eq!(
            surface_of(command, args),
            Some("setup:write"),
            "{} {args:?}",
            command.as_str()
        );
    }
}

#[test]
fn leaves_reads_and_the_callers_own_traffic_open() {
    use TaskCommand::{
        Agent, Autonomous, Campaign, Continue, Daemon, Goal, Guardian, Help, Measure, Model,
        Persona, Retry, Routing, Tasks, Token, Vault,
    };
    for command in [Tasks, Help, Agent, Measure, Guardian, Retry, Continue] {
        assert!(is_open(command, &["anything"]), "{}", command.as_str());
    }
    // …and a goal that is a description, not a subcommand, is the caller's own work.
    assert!(is_open(Goal, &["anything"]));
    let cases: [(TaskCommand, &[&str]); 14] = [
        (Daemon, &[]),
        (Daemon, &["status"]),
        (Autonomous, &[]),
        (Autonomous, &["status"]),
        (Autonomous, &["trust"]),
        (Model, &[]),
        (Model, &["list"]),
        (Model, &["info", "openai"]),
        (Routing, &["info"]),
        (Token, &[]),
        (Persona, &["list"]),
        (Vault, &["status"]),
        (Campaign, &[]),
        (Goal, &["anything"]),
    ];
    for (command, args) in cases {
        assert!(is_open(command, args), "{} {args:?}", command.as_str());
    }
}

#[test]
fn classifies_a_campaign_waiver_in_either_language_as_instance_control_and_its_reads_as_open() {
    for sub in ["waive", "WAIVE", "muaf", "feragat"] {
        assert_eq!(
            surface_of(
                TaskCommand::Campaign,
                &[sub, "BK-12", "parked", "until", "beta"]
            ),
            Some("instance:control"),
            "{sub}"
        );
    }
    for sub in ["rows", "satırlar", "rejudge", "yargila"] {
        assert!(is_open(TaskCommand::Campaign, &[sub, "m1"]), "{sub}");
    }
}

#[test]
fn sends_a_command_that_names_a_task_to_the_task_ownership_check_instead() {
    assert_eq!(privilege(TaskCommand::Cancel, &["task-7"]), task("task-7"));
    assert_eq!(privilege(TaskCommand::Pause, &["task-7"]), task("task-7"));
    assert_eq!(privilege(TaskCommand::Resume, &["task-7"]), task("task-7"));
    // Bare forms act on this chat's own active task, which is already its own.
    assert!(is_open(TaskCommand::Cancel, &[]));
    assert!(is_open(TaskCommand::Pause, &[]));
}

#[test]
fn classifies_every_command_the_product_has() {
    let every_command = [
        "status",
        "cancel",
        "tasks",
        "detail",
        "help",
        "pause",
        "resume",
        "model",
        "goal",
        "autonomous",
        "persona",
        "daemon",
        "agent",
        "routing",
        "token",
        "retry",
        "continue",
        "vault",
        "run",
        "campaign",
        "measure",
        "guardian",
    ];
    // A new command breaks this until somebody decides whether it is a privileged one.
    let product: Vec<&str> = TaskCommand::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(product, every_command);

    let arguments: [&[&str]; 5] = [&[], &["stop"], &["status"], &["on"], &["task-7"]];
    for &command in TaskCommand::ALL {
        for args in arguments {
            match privilege(command, args) {
                CommandAuthorization::Open
                | CommandAuthorization::Task { .. }
                | CommandAuthorization::OwnerOnly { .. } => {}
            }
        }
    }
}

/// What `detectCommand` gives for a line that starts with a command word: the other words.
/// It stands in for the detector, which is not ported.
fn detected(command: TaskCommand, args: &[&str]) -> ClassificationResult {
    ClassificationResult::Command(ParsedCommand {
        command,
        args: args.iter().map(|a| JsString::from(*a)).collect(),
    })
}

#[test]
fn classifies_what_the_detector_actually_parses_out_of_a_typed_line() {
    for parsed in [
        // "/daemon stop"
        detected(TaskCommand::Daemon, &["stop"]),
        // "/model pin openai/gpt-5"
        detected(TaskCommand::Model, &["pin", "openai/gpt-5"]),
    ] {
        let ClassificationResult::Command(parsed) = parsed else {
            panic!("not a command");
        };
        let args: Vec<String> = parsed.args.iter().map(JsString::to_string_lossy).collect();
        assert_eq!(
            surface_of(
                parsed.command,
                &args.iter().map(String::as_str).collect::<Vec<_>>()
            ),
            Some("instance:control")
        );
    }
}

// ── Owner-only proxy paths ──

#[test]
fn names_the_daemons_other_control_routes() {
    all_are(
        &[
            "/api/daemon/stop",
            "/api/update",
            "/api/mcp/reconnect",
            "/api/daemon/approvals/abc-1",
        ],
        Some("instance:control"),
    );
}

#[test]
fn names_skill_installation_a_setup_write() {
    all_are(
        &[
            "/api/skills/install",
            "/api/skills/foo/enable",
            "/api/skills/foo/disable",
        ],
        Some("setup:write"),
    );
}

#[test]
fn leaves_a_callers_own_traffic_alone() {
    all_are(
        &[
            "/api/canvas",
            "/api/monitor/tasks",
            "/api/chat/history",
            "/api/metrics",
            "/api/skills",
        ],
        None,
    );
}

// ── The coverage round 14 found missing ──

#[test]
fn sends_goal_cancel_task_to_the_task_ownership_check_at_the_right_argument() {
    use TaskCommand::Goal;
    assert_eq!(
        privilege(Goal, &["cancel", "task-owner"]),
        task("task-owner")
    );
    assert!(is_open(Goal, &["cancel"])); // the caller's own newest task
    assert!(is_open(Goal, &["list"]));
    assert!(is_open(Goal, &["build", "me", "a", "level"]));
}

#[test]
fn sends_status_task_and_detail_task_to_the_same_check() {
    use TaskCommand::{Detail, Status};
    assert_eq!(privilege(Status, &["task-owner"]), task("task-owner"));
    assert_eq!(privilege(Detail, &["task-owner"]), task("task-owner"));
    // The bare forms are scoped to the caller's own chat by the handler.
    assert!(is_open(Status, &[]));
    assert!(is_open(Detail, &[]));
}

#[test]
fn classifies_every_alias_of_a_power_identically() {
    all_are(
        &["/api/models/refresh", "/api/providers/models/refresh"],
        Some("setup:write"),
    );
}
