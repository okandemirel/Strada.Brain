//! [`NodeToolModuleImporter`]: the skills that ship with Strada are the Rust ones, every other
//! entry is imported in the helper.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_interface::ITool;
use sb_extensions::error::SkillError;
use sb_extensions::skills::bundled::system_info::{Machine, SystemMachine};
use sb_extensions::skills::bundled::web_search::WebWorld;
use sb_extensions::skills::bundled::{
    file_utils, github_utils, hello_world, json_utils, system_info, unity_helpers, web_search,
};
use sb_extensions::skills::skill_loader::{ToolModule, ToolModuleImporter};
use sb_js::path::{basename, dirname, join};
use sb_proc::host::Host;
use sb_rt::{Task, start};

use super::Helper;
use super::skills::import;
use crate::bundled_world::system_web;

/// The `import()` of a skill's entry point for the product.
pub struct NodeToolModuleImporter {
    helper: Helper,
    bundled_dir: String,
    host: Rc<dyn Host>,
    web: WebWorld,
}

impl NodeToolModuleImporter {
    /// `bundled_dir` is the `LoaderWorld`'s; `host` runs the programs the shipped skills run, and
    /// its environment is the `process.env` of every other skill.
    /// The helper starts with the first entry that is not one of the shipped skills'.
    pub fn new(helper: Helper, bundled_dir: &str, host: Rc<dyn Host>) -> Self {
        NodeToolModuleImporter {
            helper,
            bundled_dir: join(&[bundled_dir]),
            host,
            web: system_web(),
        }
    }

    /// The tools of the shipped skill that `entry_path` is the entry of.
    fn shipped(&self, entry_path: &str) -> Option<Vec<Rc<dyn ITool>>> {
        let folder = dirname(entry_path);
        if dirname(&folder) != self.bundled_dir {
            return None;
        }
        let exec = || github_utils::exec_on(self.host.clone());
        Some(match basename(&folder) {
            "file-utils" => file_utils::tools(),
            "github-utils" => github_utils::tools(&exec()),
            "hello-world" => hello_world::tools(),
            "json-utils" => json_utils::tools(),
            "system-info" => {
                let machine: Rc<dyn Machine> = Rc::new(SystemMachine);
                system_info::tools(&machine, &exec())
            }
            "unity-helpers" => unity_helpers::tools(),
            "web-search" => web_search::tools(&self.web),
            _ => return None,
        })
    }
}

impl ToolModuleImporter for NodeToolModuleImporter {
    fn import(&self, entry_path: &str, nonce: u64) -> Task<Result<ToolModule, SkillError>> {
        match self.shipped(entry_path) {
            Some(tools) => start(async move {
                Ok(ToolModule {
                    default: Some(tools),
                    tools: None,
                })
            }),
            None => start(import(
                self.helper.clone(),
                self.host.clone(),
                entry_path.to_owned(),
                nonce,
            )),
        }
    }
}
