//! The SDK's JSON-schema validator, run in the helper for MCP tools with an `outputSchema`.

use sb_js::json::{Object, Value};

use super::Helper;
use super::strada::args;
use crate::mcp::mcp_client::OutputSchemas;

impl OutputSchemas for Helper {
    fn compile(&self, schema: &Object) -> Result<u64, String> {
        let handle = self.next_id();
        let members = args([
            ("handle", (handle as f64).into()),
            ("schema", Value::Object(schema.clone())),
        ]);
        self.call_setup(None, "schemaCompile", members)
            .map_err(|e| e.message.to_string_lossy())?;
        Ok(handle)
    }

    fn validate(&self, validator: u64, content: &Value) -> Result<Option<String>, String> {
        let members = args([
            ("handle", (validator as f64).into()),
            ("content", content.clone()),
        ]);
        let answer = self
            .call("schemaValidate", members)
            .map_err(|e| e.message.to_string_lossy())?;
        Ok(match &answer {
            Value::String(why) => Some(why.to_string_lossy()),
            _ => None,
        })
    }
}
