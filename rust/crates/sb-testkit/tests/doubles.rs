//! A consumer of every double through the traits of the ported crates, as later units use them.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, billed_stream_or_chat_text,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::StopReason;
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, ProviderCallOptions, supports_streaming,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::vault::vault_interface::IVault;
use sb_js::json::Object;
use sb_net::net::{Fetch, RequestInit};
use sb_replay::TempDir;
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorStore};
use sb_security::security::browser_security::FetchBody;
use sb_security::security::host_validation::reject_disallowed_host;
use sb_testkit::dashboard::test_support::mock_http::{create_mock_res, response_json};
use sb_testkit::spy::Spy;
use sb_testkit::test_helpers::{
    ResponseOverrides, ToolResultOverrides, create_fake_embedding, create_fake_vault,
    create_fake_vector_store, create_mock_channel, create_mock_provider, create_mock_tool,
    create_temp_dir_tracker, create_tool_context, with_temp_dir,
};
use sb_testkit::tests::helpers::campaign_billing_assertions::{
    BilledCall, expect_billed_as_campaign_work,
};
use sb_testkit::tests::helpers::decoy_home::new_decoy_home;
use sb_testkit::tests::helpers::local_fixtures::{
    LOCAL_FIXTURES_DIR, local_fixture_path_in, repo_root,
};
use sb_testkit::tests::helpers::mock_channel::{
    MockChannelOverrides, create_mock_telegram_channel,
};
use sb_testkit::tests::helpers::mock_provider::{
    MockAiProvider, MockProviderConfig, MockResponse, PartialResponse,
    create_mock_provider as create_scripted, create_mock_tool_call,
};
use sb_testkit::tests::helpers::probe_endpoint::{FakeReply, fake_probe_endpoint};
use sb_testkit::tests::helpers::usage_ledger_harness::{
    ScriptedReply, install_usage_ledger_harness, scripted_provider, usage,
};

#[test]
fn every_double_goes_where_the_trait_of_the_ported_crate_is_wanted() {
    sb_rt::run(async {
        let providers: [Rc<dyn IAIProvider>; 2] = [
            create_scripted(MockProviderConfig::default()),
            Rc::new(create_mock_provider(ResponseOverrides::default())),
        ];
        assert!(supports_streaming(providers[0].clone()).is_some());
        assert!(supports_streaming(providers[1].clone()).is_none());

        let adapters: [Rc<dyn IChannelAdapter>; 2] = [
            create_mock_telegram_channel(MockChannelOverrides::default()),
            Rc::new(create_mock_channel()),
        ];
        for adapter in &adapters {
            adapter.send_text("c", &"t".into()).await.unwrap();
            assert_eq!(adapter.claims_chat_id("c"), None);
        }
        assert!(adapters[0].streaming().is_some());
        assert!(adapters[1].streaming().is_none());

        let tool: Rc<dyn ITool> = Rc::new(create_mock_tool("t", ToolResultOverrides::default()));
        let done = tool
            .execute(Object::new(), create_tool_context())
            .await
            .unwrap();
        assert_eq!(done.content, "t result");
        let vault: Rc<dyn IVault> = Rc::new(create_fake_vault());
        assert_eq!(vault.stats().await.unwrap().file_count, 1.0);
        let embedding: Rc<dyn EmbeddingProvider> = Rc::new(create_fake_embedding());
        assert_eq!(embedding.embed(vec!["a".into()]).await.unwrap().len(), 1);
        let store: Rc<dyn VectorStore> = Rc::new(create_fake_vector_store(None));
        assert_eq!(store.semantic(), Some(true));

        let call = create_mock_tool_call("i", "n", Object::new());
        assert_eq!(call.name, "n");
    })
    .unwrap();
}

#[test]
fn the_ledger_harness_takes_what_a_billed_call_of_a_scripted_provider_costs() {
    let logs = TempDir::new().unwrap();
    sb_log::logger::create_logger("error", &logs.join("t.log")).unwrap();
    sb_rt::run(async {
        let harness = install_usage_ledger_harness().unwrap();
        let replies = vec![ScriptedReply::Reply {
            text: "r".into(),
            usage: Some(usage(1000.0, 200.0)),
        }];
        let chatting: Rc<dyn IAIProvider> =
            Rc::new(scripted_provider("claude", replies.clone(), false));
        let streaming: Rc<dyn IAIProvider> = Rc::new(scripted_provider("claude", replies, true));
        assert!(supports_streaming(chatting.clone()).is_none());
        assert!(supports_streaming(streaming.clone()).is_some());
        for provider in [chatting, streaming] {
            let billing = ProviderCallBilling::Ownerless(OwnerlessBilling {
                purpose: "plan".to_owned(),
                ownerless: BudgetSource::Chat,
                campaign_id: None,
                served: None,
            });
            billed_stream_or_chat_text(provider, billing, "s".into(), "m".into(), None, None)
                .await
                .unwrap();
        }
        let one = BilledCall {
            input_tokens: 1000.0,
            output_tokens: 200.0,
        };
        expect_billed_as_campaign_work(&harness, "plan", "claude", &[one, one]);
        harness.uninstall();
    })
    .unwrap();
}

