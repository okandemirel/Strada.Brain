//! `fixtures/sb-agent/W8-AG1/misc.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use common::*;
use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::ag2::TestHooks;
use sb_agent::agents::orchestrator::{
    Orchestrator, SkillLoadVerdict, WorkerToolMetadata, build_user_content,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{MessageContent, UserContent};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_contracts::goals::types::GoalTree;
use sb_contracts::skills::types::SkillStatus;
use sb_contracts::types::index::ImageSource;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Outcome, TempDir};

fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

#[test]
fn the_recorded_members_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/misc.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG1/misc.json");
    let cases = sb_replay::load(&fixture).unwrap();
    let report = sb_replay::replay(&cases, |case| {
        let (op, input) = (case.op.clone(), case.input.clone());
        Outcome::Ok(
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                match op.as_str() {
                    "content" => content(input),
                    "skill" => skill(input).await,
                    "settle" => settle(input),
                    "routing" => routing(),
                    "paths" => paths(),
                    other => panic!("unknown op {other}"),
                }
            })
            .unwrap(),
        )
    });
    assert!(report.failed == 0, "{report}");
}

fn content_value(content: &MessageContent) -> Value {
    match content {
        MessageContent::Text { text } => obj(vec![
            ("type", s("text")),
            ("text", Value::String(text.clone())),
        ]),
        MessageContent::Image { source } => {
            let source = match source {
                ImageSource::Base64 { media_type, data } => obj(vec![
                    ("type", s("base64")),
                    ("media_type", s(media_type)),
                    ("data", s(data)),
                ]),
                ImageSource::Url { url } => obj(vec![("type", s("url")), ("url", s(url))]),
            };
            obj(vec![("type", s("image")), ("source", source)])
        }
        other => panic!("content {other:?}"),
    }
}

fn attachment(v: &Value) -> Attachment {
    // The one payload the script uses: the PNG signature.
    let data = v.get("data").and_then(|d| text(d, "$bytes")).map(|b64| {
        assert_eq!(b64, "iVBORw0KGgo=");
        b"\x89PNG\r\n\x1a\n".to_vec()
    });
    Attachment {
        r#type: AttachmentType::parse(&text(v, "type").unwrap()).unwrap(),
        name: text(v, "name").unwrap(),
        url: text(v, "url"),
        data,
        mime_type: text(v, "mimeType"),
        size: v.get("size").and_then(Value::as_number),
    }
}

fn content(input: Value) -> Value {
    let attachments: Option<Vec<Attachment>> = input
        .get("attachments")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(attachment).collect());
    let typed = input.get("text").and_then(Value::as_str).cloned().unwrap();
    let built = build_user_content(
        &typed,
        attachments.as_deref(),
        truthy(&input, "supportsVision"),
    );
    match built {
        UserContent::Text(text) => Value::String(text),
        UserContent::Blocks(blocks) => array(blocks.iter().map(content_value).collect()),
    }
}

/// `registerTool` of the second half, for a tool with no metadata of its own.
fn registering() -> TestHooks {
    TestHooks {
        register_tool: Some(Rc::new(|o: &Orchestrator, tool, _| {
            o.put_tool_for_tests(tool, WorkerToolMetadata::default());
            Ok(())
        })),
        ..TestHooks::default()
    }
}

