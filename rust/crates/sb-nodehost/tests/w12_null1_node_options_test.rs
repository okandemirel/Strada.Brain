//! A `NODE_OPTIONS` of the `.env` is not read by the helper's Node: the original is one Node,
//! which had started before it loaded the file.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::{TempDir, context, helper};
use sb_js::JsString;
use sb_js::json::Object;
use sb_log::runtime_paths;
use sb_nodehost::agents::plugins::plugin_loader::PluginLoader;
use sb_nodehost::helper::HelperPlugins;
use std::rc::Rc;

const PLUGIN: &str = r#"
export const tools = [{
  name: "seen", description: "seen", inputSchema: { type: "object", properties: {} },
  execute: async () => ({ content: `${process.env.NODE_OPTIONS}|${process.env.NODE_EXTRA_CA_CERTS}` }),
}];
"#;

#[test]
fn the_helper_starts_whatever_the_dotenv_sets_for_node() {
    let mut env = runtime_paths::process_env();
    env.insert(
        "NODE_OPTIONS".to_owned(),
        "--require=/invented/missing.js".to_owned(),
    );
    env.insert(
        "NODE_EXTRA_CA_CERTS".to_owned(),
        "/invented/ca.pem".to_owned(),
    );
    runtime_paths::lay_env(&env, &[]);
    let temp = TempDir::new("node-options");
    temp.write(
        "plugins/probe/plugin.json",
        r#"{"name":"probe","version":"1.0.0","description":"d","entry":"index.mjs"}"#,
    );
    temp.write("plugins/probe/index.mjs", PLUGIN);
    sb_rt::run(async move {
        let helper = helper();
        let tools = PluginLoader::new(
            &[&temp.at("plugins")],
            Rc::new(HelperPlugins(helper.clone())),
        )
        .load_all()
        .await
        .unwrap();
        let answer = tools[0].execute(Object::new(), context()).await.unwrap();
        assert_eq!(
            answer.content,
            JsString::from("--require=/invented/missing.js|/invented/ca.pem")
        );
        helper.stop();
    })
    .unwrap();
}