#[test]
fn a_reprogrammed_spy_answers_once_first_and_counts_the_order_across_spies() {
    let first: Spy<(u8,), u8> = Spy::new(|(n,)| *n);
    let second: Spy<(), u8> = Spy::new(|()| 0);
    first.mock_return_value_once(7);
    first.mock_return_value_once(8);
    second.call(());
    assert_eq!(
        [first.call((1,)), first.call((2,)), first.call((3,))],
        [7, 8, 3]
    );
    assert_eq!(first.calls(), vec![(1,), (2,), (3,)]);
    assert!(second.invocation_call_order()[0] < first.invocation_call_order()[0]);
    first.mock_clear();
    assert_eq!(first.call_count(), 0);
}

#[test]
fn a_rejected_incoming_handler_reaches_the_caller() {
    sb_rt::run(async {
        let channel = create_mock_telegram_channel(MockChannelOverrides::default());
        let heard: Rc<RefCell<Vec<f64>>> = Rc::default();
        let log = heard.clone();
        let handler: MessageHandler = Rc::new(move |message| {
            log.borrow_mut().push(message.timestamp);
            Box::pin(async { Err(AppError::new("no")) })
        });
        channel.on_message(handler);
        let error = channel
            .simulate_incoming_message("c", &"t".into(), None, None, None)
            .await
            .unwrap_err();
        assert_eq!(error.message, "no");
        assert_eq!(heard.borrow().len(), 1);
    })
    .unwrap();
}

#[test]
fn a_host_refusal_is_written_onto_the_mock_response() {
    let res = create_mock_res();
    reject_disallowed_host(&mut &*res, Object::new());
    assert_eq!(res.status_code(), 403);
    assert_eq!(res.end.call_count(), 1);
    let body = response_json(&res).unwrap();
    assert_eq!(
        body.get("error").and_then(|v| v.as_str()).cloned(),
        Some("Host not allowed".into())
    );
}

#[test]
fn a_temporary_directory_is_removed_also_when_the_body_fails() {
    sb_rt::run(async {
        let seen: Rc<RefCell<String>> = Rc::default();
        let log = seen.clone();
        let outcome = with_temp_dir::<AppError, _>(move |dir| {
            log.borrow_mut().clone_from(&dir);
            std::fs::write(format!("{dir}/f"), "x").unwrap();
            Box::pin(async { Err(AppError::new("body failed")) })
        })
        .await;
        assert_eq!(outcome.unwrap_err().to_string(), "body failed");
        let dir = seen.borrow().clone();
        assert!(dir.contains("strada-test-"), "{dir}");
        assert!(!std::path::Path::new(&dir).exists());
    })
    .unwrap();
}

#[test]
fn a_tracker_removes_what_it_made_and_forgets_it() {
    let tracker = create_temp_dir_tracker(None);
    let one = tracker.make_dir(None).unwrap();
    let two = tracker.make_dir(Some("other-")).unwrap();
    assert!(one.contains("strada-test-") && two.contains("other-"));
    assert_eq!(two.rsplit('-').next().unwrap().chars().count(), 6);
    tracker.cleanup().unwrap();
    tracker.cleanup().unwrap();
    assert!(!std::path::Path::new(&one).exists() && !std::path::Path::new(&two).exists());
}

#[test]
fn a_decoy_home_is_canonical_and_under_user_home() {
    let root = TempDir::new().unwrap();
    let home = new_decoy_home(&root.path()).unwrap();
    let under = sb_js::path::join(&[&root.path(), "user-home", "file-"]);
    assert!(home.starts_with(&under), "{home}");
    assert_eq!(
        sb_log::node_fs::canonicalize(&home)
            .unwrap()
            .to_string_lossy(),
        home
    );
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
}

