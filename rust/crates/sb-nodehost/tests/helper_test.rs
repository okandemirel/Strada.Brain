//! What the helper process adds: a call it was carrying when it went could not run, a caller's
//! abort reaches the code in it, and what skills print is not part of the protocol.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/strada.rs"]
mod strada;

use std::rc::Rc;

use common::{TempDir, context, helper};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Object;
use sb_nodehost::agents::plugins::plugin_loader::PluginLoader;
use sb_nodehost::core::strada_mcp_tool_loader::{StradaMcpRuntime, StradaModules};
use sb_nodehost::helper::{Helper, HelperPlugins, HelperStradaModules, LOST_MESSAGE};
use sb_rt::{AbortController, AbortReason, sleep, start};

const PLUGIN: &str = r#"
const tool = (name, execute) => ({
  name, description: name, inputSchema: { type: "object", properties: {} }, execute,
});
let calls = 0;
export const tools = [
  tool("count", async () => ({ content: String(++calls) })),
  tool("hang", () => new Promise(() => {})),
  tool("die", async () => process.kill(process.pid, "SIGKILL")),
  tool("cancellable", (_input, context) => new Promise((done) => {
    if (context.signal.aborted) return done({ content: "aborted before" });
    context.signal.addEventListener("abort", () => done({ content: "aborted during" }));
  })),
  tool("noisy", async () => {
    console.log("a skill prints");
    process.stdout.write("\u0000\u0000\u0000\u0005 and more\n");
    return { content: "quiet" };
  }),
  tool("thrower", async () => { throw new Error("it broke"); }),
  tool("odd_thrower", async () => { throw Object.create(null); }),
];
"#;

async fn load(temp: &TempDir, helper: Helper) -> Vec<Rc<dyn ITool>> {
    temp.write(
        "plugins/probe/plugin.json",
        r#"{"name":"probe","version":"1.0.0","description":"d","entry":"index.mjs"}"#,
    );
    temp.write("plugins/probe/index.mjs", PLUGIN);
    PluginLoader::new(&[&temp.at("plugins")], Rc::new(HelperPlugins(helper)))
        .load_all()
        .await
        .unwrap()
}

fn find(tools: &[Rc<dyn ITool>], name: &str) -> Rc<dyn ITool> {
    let full = format!("plugin_probe_{name}");
    tools.iter().find(|t| t.name() == full).unwrap().clone()
}

/// The content, or the error's message.
async fn call(tool: Rc<dyn ITool>, context: ToolContext) -> Result<String, String> {
    tool.execute(Object::new(), context)
        .await
        .map(|r| r.content.to_string_lossy())
        .map_err(|e| e.message)
}

/// Waits, for as long as a loaded machine may need, until `reached`.
async fn until(mut reached: impl AsyncFnMut() -> bool) {
    for _ in 0..600 {
        if reached().await {
            return;
        }
        sleep(50.0).await;
    }
    panic!("not reached in half a minute");
}

/// Until the helper after a lost one answers the plugin's calls.
async fn answering_again(tools: &[Rc<dyn ITool>]) {
    until(async || {
        let answer = call(find(tools, "thrower"), context()).await;
        answer != Err(LOST_MESSAGE.to_owned())
    })
    .await;
}

fn run(case: impl AsyncFnOnce(TempDir, Helper) + 'static) {
    let temp = TempDir::new("helper");
    sb_rt::run(async move {
        let helper = helper();
        case(temp, helper.clone()).await;
        helper.stop();
    })
    .unwrap();
}

#[test]
fn a_call_in_flight_when_the_helper_dies_could_not_run_and_a_new_helper_takes_over() {
    run(async |temp, helper| {
        let tools = load(&temp, helper.clone()).await;
        assert_eq!(
            call(find(&tools, "count"), context()).await,
            Ok("1".to_owned())
        );
        let first = helper.pid();
        let hung = start(call(find(&tools, "hang"), context()));
        let died = call(find(&tools, "die"), context()).await;
        assert_eq!(died, Err(LOST_MESSAGE.to_owned()));
        assert_eq!(hung.await, Err(LOST_MESSAGE.to_owned()));
        // Still waiting out the delay.
        let early = call(find(&tools, "count"), context()).await;
        assert_eq!(early, Err(LOST_MESSAGE.to_owned()));
        answering_again(&tools).await;
        // A new process, holding the same plugin: its module starts over.
        assert_eq!(
            call(find(&tools, "count"), context()).await,
            Ok("1".to_owned())
        );
        assert_ne!(helper.pid(), first);
    });
}

