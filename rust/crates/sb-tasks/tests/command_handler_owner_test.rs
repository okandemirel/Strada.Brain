//! Port of the two owner-rule `describe` blocks of `tasks/command-handler.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod command_world;

use std::rc::Rc;

use command_world::config_of;
use command_world::run::{Run, has_all, json, run, step_in};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::TaskCommand;
use sb_security::channels::web::instance_access::{CommandAuthorization, command_privilege};
use sb_security::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_tasks::tasks::command_handler::{
    ChatInstanceAuthority, ChatInstanceStanding, ChatStandingSource,
    chat_channel_access_from_config, chat_instance_authority,
};

// ---- chat task and daemon commands act only for their owner ----

const TASKS: &str = r#"[
 {"id":"task_a1","chatId":"chat-A","userId":"alice","prompt":"secret prompt of task_a1","result":"secret result of task_a1","title":"title of task_a1","at":1},
 {"id":"task_g1","chatId":"group","userId":"alice","at":1},
 {"id":"task_d1","chatId":"daemon","origin":"daemon","at":1},
 {"id":"task_l1","chatId":"chat-A","at":1}]"#;

const ROSTER_OF_TWO: &str = r#"{"telegram":{"kind":"roster","userIds":["111","222"]}}"#;
const ROSTER_OF_ONE: &str = r#"{"telegram":{"kind":"roster","userIds":["111"]}}"#;

