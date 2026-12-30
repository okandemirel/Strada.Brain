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
use sb_contracts::agents::providers::provider_interface::{IAIProvider, supports_streaming};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelReceiver, MessageHandler};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::vault::vault_interface::IVault;
use sb_js::json::Object;
use sb_replay::TempDir;
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorStore};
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
    MockProviderConfig, create_mock_provider as create_scripted, create_mock_tool_call,
};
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
    assert!(home.starts_with(&root.join("user-home/file-")), "{home}");
    assert_eq!(
        std::fs::canonicalize(&home).unwrap().to_string_lossy(),
        home
    );
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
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
    let in_main = format!("{main}/{LOCAL_FIXTURES_DIR}/run.json");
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
        Some(format!("{linked}/{LOCAL_FIXTURES_DIR}/run.json"))
    );
}