#[test]
fn an_abort_reaches_the_tool_while_it_runs_and_before_it_starts() {
    run(async |temp, helper| {
        let tools = load(&temp, helper).await;
        for (abort_first, expected) in [(false, "aborted during"), (true, "aborted before")] {
            let controller = AbortController::new();
            let context = ToolContext {
                signal: Some(controller.signal().clone()),
                ..context()
            };
            if abort_first {
                controller.abort(AbortReason::Aborted);
            }
            let running = start(call(find(&tools, "cancellable"), context));
            if !abort_first {
                sleep(100.0).await;
                assert!(!running.is_settled());
                controller.abort(AbortReason::Aborted);
            }
            assert_eq!(running.await, Ok(expected.to_owned()));
        }
    });
}

#[test]
fn what_a_tool_prints_is_not_read_as_protocol_and_what_it_throws_is_its_message() {
    run(async |temp, helper| {
        let tools = load(&temp, helper).await;
        let noisy = call(find(&tools, "noisy"), context()).await;
        assert_eq!(noisy, Ok("quiet".to_owned()));
        let thrown = call(find(&tools, "thrower"), context()).await;
        assert_eq!(thrown, Err("it broke".to_owned()));
    });
}

#[test]
fn a_call_in_flight_when_the_helper_is_stopped_could_not_run() {
    run(async |temp, helper| {
        let tools = load(&temp, helper.clone()).await;
        let hung = start(call(find(&tools, "hang"), context()));
        sleep(50.0).await;
        helper.stop();
        sleep(50.0).await;
        assert_eq!(hung.peek(), Some(Err(LOST_MESSAGE.to_owned())));
        let late = call(find(&tools, "count"), context()).await;
        assert_eq!(late, Err(LOST_MESSAGE.to_owned()));
    });
}

#[test]
fn a_helper_that_does_not_start_again_is_tried_later_and_then_holds_the_plugins() {
    let temp = TempDir::new("helper-gone");
    sb_rt::run(async move {
        // While its working directory is missing the process cannot start.
        let mut spec = common::helper_spec();
        let folder = temp.dir("cwd");
        spec.cwd = Some(folder.clone());
        let helper = Helper::new(spec);
        let tools = load(&temp, helper.clone()).await;
        let died = call(find(&tools, "die"), context()).await;
        assert_eq!(died, Err(LOST_MESSAGE.to_owned()));
        // Once the process is gone: Windows removes no folder a process is in.
        std::fs::remove_dir(&folder).unwrap();
        // The first attempt, after 500 ms, finds no folder.
        sleep(800.0).await;
        let down = call(find(&tools, "count"), context()).await;
        assert_eq!(down, Err(LOST_MESSAGE.to_owned()));
        std::fs::create_dir(&folder).unwrap();
        let mut answer = Err(String::new());
        for _ in 0..50 {
            sleep(100.0).await;
            answer = call(find(&tools, "count"), context()).await;
            if answer.is_ok() {
                break;
            }
        }
        assert_eq!(answer, Ok("1".to_owned()));
        helper.stop();
    })
    .unwrap();
}

#[test]
fn loading_everything_again_blocks_nothing() {
    run(async |temp, helper| {
        let slow = "globalThis.again = await new Promise((done) => setTimeout(done, 1500));\n";
        let tools = load(&temp, helper).await;
        temp.write("plugins/probe/index.mjs", &format!("{slow}{PLUGIN}"));
        let died = call(find(&tools, "die"), context()).await;
        assert_eq!(died, Err(LOST_MESSAGE.to_owned()));
        let mut longest: f64 = 0.0;
        let mut answer = Err(String::new());
        for _ in 0..400 {
            let before = sb_rt::date_now();
            sleep(20.0).await;
            answer = call(find(&tools, "count"), context()).await;
            longest = longest.max(sb_rt::date_now() - before);
            if answer.is_ok() {
                break;
            }
            // Not yet given what it is to hold: no call reaches it half loaded.
            assert_eq!(answer, Err(LOST_MESSAGE.to_owned()));
        }
        assert_eq!(answer, Ok("1".to_owned()));
        assert!(longest < 1_000.0, "blocked for {longest} ms");
    });
}

/// The scripted Strada.MCP of the recordings, installed at `root`, with a bridge manager and no
/// router.
fn scripted_mcp(temp: &TempDir, connects: &str) -> String {
    let source = format!(
        "{}/../../fixtures/sb-nodehost/strada-mcp",
        env!("CARGO_MANIFEST_DIR")
    );
    for (from, to) in [
        ("shared.js", "shared.js"),
        ("lib/bootstrap.js", "dist/bootstrap.js"),
        ("lib/tools/tool-registry.js", "dist/tools/tool-registry.js"),
        (
            "lib/bridge/bridge-manager.js",
            "dist/bridge/bridge-manager.js",
        ),
    ] {
        let content = std::fs::read_to_string(format!("{source}/{from}")).unwrap();
        temp.write(&format!("mcp/{to}"), &content);
    }
    temp.write(
        "mcp/package.json",
        r#"{"name":"strada-mcp","type":"module"}"#,
    );
    script_connects(temp, connects);
    temp.at("mcp")
}