fn capped(max_tokens: f64) -> Option<ProviderCallOptions> {
    Some(ProviderCallOptions {
        max_tokens: Some(max_tokens),
        ..ProviderCallOptions::default()
    })
}

#[test]
fn a_chat_that_is_a_spy_sees_the_options_and_may_answer_late_or_never() {
    sb_rt::run(async {
        sb_rt::use_virtual_time();
        let provider = Rc::new(create_mock_provider(ResponseOverrides::default()));
        provider
            .chat(&"s".into(), Vec::new(), Vec::new(), capped(7.0))
            .await
            .unwrap();
        provider
            .chat(&"s".into(), Vec::new(), Vec::new(), None)
            .await
            .unwrap();
        let given: Vec<_> = provider
            .chat
            .calls()
            .into_iter()
            .map(|(_, _, _, options)| options.map(|o| o.max_tokens))
            .collect();
        assert_eq!(given, vec![Some(Some(7.0)), None]);

        provider.chat.mock_implementation_once(|_| {
            Box::pin(async {
                sb_rt::sleep(80.0).await;
                Err(AppError::new("late"))
            })
        });
        let before = sb_rt::date_now();
        let late = provider
            .chat(&"s".into(), Vec::new(), Vec::new(), None)
            .await;
        assert_eq!(late.unwrap_err().message, "late");
        assert!(sb_rt::date_now() - before >= 80.0);

        provider
            .chat
            .mock_implementation(|_| Box::pin(std::future::pending()));
        let hanging = provider.clone();
        let answered = sb_rt::start(async move {
            hanging
                .chat(&"s".into(), Vec::new(), Vec::new(), None)
                .await
                .is_ok()
        });
        sb_rt::sleep(10_000.0).await;
        assert!(!answered.is_settled());
        assert_eq!(provider.chat.call_count(), 4);
    })
    .unwrap();
}

#[test]
fn a_scripted_provider_and_a_channel_record_the_options_they_were_given() {
    sb_rt::run(async {
        let reply = ScriptedReply::Reply {
            text: "r".into(),
            usage: None,
        };
        let chatting = scripted_provider("a", vec![reply.clone()], false);
        chatting
            .chat(&"s".into(), Vec::new(), Vec::new(), capped(3.0))
            .await
            .unwrap();
        let options = chatting.chat.calls().remove(0).3;
        assert_eq!(options.unwrap().max_tokens, Some(3.0));

        let streaming: Rc<_> = Rc::new(scripted_provider("b", vec![reply], true));
        let stream = supports_streaming(streaming.clone()).unwrap();
        stream
            .chat_stream(
                &"s".into(),
                Vec::new(),
                Vec::new(),
                Rc::new(|_| ()),
                capped(4.0),
            )
            .await
            .unwrap();
        let options = streaming.chat_stream.as_ref().unwrap().calls().remove(0).4;
        assert_eq!(options.unwrap().max_tokens, Some(4.0));

        let channel = create_mock_channel();
        let options = Some(SendMarkdownOptions::default());
        channel
            .send_markdown("c", &"m".into(), options.clone())
            .await
            .unwrap();
        assert_eq!(
            channel.send_markdown.calls(),
            vec![("c".to_owned(), "m".into(), options)]
        );
    })
    .unwrap();
}

#[test]
fn a_vault_and_a_scripted_channel_wait_for_what_their_spies_promise() {
    sb_rt::run(async {
        sb_rt::use_virtual_time();
        let vault = create_fake_vault();
        let gate = sb_rt::Task::<()>::pending();
        let opened = gate.clone();
        vault.init.mock_implementation(move |()| {
            let gate = gate.clone();
            Box::pin(async move {
                gate.await;
                Ok(())
            })
        });
        let vault = Rc::new(vault);
        let init = sb_rt::start({
            let vault = vault.clone();
            async move { vault.init().await.is_ok() }
        });
        sb_rt::sleep(50.0).await;
        assert!(!init.is_settled());
        opened.settle(());
        assert!(init.await);

        let channel = create_mock_telegram_channel(MockChannelOverrides::default());
        channel.send_text_spy.mock_implementation(|_| {
            Box::pin(async {
                sb_rt::sleep(30.0).await;
                Ok(())
            })
        });
        let before = sb_rt::date_now();
        channel.send_text("c", &"t".into()).await.unwrap();
        assert!(sb_rt::date_now() - before >= 30.0);
        assert_eq!(channel.sent_messages().len(), 1);
    })
    .unwrap();
}

