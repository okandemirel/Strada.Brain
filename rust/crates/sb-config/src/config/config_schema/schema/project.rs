//! The fields of the Unity project and the Strada packages.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, int_in, port};
use crate::config::config_types::defaults::{
    DEFAULT_STRADA_CORE_REPO_URL, DEFAULT_STRADA_MCP_REPO_URL, DEFAULT_STRADA_MODULES_REPO_URL,
};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        (
            "unityProjectPath",
            zod::string()
                .min(1)
                .message("UNITY_PROJECT_PATH is required"),
        ),
        ("unityBridgePort", port().prefault("7691")),
        ("unityBridgeAutoConnect", bool_from_string(true)),
        (
            "unityBridgeTimeout",
            int_in(1000.0, 60000.0).prefault("5000"),
        ),
        ("unityEditorPath", zod::string().min(1).optional()),
        (
            "stradaCoreRepoUrl",
            zod::string()
                .url()
                .default_value(DEFAULT_STRADA_CORE_REPO_URL),
        ),
        (
            "stradaModulesRepoUrl",
            zod::string()
                .url()
                .default_value(DEFAULT_STRADA_MODULES_REPO_URL),
        ),
        (
            "stradaMcpRepoUrl",
            zod::string()
                .url()
                .default_value(DEFAULT_STRADA_MCP_REPO_URL),
        ),
        ("stradaMcpPath", zod::string().min(1).optional()),
        ("stradaMcpAllowProjectLocal", bool_from_string(false)),
        ("stradaCorePath", zod::string().min(1).optional()),
        ("stradaModulesPath", zod::string().min(1).optional()),
        ("scriptExecuteEnabled", bool_from_string(false)),
        ("reflectionInvokeEnabled", bool_from_string(false)),
    ]
}