fn script_connects(temp: &TempDir, connects: &str) {
    let tool = r#"{"name":"unity_live","aware":true,"metadata":{"requiresBridge":true}}"#;
    temp.write(
        "mcp/scenario.json",
        &format!(r#"{{"tools":[{tool}],"world":{{"connects":[{connects}]}}}}"#),
    );
    temp.write("mcp/trace", "");
}

/// A runtime over the scripted Strada.MCP.
async fn bridged(temp: &TempDir, helper: &Helper, connects: &str) -> Rc<StradaMcpRuntime> {
    let root = scripted_mcp(temp, connects);
    let imported = HelperStradaModules(helper.clone())
        .import(&root)
        .await
        .unwrap();
    let parts = imported.bootstrap(&Object::new()).unwrap().parts;
    let built = imported.build(&Object::new(), &Object::new()).unwrap();
    let config = strada::runtime_config("/p", true);
    let install = strada::install(&root);
    let runtime =
        StradaMcpRuntime::new(config, install, parts, built.router, built.bridge_manager).unwrap();
    start(runtime.clone().start()).await.unwrap();
    runtime
}

fn trace(temp: &TempDir) -> String {
    std::fs::read_to_string(temp.at("mcp/trace")).unwrap()
}

const UP: &str = r#"{"states":["connecting","connected"]}"#;

#[test]
fn a_new_helper_connects_the_bridge_again_and_its_tools_get_the_client() {
    run(async |temp, helper| {
        let runtime = bridged(&temp, &helper, UP).await;
        let plugins = load(&temp, helper).await;
        assert!(runtime.get_status().unwrap().bridge_connected);
        script_connects(&temp, UP);
        call(find(&plugins, "die"), context()).await.unwrap_err();
        answering_again(&plugins).await;
        until(async || {
            trace(&temp).contains("unity_live") && runtime.get_status().unwrap().bridge_connected
        })
        .await;
        let status = runtime.get_status().unwrap();
        assert_eq!(status.bridge_state, "connected");
        let trace = trace(&temp);
        assert_eq!(trace.matches(r#"["connect"]"#).count(), 1);
        assert_eq!(
            trace.lines().rfind(|l| l.contains("unity_live")),
            Some(r#"["client","unity_live","object"]"#)
        );
    });
}

#[test]
fn a_bridge_that_a_new_helper_cannot_connect_is_told_and_costs_nothing_else() {
    for (connects, state) in [
        (r#"{"error":"Unity went away"}"#, "error"),
        // An attempt that takes long.
        (r#"{"states":["connected"],"wait":60000}"#, "connected"),
    ] {
        run(async move |temp, helper| {
            let runtime = bridged(&temp, &helper, UP).await;
            let plugins = load(&temp, helper).await;
            script_connects(&temp, connects);
            call(find(&plugins, "die"), context()).await.unwrap_err();
            answering_again(&plugins).await;
            until(async || runtime.get_status().unwrap().bridge_state == state).await;
            // The plugin was loaded after the bridge was connected.
            let count = call(find(&plugins, "count"), context()).await;
            assert_eq!(count, Ok("1".to_owned()));
            let status = runtime.get_status().unwrap();
            assert_eq!(status.bridge_state, state);
            if state == "error" {
                assert_eq!(status.last_error, Some("Unity went away".into()));
            }
        });
    }
}

#[test]
fn a_bridge_that_was_shut_down_is_not_connected_by_a_new_helper() {
    run(async |temp, helper| {
        let runtime = bridged(&temp, &helper, UP).await;
        let plugins = load(&temp, helper).await;
        runtime.shutdown().unwrap();
        script_connects(&temp, UP);
        call(find(&plugins, "die"), context()).await.unwrap_err();
        answering_again(&plugins).await;
        // Time for a connection that must not come.
        sleep(500.0).await;
        let count = call(find(&plugins, "count"), context()).await;
        assert_eq!(count, Ok("1".to_owned()));
        assert!(!trace(&temp).contains(r#"["connect"]"#));
    });
}

#[test]
fn a_thrown_value_without_a_text_ends_the_call_too() {
    run(async |temp, helper| {
        let tools = load(&temp, helper).await;
        let thrown = start(call(find(&tools, "odd_thrower"), context()));
        sleep(300.0).await;
        let message = "Cannot convert object to primitive value".to_owned();
        assert_eq!(thrown.peek(), Some(Err(message)));
    });
}