#[test]
fn a_handler_that_clears_the_handlers_is_followed_by_the_ones_it_registers() {
    sb_rt::run(async {
        let provider = create_scripted(MockProviderConfig::default());
        let own: std::rc::Weak<MockAiProvider> = Rc::downgrade(&provider);
        provider.register_response_handler("a", move |_| {
            let provider = own.upgrade().unwrap();
            provider.clear();
            provider.register_response_handler("b", |_| {
                Ok(Some(PartialResponse::text("from b").over(MockResponse {
                    text: "".into(),
                    tool_calls: Vec::new(),
                    stop_reason: StopReason::EndTurn,
                    usage: usage(1.0, 1.0),
                })))
            });
            Ok(None)
        });
        let answer = provider
            .chat(&"s".into(), Vec::new(), Vec::new(), None)
            .await
            .unwrap();
        assert_eq!(answer.text, "from b");
    })
    .unwrap();
}

#[test]
fn a_reprogrammed_response_writes_nothing() {
    let res = create_mock_res();
    res.write_head.mock_implementation(|_| ());
    res.end.mock_implementation_once(|_| ());
    let mut headers = Object::new();
    headers.insert("a", "1");
    res.write_head(500, Some(headers));
    res.end(Some(&"x".into()));
    assert_eq!((res.status_code(), res.headers().len()), (0, 0));
    assert_eq!(res.body(), "");
    assert_eq!((res.write_head.call_count(), res.end.call_count()), (1, 1));
    res.end(Some(&"y".into()));
    assert_eq!(res.body(), "y");
}

#[test]
fn a_probe_status_is_read_as_an_unsigned_short() {
    sb_rt::run(async {
        for (status, read) in [
            (65_936.0, Some(400.0)),
            (400.9, Some(400.0)),
            (599.5, Some(599.0)),
            (f64::INFINITY, None),
        ] {
            let endpoint = fake_probe_endpoint(Some(Rc::new(move |_, _| {
                Some(FakeReply {
                    status: Some(status),
                    ..FakeReply::default()
                })
            })));
            let init = RequestInit {
                method: None,
                headers: Vec::new(),
                body: Some(FetchBody::Text(r#"{"messages":[]}"#.to_owned())),
                signal: None,
                manual_redirect: false,
            };
            let answer = endpoint.fetch("https://endpoint.invalid", init).await;
            assert_eq!(answer.ok().map(|r| r.status), read, "{status}");
        }
    })
    .unwrap();
}

#[test]
fn a_file_in_the_place_of_a_temporary_directory_is_removed_too() {
    let tracker = create_temp_dir_tracker(None);
    let dir = tracker.make_dir(None).unwrap();
    std::fs::remove_dir(&dir).unwrap();
    std::fs::write(&dir, "x").unwrap();
    tracker.cleanup().unwrap();
    assert!(!std::path::Path::new(&dir).exists());
}

fn git(at: &str, args: &[&str]) {
    let done = Command::new("git")
        .args([
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(at)
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
}

#[test]
fn a_fixture_is_found_in_the_checkout_and_in_the_main_checkout_of_a_worktree() {
    assert!(
        std::path::Path::new(&repo_root())
            .join("rust/crates/sb-testkit")
            .is_dir()
    );
    let root = TempDir::new().unwrap();
    let main = root.join("main");
    let linked = root.join("linked");
    std::fs::create_dir_all(format!("{main}/{LOCAL_FIXTURES_DIR}")).unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "c"]);
    git(&main, &["worktree", "add", "-q", "--detach", &linked]);
    std::fs::write(format!("{main}/{LOCAL_FIXTURES_DIR}/run.json"), "{}").unwrap();
    let in_main = sb_js::path::join(&[&main, LOCAL_FIXTURES_DIR, "run.json"]);
    assert_eq!(
        local_fixture_path_in(&main, "run.json"),
        Some(in_main.clone())
    );
    assert_eq!(local_fixture_path_in(&linked, "run.json"), Some(in_main));
    assert_eq!(local_fixture_path_in(&linked, "absent.json"), None);
    std::fs::create_dir_all(format!("{linked}/{LOCAL_FIXTURES_DIR}")).unwrap();
    std::fs::write(format!("{linked}/{LOCAL_FIXTURES_DIR}/run.json"), "{}").unwrap();
    assert_eq!(
        local_fixture_path_in(&linked, "run.json"),
        Some(sb_js::path::join(&[
            &linked,
            LOCAL_FIXTURES_DIR,
            "run.json",
        ]))
    );
}