async fn skill(input: Value) -> Value {
    let made: Rc<RefCell<LinkedHashMap<String, Rc<dyn ITool>>>> = Rc::default();
    let of = {
        let made = made.clone();
        move |key: &str| -> Rc<dyn ITool> {
            made.borrow_mut()
                .entry(key.to_owned())
                .or_insert_with(|| {
                    Tool::of(&obj(vec![
                        ("name", s(key.split_once('#').unwrap().0)),
                        ("description", s(key)),
                        (
                            "inputSchema",
                            obj(vec![
                                ("type", s("object")),
                                ("properties", Value::Object(Object::new())),
                            ]),
                        ),
                    ]))
                })
                .clone()
        }
    };
    let asked = Rc::new(RefCell::new(Vec::new()));
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        vec![of("grep#1"), of("held#1")],
        Rc::default(),
        "/project",
    );
    opts.test_hooks = registering();
    let (seen, spec, tools) = (asked.clone(), input.clone(), of.clone());
    opts.on_skill_created = Some(Rc::new(move |path: String| {
        seen.borrow_mut().push(s(&path));
        let out =
            match text(&spec, "throws") {
                Some(message) => Err(AppError::new(message)),
                None => Ok(spec.get("verdict").filter(|v| **v != Value::Null).map(|v| {
                    SkillLoadVerdict {
                        status: if text(v, "status").unwrap() == "gated" {
                            SkillStatus::Gated
                        } else {
                            SkillStatus::Active
                        },
                        path: text(v, "path").unwrap(),
                        gate_reason: text(v, "gateReason"),
                        tools: v.get("tools").and_then(Value::as_array).map(|list| {
                            list.iter()
                                .map(|k| tools(&k.as_str().unwrap().to_string_lossy()))
                                .collect()
                        }),
                    }
                })),
            };
        Box::pin(std::future::ready(out))
    }));
    let o = Orchestrator::new(opts).unwrap();
    let (verdict, thrown) = match o.clone().hot_load_skill("/skills/x".to_owned()).await {
        Ok(Some(verdict)) => {
            let mut out = Object::new();
            out.insert("status", verdict.status.as_str());
            out.insert("path", verdict.path.as_str());
            if let Some(reason) = verdict.gate_reason {
                out.insert("gateReason", reason.as_str());
            }
            if let Some(tools) = verdict.tools {
                out.insert("tools", strings(tools.iter().map(|t| t.description())));
            }
            (Value::Object(out), Value::Null)
        }
        Ok(None) => (Value::Null, Value::Null),
        Err(error) => (Value::Null, s(&error.message())),
    };
    let asked = asked.borrow().clone();
    obj(vec![
        ("asked", array(asked)),
        ("thrown", thrown),
        ("verdict", verdict),
        ("held", strings(o.tool_descriptions_for_tests())),
    ])
}

fn settle(input: Value) -> Value {
    let dir = TempDir::new().unwrap();
    let db = sb_sqlite::Db::spawn().unwrap();
    let mut storage = GoalStorage::new(db, format!("{}/goals.db", dir.path()));
    let tree = GoalTree {
        root_id: "root-1".to_owned(),
        session_id: "scope-1".to_owned(),
        task_description: JsString::from("a goal"),
        nodes: [].into_iter().collect(),
        created_at: 1.0,
        plan_summary: None,
    };
    let broken = truthy(&input, "broken");
    if !broken {
        storage.initialize().unwrap();
        storage.upsert_tree(&tree, Some("executing")).unwrap();
    }
    let storage = Rc::new(storage);
    let o = plain();
    o.put_goal_tree_for_tests("scope-1", tree);
    if !truthy(&input, "noStorage") {
        o.set_goal_storage(storage.clone());
    }
    mark();
    o.settle_goal_tree(
        &text(&input, "scope").unwrap(),
        &text(&input, "status").unwrap(),
    )
    .unwrap();
    let status = if broken {
        Value::Null
    } else {
        let held = storage.get_tree_status("root-1").unwrap().unwrap();
        Value::String(held)
    };
    let lines = logs();
    let lines = lines
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l.as_str().unwrap().to_string_lossy().starts_with("warn"))
        .cloned()
        .collect();
    obj(vec![("status", status), ("logs", array(lines))])
}

fn routing() -> Value {
    let o = plain();
    let remember = |chat: usize, user: usize| {
        o.remember_routing(
            &format!("chat-{chat}"),
            &IncomingMessage {
                channel_type: ChannelType::from("web"),
                chat_id: format!("chat-{chat}"),
                conversation_id: None,
                monitor_scope: None,
                user_id: format!("u-{user}"),
                text: JsString::new(),
                attachments: None,
                reply_to: None,
                reply_token: None,
                timestamp: 0.0,
            },
        );
    };
    for i in 0..1000 {
        remember(i, i);
    }
    remember(1, 7);
    remember(1000, 1000);
    remember(1001, 1001);
    let keys = o.routed_chats_for_tests();
    obj(vec![
        ("size", Value::from(keys.len() as f64)),
        ("first", strings(keys.iter().take(3).cloned())),
        (
            "last",
            strings(keys.iter().skip(keys.len().saturating_sub(3)).cloned()),
        ),
    ])
}

fn paths() -> Value {
    let store = Rc::default();
    let build = |store| {
        let mut opts = options(
            Rc::new(Providers(Scripted::silent())),
            Vec::new(),
            Rc::default(),
            "/project",
        );
        opts.authorized_paths_store = Some(store);
        Orchestrator::new(opts).unwrap()
    };
    let a = build(Rc::clone(&store));
    let b = build(store);
    a.seed_user_authorized_paths("chat-1", &["/srv/a".to_owned()]);
    b.seed_user_authorized_paths("chat-1", &["/srv/b".to_owned(), "/srv/a".to_owned()]);
    array(vec![
        strings(a.user_authorized_paths_snapshot("chat-1")),
        strings(b.user_authorized_paths_snapshot("chat-1")),
        strings(a.user_authorized_paths_snapshot("chat-2")),
    ])
}
