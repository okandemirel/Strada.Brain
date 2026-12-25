//! What the helper process adds: a call it was carrying when it went could not run, a caller's
//! abort reaches the code in it, and what skills print is not part of the protocol.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::{TempDir, context, helper};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Object;
use sb_nodehost::agents::plugins::plugin_loader::PluginLoader;
use sb_nodehost::helper::{Helper, HelperPlugins, LOST_MESSAGE};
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
        sleep(800.0).await;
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