fn owned(extra: &str) -> String {
    format!(r#"{{"tasks":{TASKS}{extra}}}"#)
}

fn waiting(task: &str) -> String {
    format!(r#"{{"op":"waiting","task":"{task}"}}"#)
}

fn waiting_of(r: &Run) -> Vec<String> {
    r.events("waiting").iter().map(json).collect()
}

#[test]
fn records_the_sender_of_goal_and_resume_as_the_one_to_ask_and_nobody_for_a_campaigns_task() {
    let world = r#"{"tasks":[{"id":"task_a1","chatId":"chat-A","userId":"alice"},{"id":"task_a2","chatId":"chat-A","userId":"alice","campaignId":"c1"}]}"#;
    let steps = [
        step_in(
            "chat-A",
            "goal",
            &["tidy", "the", "notes"],
            "alice",
            "telegram",
        ),
        step_in("chat-A", "resume", &["task_a1"], "alice", "telegram"),
        step_in("chat-A", "resume", &["task_a2"], "alice", "telegram"),
        waiting("task_new_0"),
        waiting("task_a1"),
        waiting("task_a2"),
    ]
    .join(",");
    let r = run(world, &steps);
    assert_eq!(waiting_of(&r), [r#""alice""#, r#""alice""#, "null"]);
}

#[test]
fn keeps_the_sender_to_ask_across_pause_which_resumes_by_itself() {
    let steps = [
        step_in("chat-A", "pause", &["task_a1"], "alice", "telegram"),
        r#"{"op":"advance","ms":600}"#.to_owned(),
        waiting("task_a1"),
    ]
    .join(",");
    let r = run(&owned(""), &steps);
    assert_eq!(r.calls("tm.resumeTask").len(), 1);
    assert_eq!(waiting_of(&r), [r#""alice""#]);
}

#[test]
fn another_chats_cancel_pause_and_resume_are_answered_not_found_and_leave_the_task_alone() {
    let ask = |command, args: &[&str]| step_in("chat-B", command, args, "bob", "discord");
    let steps = [
        ask("cancel", &["task_a1"]),
        ask("goal", &["cancel", "task_a1"]),
        ask("pause", &["task_a1"]),
        ask("resume", &["task_a1"]),
    ]
    .join(",");
    let r = run(&owned(""), &steps);
    for call in ["tm.cancel", "tm.pauseTask", "tm.resumeTask"] {
        assert!(r.calls(call).is_empty(), "{call}");
    }
    let said = r.texts();
    assert!(said.contains(&"Task task_a1 not found.".to_owned()));
    assert!(said.contains(&"Could not resume task task_a1: no such task.".to_owned()));
}

#[test]
fn another_chats_detail_and_status_reveal_nothing_of_the_task() {
    let ask = |command| step_in("chat-B", command, &["task_a1"], "bob", "discord");
    let r = run(&owned(""), &[ask("detail"), ask("status")].join(","));
    let all = r.replies().join("\n");
    assert!(!all.contains("secret") && !all.contains("title of task_a1"));
    assert_eq!(r.texts().len(), 2);
    assert_eq!(r.texts()[1], "Task task_a1 not found.");
}

#[test]
fn in_a_shared_room_the_requester_not_the_room_owns_the_task() {
    let ask = |args: &[&str], user| step_in("group", "cancel", args, user, "slack");
    let refused = run(
        &owned(""),
        &[ask(&["task_g1"], "bob"), ask(&[], "bob")].join(","),
    );
    assert!(refused.calls("tm.cancel").is_empty());
    assert_eq!(
        refused.texts().last().unwrap(),
        "No active tasks to cancel."
    );
    let owner = run(&owned(""), &ask(&["task_g1"], "alice"));
    assert_eq!(
        owner.calls("tm.cancel"),
        [r#"["task_g1",{"reason":"user"}]"#]
    );
}

#[test]
fn the_owner_keeps_every_control_over_their_own_task_and_a_legacy_row_stays_its_chats() {
    let ask = |command, id| step_in("chat-A", command, &[id], "alice", "telegram");
    let steps = [
        ask("detail", "task_a1"),
        ask("pause", "task_a1"),
        ask("cancel", "task_l1"),
    ]
    .join(",");
    let r = run(&owned(""), &steps);
    has_all(&r.markdowns()[0], &["secret prompt of task_a1"]);
    assert_eq!(r.calls("tm.pauseTask"), [r#"["task_a1"]"#]);
    assert_eq!(r.calls("tm.cancel"), [r#"["task_l1",{"reason":"user"}]"#]);
}

#[test]
fn on_a_shared_chat_channel_nobody_but_the_owner_stops_the_daemon_or_touches_its_tasks() {
    let world = owned(&format!(
        r#","channels":{ROSTER_OF_TWO},"heartbeat":{{"running":true,"intervalMs":1000}}"#
    ));
    let ask = |command, args: &[&str]| step_in("chat-222", command, args, "222", "telegram");
    let steps = [
        ask("daemon", &["stop"]),
        ask("daemon", &["start"]),
        ask("cancel", &["task_d1"]),
        // Reads stay open.
        ask("daemon", &[]),
    ]
    .join(",");
    let r = run(&world, &steps);
    assert!(r.calls("heartbeat.stop").is_empty() && r.calls("heartbeat.start").is_empty());
    assert!(r.calls("tm.cancel").is_empty());
    let first = &r.texts()[0];
    assert!(first.starts_with("Refused: ") && first.contains("may not control this instance"));
    has_all(&r.markdowns()[0], &["Daemon Status"]);
}

#[test]
fn a_guest_cannot_waive_a_campaigns_gdd_rows_in_either_language_and_the_single_owner_can() {
    let world = |roster| format!(r#"{{"channels":{roster},"campaign":{{"waive":true}}}}"#);
    let ask = |chat: &str, args: &[&str], user| step_in(chat, "campaign", args, user, "telegram");
    let steps = [
        ask("chat-222", &["waive", "fog-signal", "not", "needed"], "222"),
        ask(
            "chat-222",
            &["feragat", "fog-signal", "gerek", "yok"],
            "222",
        ),
    ]
    .join(",");
    let shared = run(&world(ROSTER_OF_TWO), &steps);
    assert!(shared.calls("campaign.waiveByCommand").is_empty());
    let first = &shared.texts()[0];
    assert!(first.starts_with("Refused: ") && first.contains("may not control this instance"));

    let single = run(
        &world(ROSTER_OF_ONE),
        &ask("chat-111", &["waive", "fog-signal", "not", "needed"], "111"),
    );
    assert_eq!(
        single.calls("campaign.waiveByCommand"),
        [r#"["chat-111","111","fog-signal","not needed"]"#]
    );
}

#[test]
fn a_single_user_setup_keeps_its_daemon_control_and_its_daemon_tasks() {
    let world = owned(&format!(
        r#","channels":{ROSTER_OF_ONE},"heartbeat":{{"running":true}}"#
    ));
    let ask = |command, args: &[&str]| step_in("chat-111", command, args, "111", "telegram");
    let r = run(
        &world,
        &[ask("daemon", &["stop"]), ask("cancel", &["task_d1"])].join(","),
    );
    assert_eq!(r.calls("heartbeat.stop").len(), 1);
    assert_eq!(r.calls("tm.cancel"), [r#"["task_d1",{"reason":"user"}]"#]);
    // With nothing wired (embedded use) the caller is the sole owner.
    let unwired = run(
        r#"{"heartbeat":{"running":true}}"#,
        &step_in("cli-local", "daemon", &["stop"], "cli-user", ""),
    );
    assert_eq!(unwired.calls("heartbeat.stop").len(), 1);
}

fn role_and_shared(
    authority: &Rc<dyn ChatInstanceAuthority>,
    channel: &str,
    user: &str,
) -> (String, bool) {
    let standing = authority
        .standing_of(&ChatCaller {
            chat_id: "c".to_owned(),
            user_id: Some(user.to_owned()),
            channel_type: (!channel.is_empty()).then(|| channel.to_owned()),
        })
        .unwrap();
    (standing.role.as_str().to_owned(), standing.facts.shared)
}

fn authority_of(env: &str) -> Rc<dyn ChatInstanceAuthority> {
    let env = sb_js::json::parse(env).unwrap();
    chat_instance_authority(chat_channel_access_from_config(&config_of(&env)), None)
}

#[test]
fn the_channels_standing_comes_from_their_own_allowlists() {
    let authority = authority_of(
        r#"{"ALLOWED_TELEGRAM_USER_IDS":"111","ALLOWED_DISCORD_USER_IDS":"d1","ALLOWED_DISCORD_ROLE_IDS":"role","ALLOWED_SLACK_USER_IDS":"U1","TEAMS_ALLOWED_USER_IDS":"t1,t2"}"#,
    );
    let of = |channel, user| role_and_shared(&authority, channel, user);
    assert_eq!(of("telegram", "111").0, "owner");
    assert_eq!(of("slack", "U1").0, "owner");
    // A role opens Discord to people nobody listed: shared, no owner.
    assert_eq!(of("discord", "d1"), ("guest".to_owned(), true));
    let discord = authority
        .standing_of(&ChatCaller {
            chat_id: "c".to_owned(),
            user_id: Some("d1".to_owned()),
            channel_type: Some("discord".to_owned()),
        })
        .unwrap();
    assert_eq!(discord.facts.owner_profile_id, None);
    assert!(of("teams", "t1").1);
    // The portal gates typed commands itself; the local CLI is the operator.
    assert_eq!(of("web", "p").0, "owner");
    assert_eq!(of("cli", "cli-user").0, "owner");
    assert_eq!(of("", "x").0, "unidentified");
}

// ---- one owner rule for every chat command and its plain-language form ----

const OWNER_TASK: &str = "task_owner";

/// The forms of each command. A new command does not compile until its forms are written down.
fn forms_of(command: TaskCommand) -> &'static [&'static [&'static str]] {
    match command {
        TaskCommand::Tasks
        | TaskCommand::Help
        | TaskCommand::Measure
        | TaskCommand::Guardian
        | TaskCommand::Retry
        | TaskCommand::Continue => &[&[]],
        TaskCommand::Agent => &[&[], &["status"]],
        TaskCommand::Status => &[&[], &[OWNER_TASK]],
        TaskCommand::Detail => &[&[OWNER_TASK]],
        TaskCommand::Cancel | TaskCommand::Pause | TaskCommand::Resume => &[&[], &[OWNER_TASK]],
        TaskCommand::Goal => &[&["list"], &["cancel", OWNER_TASK], &["build", "a", "level"]],
        TaskCommand::Daemon => &[
            &[],
            &["status"],
            &["triggers"],
            &["start"],
            &["stop"],
            &["restart"],
        ],
        TaskCommand::Autonomous => &[&[], &["status"], &["on", "168"], &["off"]],
        TaskCommand::Model => &[
            &[],
            &["list"],
            &["info"],
            &["openai"],
            &["pin", "openai"],
            &["unpin"],
            &["reset"],
            &["bias", "openai"],
            &["sabitle", "openai"],
        ],
        TaskCommand::Campaign => &[
            &[],
            &["cancel"],
            &["revive"],
            &["resume"],
            &["devam"],
            &["continue"],
        ],
        TaskCommand::Run => &[&["rm", "-rf", "build"]],
        TaskCommand::Routing => &[&[], &["info"], &["preset", "performance"]],
        TaskCommand::Token => &[&[], &["-1"], &["100000k"]],
        TaskCommand::Persona => &[
            &[],
            &["list"],
            &["switch", "formal"],
            &["create", "mine"],
            &["delete", "ownerstyle"],
            &["sil", "ownerstyle"],
        ],
        TaskCommand::Vault => &[&[], &["status"], &["init", "/tmp/elsewhere"], &["sync"]],
    }
}

/// Every form, and whether only the instance owner may use it.
fn forms() -> Vec<(TaskCommand, &'static [&'static str], CommandAuthorization)> {
    TaskCommand::ALL
        .iter()
        .flat_map(|&command| {
            forms_of(command).iter().map(move |&args| {
                let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
                (command, args, command_privilege(command, &owned))
            })
        })
        .collect()
}

fn owner_only() -> Vec<(TaskCommand, &'static [&'static str], CommandAuthorization)> {
    forms()
        .into_iter()
        .filter(|f| matches!(f.2, CommandAuthorization::OwnerOnly { .. }))
        .collect()
}

/// Every service the handler can reach, each recording any call made on it.
fn everything(standing: &str) -> String {
    let dir = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
    format!(
        r#"{{{standing},
 "tasks":[{{"id":"task_owner","chatId":"chat-111","userId":"111","title":"title of the owner's task","prompt":"secret prompt","result":"secret result","at":1}}],
 "providers":{{"active":{{"providerName":"openai","model":"m","isDefault":true,"selectionMode":"strada-preference-bias","executionPolicyNote":"n"}},"isAvailable":["openai"]}},
 "profiles":{{}},"soul":{{"active":"default","profiles":["default","formal","ownerstyle"],"custom":["ownerstyle"],"delete":true}},
 "artifacts":[],"heartbeat":{{"running":false,"policy":true}},"router":{{}},"budget":{{}},
 "checkpoint":{{"rows":[{{"taskId":"task_cp","chatId":"chat-222","stage":"budget_exceeded","touchedFiles":[],"lastUserMessage":"go","timestamp":1}}]}},
 "orchestrator":{{}},"vaults":{{}},"projectPath":"{dir}/no-such-project","channel":{{"confirm":"No"}},
 "campaign":{{"revive":false,"cancel":false,"waive":true,"gate":true}},"guardian":{{"snapshot":{{}},"throws":"not asked"}},
 "measurer":{{"throws":"not asked"}}}}"#
    )
}

fn shared_roster() -> String {
    everything(&format!(r#""channels":{ROSTER_OF_TWO}"#))
}

fn single_owner() -> String {
    everything(&format!(r#""channels":{ROSTER_OF_ONE}"#))
}

/// The operator named for a shared roster, from the environment.
fn named_operator() -> String {
    everything(r#""env":{"ALLOWED_TELEGRAM_USER_IDS":"111,222","TELEGRAM_OWNER_USER_IDS":"111"}"#)
}

fn typed(who: &str, command: TaskCommand, args: &[&str]) -> String {
    step_in(
        &format!("chat-{who}"),
        command.as_str(),
        args,
        who,
        "telegram",
    )
}

fn refusal_of_guest(r: &Run, tail: &str) -> bool {
    let said = r.replies();
    said.len() == 1
        && said[0].starts_with("Refused: guest identity 222 may not ")
        && said[0].contains(tail)
        && r.touched().is_empty()
}

fn refused(r: &Run) -> bool {
    r.replies().iter().any(|s| s.starts_with("Refused"))
}

#[test]
fn covers_every_privileged_command_the_model_names() {
    let mut privileged: Vec<&str> = owner_only().iter().map(|f| f.0.as_str()).collect();
    privileged.sort_unstable();
    privileged.dedup();
    assert_eq!(
        privileged,
        [
            "autonomous",
            "campaign",
            "daemon",
            "model",
            "persona",
            "routing",
            "run",
            "token",
            "vault"
        ]
    );
}

#[test]
fn refuses_every_owner_only_form_a_guest_types_before_it_touches_anything() {
    for (command, args, _) in owner_only() {
        let r = run(&shared_roster(), &typed("222", command, args));
        assert!(
            refusal_of_guest(&r, ""),
            "/{command} {args:?} touched {:?}, replied {:?}",
            r.touched(),
            r.replies()
        );
    }
}

#[test]
fn leaves_the_owner_of_a_single_user_roster_every_one_of_those_powers() {
    for (command, args, _) in owner_only() {
        let r = run(&single_owner(), &typed("111", command, args));
        assert!(!refused(&r), "/{command} {args:?}");
    }
}

#[test]
fn leaves_the_operator_named_for_a_shared_roster_every_one_of_those_powers_and_nobody_else() {
    for (command, args, _) in owner_only() {
        let owner = run(&named_operator(), &typed("111", command, args));
        assert!(!refused(&owner), "/{command} {args:?}");
        let guest = run(&named_operator(), &typed("222", command, args));
        assert!(
            refusal_of_guest(&guest, "only the instance owner 111 may"),
            "/{command} {args:?} touched {:?}, replied {:?}",
            guest.touched(),
            guest.replies()
        );
    }
}

#[test]
fn names_the_operator_on_every_roster_channel_a_role_or_open_admitted_one_included() {
    let authority = authority_of(
        r#"{"ALLOWED_DISCORD_ROLE_IDS":"role","DISCORD_OWNER_USER_IDS":"d-op","ALLOWED_SLACK_USER_IDS":"U1,U2","SLACK_OWNER_USER_IDS":"U2","TEAMS_ALLOW_OPEN_ACCESS":"true","TEAMS_OWNER_USER_IDS":"t-op, t-op2","ALLOWED_TELEGRAM_USER_IDS":"111,222"}"#,
    );
    let role = |channel, user| role_and_shared(&authority, channel, user).0;
    assert_eq!(
        [
            role("discord", "d-op"),
            role("discord", "someone-with-the-role")
        ],
        ["owner", "guest"]
    );
    assert_eq!(
        [role("slack", "U2"), role("slack", "U1")],
        ["owner", "guest"]
    );
    assert_eq!(
        [
            role("teams", "t-op"),
            role("teams", "t-op2"),
            role("teams", "anyone")
        ],
        ["owner", "owner", "guest"]
    );
    // Still shared: naming the operator does not make the others' traffic theirs.
    assert!(role_and_shared(&authority, "discord", "d-op").1);
    // Nobody named, nobody owns a shared roster.
    assert_eq!(role("telegram", "111"), "guest");
}

#[test]
fn keeps_a_guests_reads_and_own_traffic_forms_open_and_never_hands_it_the_owners_task() {
    for (command, args, privilege) in forms() {
        if matches!(privilege, CommandAuthorization::OwnerOnly { .. }) {
            continue;
        }
        let r = run(&shared_roster(), &typed("222", command, args));
        assert!(!refused(&r), "/{command} {args:?} refused");
        if matches!(privilege, CommandAuthorization::Task { .. }) {
            for call in ["tm.cancel", "tm.pauseTask", "tm.resumeTask"] {
                assert!(r.calls(call).is_empty(), "/{command} {args:?} → {call}");
            }
        }
        assert!(
            r.replies()
                .iter()
                .all(|s| !s.contains("secret") && !s.contains("owner's task")),
            "/{command} {args:?} revealed the task"
        );
    }
}

fn recover(chat: &str, said: &str, user: &str, channel: &str) -> String {
    format!(
        r#"{{"op":"recover","chat":"{chat}","text":"{said}","user":"{user}","channel":"{channel}"}}"#
    )
}

#[test]
fn refuses_a_guests_plain_language_budget_change_exactly_like_token() {
    let said = "I raised the budget to 100000k";
    let guest = run(
        &shared_roster(),
        &recover("chat-222", said, "222", "telegram"),
    );
    assert_eq!(
        guest.events("ret").iter().map(json).collect::<Vec<_>>(),
        ["true"]
    );
    assert!(guest.calls("budget.updateConfig").is_empty());
    assert!(
        guest
            .calls("orchestrator.continueFromCheckpoint")
            .is_empty()
    );
    assert!(
        guest.replies()[0]
            .starts_with("Refused: guest identity 222 may not change this instance's setup")
    );
    // The checkpoint of the owner's own chat.
    let owner = run(
        &single_owner().replace(r#""chatId":"chat-222""#, r#""chatId":"chat-111""#),
        &recover("chat-111", said, "111", "telegram"),
    );
    assert!(!owner.calls("budget.updateConfig").is_empty());
    assert!(
        !owner
            .calls("orchestrator.continueFromCheckpoint")
            .is_empty()
    );
}

/// The campaign layer's sentences ("kampanya devam") are not commands: the handler hands the
/// layer the rule.
#[test]
fn gives_the_campaign_layers_sentences_the_rule_its_commands_answer_to() {
    let ask = |who: &str, verb: &str| {
        format!(
            r#"{{"op":"campaignGate","chat":"chat-{who}","user":"{who}","channel":"telegram","command":"campaign","args":["{verb}"]}}"#
        )
    };
    let world = |roster| format!(r#"{{"channels":{roster},"campaign":{{"gate":true}}}}"#);
    let answers = |r: &Run| r.events("ret").iter().map(json).collect::<Vec<_>>();

    let guest = run(
        &world(ROSTER_OF_TWO),
        &[ask("222", "revive"), ask("222", "cancel")].join(","),
    );
    // A form the model leaves open stays open.
    assert_eq!(answers(&guest), ["true", "false"]);
    assert_eq!(guest.texts().len(), 1);
    assert!(guest.texts()[0].starts_with(
        "Refused: guest identity 222 may not control this instance \"/campaign revive\""
    ));

    let owner = run(&world(ROSTER_OF_ONE), &ask("111", "revive"));
    assert_eq!(answers(&owner), ["false"]);
    assert!(owner.replies().is_empty());
}

/// The refusal is the verdict and the notice a courtesy.
#[test]
fn keeps_a_refusal_whose_notice_cannot_be_delivered_without_throwing() {
    let world = format!(r#"{{"channels":{ROSTER_OF_TWO},"channel":{{"fail":["text"]}}}}"#);
    let r = run(
        &world,
        r#"{"op":"gate","chat":"chat-222","user":"222","channel":"telegram","command":"autonomous","args":["on"]}"#,
    );
    assert_eq!(
        r.events("ret").iter().map(json).collect::<Vec<_>>(),
        ["true"]
    );
    assert!(r.events("threw").is_empty());
}

/// The portal's identities: it answers for web callers only.
struct Portal(&'static str);

impl ChatStandingSource for Portal {
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<ChatInstanceStanding> {
        if caller.channel_type.as_deref() != Some("web") {
            return None;
        }
        Some(ChatInstanceStanding {
            facts: InstanceFacts {
                shared: true,
                owner_profile_id: Some(self.0.to_owned()),
            },
            role: if caller.user_id.as_deref() == Some(self.0) {
                InstanceRole::Owner
            } else {
                InstanceRole::Guest
            },
        })
    }
}

/// The portal gates only typed commands, so it is asked who a web caller is.
#[test]
fn asks_the_portal_who_a_web_caller_is() {
    let owner = "owner-profile";
    let standing = |role: &str| {
        format!(r#"{{"facts":{{"shared":true,"ownerProfileId":"{owner}"}},"role":"{role}"}}"#)
    };
    let source = format!(
        r#"{{"guest-profile":{},"{owner}":{}}}"#,
        standing("guest"),
        standing("owner")
    );
    let world = |chat: &str| {
        everything(&format!(r#""env":{{}},"source":{source}"#))
            .replace(r#""chatId":"chat-222""#, &format!(r#""chatId":"{chat}""#))
    };
    let guest = run(
        &world("ws-guest"),
        &recover("ws-guest", "budget 1k", "guest-profile", "web"),
    );
    assert!(guest.calls("budget.updateConfig").is_empty());
    assert!(guest.replies()[0].starts_with("Refused: guest identity guest-profile"));
    let owner = run(
        &world("ws-owner"),
        &recover("ws-owner", "budget 1k", owner, "web"),
    );
    assert!(!owner.calls("budget.updateConfig").is_empty());

    let config = config_of(&sb_js::json::parse("{}").unwrap());
    let authority = chat_instance_authority(
        chat_channel_access_from_config(&config),
        Some(Rc::new(Portal("owner-profile"))),
    );
    let role = |channel, user| role_and_shared(&authority, channel, user).0;
    assert_eq!(role("web", "guest-profile"), "guest");
    assert_eq!(role("web", "owner-profile"), "owner");
    // A gated channel the source does not answer for is the local operator.
    assert_eq!(role("cli", "cli-user"), "owner");
}
