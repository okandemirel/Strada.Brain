//! `ListToolsResultSchema` and `CallToolResultSchema` of the SDK: what a server's answer is
//! held to, and the `ZodError` it is refused with.

use sb_js::JsString;
use sb_js::json::Value;
use sb_js::zod::{
    Schema, array, boolean, enumeration, literal, loose_object, number, object, record, string,
    union, unknown,
};

fn optional(schema: Schema) -> Schema {
    schema.optional()
}

/// `z.record(z.string(), z.unknown()).optional()`.
fn free_record() -> Schema {
    record(string(), unknown()).optional()
}

/// What `atob` takes.
fn is_base64(value: &JsString) -> bool {
    let mut data: Vec<u16> = value
        .units()
        .iter()
        .copied()
        .filter(|u| !matches!(u, 0x09 | 0x0a | 0x0c | 0x0d | 0x20))
        .collect();
    if data.len().is_multiple_of(4) {
        for _ in 0..2 {
            if data.last() == Some(&u16::from(b'=')) {
                data.pop();
            }
        }
    }
    data.len() % 4 != 1
        && data.iter().all(|&u| {
            u8::try_from(u).is_ok_and(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
        })
}

fn base64() -> Schema {
    string()
        .refine(|v| v.as_str().is_some_and(is_base64))
        .message("Invalid Base64 string")
}

fn annotations() -> Schema {
    object([
        (
            "audience",
            optional(array(enumeration(["user", "assistant"]))),
        ),
        ("priority", optional(number().min(0).max(1))),
        ("lastModified", optional(string().iso_datetime_offset())),
    ])
    .optional()
}

/// `RequestMetaSchema.optional()`, the `_meta` of every result.
fn result_meta() -> Schema {
    loose_object([
        ("progressToken", optional(union([string(), number().int()]))),
        (
            "io.modelcontextprotocol/related-task",
            optional(object([("taskId", string())])),
        ),
    ])
    .optional()
}

fn resource_contents(member: &str, schema: Schema) -> Schema {
    object([
        ("uri", string()),
        ("mimeType", optional(string())),
        ("_meta", free_record()),
        (member, schema),
    ])
}

fn icons() -> Schema {
    array(object([
        ("src", string()),
        ("mimeType", optional(string())),
        ("sizes", optional(array(string()))),
        ("theme", optional(enumeration(["light", "dark"]))),
    ]))
    .optional()
}

fn media(kind: &str) -> Schema {
    object([
        ("type", literal(kind)),
        ("data", base64()),
        ("mimeType", string()),
        ("annotations", annotations()),
        ("_meta", free_record()),
    ])
}

fn content_block() -> Schema {
    union([
        object([
            ("type", literal("text")),
            ("text", string()),
            ("annotations", annotations()),
            ("_meta", free_record()),
        ]),
        media("image"),
        media("audio"),
        object([
            ("name", string()),
            ("title", optional(string())),
            ("icons", icons()),
            ("uri", string()),
            ("description", optional(string())),
            ("mimeType", optional(string())),
            ("size", optional(number())),
            ("annotations", annotations()),
            (
                "_meta",
                optional(loose_object(Vec::<(String, Schema)>::new())),
            ),
            ("type", literal("resource_link")),
        ]),
        object([
            ("type", literal("resource")),
            (
                "resource",
                union([
                    resource_contents("text", string()),
                    resource_contents("blob", base64()),
                ]),
            ),
            ("annotations", annotations()),
            ("_meta", free_record()),
        ]),
    ])
}

fn call_tool_result() -> Schema {
    loose_object([
        ("_meta", result_meta()),
        (
            "content",
            array(content_block()).default_value(Value::Array(Vec::new())),
        ),
        ("structuredContent", free_record()),
        ("isError", optional(boolean())),
    ])
}

/// `AssertObjectSchema`: anything whose `typeof` is `object`, but `null`.
fn assert_object() -> Schema {
    unknown().refine(|v| matches!(v, Value::Object(_) | Value::Array(_)))
}

fn tool_schema_object() -> Schema {
    loose_object([
        ("type", literal("object")),
        ("properties", optional(record(string(), assert_object()))),
        ("required", optional(array(string()))),
    ])
}

fn tool() -> Schema {
    let hint = || optional(boolean());
    object([
        ("name", string()),
        ("title", optional(string())),
        ("icons", icons()),
        ("description", optional(string())),
        ("inputSchema", tool_schema_object()),
        ("outputSchema", tool_schema_object().optional()),
        (
            "annotations",
            optional(object([
                ("title", optional(string())),
                ("readOnlyHint", hint()),
                ("destructiveHint", hint()),
                ("idempotentHint", hint()),
                ("openWorldHint", hint()),
            ])),
        ),
        (
            "execution",
            optional(object([(
                "taskSupport",
                optional(enumeration(["required", "optional", "forbidden"])),
            )])),
        ),
        ("_meta", free_record()),
    ])
}

fn list_tools_result() -> Schema {
    loose_object([
        ("_meta", result_meta()),
        ("nextCursor", optional(string())),
        ("tools", array(tool())),
    ])
}

fn check(schema: &Schema, result: &serde_json::Value) -> Result<(), String> {
    schema
        .safe_parse(Value::from(result.clone()))
        .map(drop)
        .map_err(|issues| issues.message())
}

pub(super) fn check_call_result(result: &serde_json::Value) -> Result<(), String> {
    check(&call_tool_result(), result)
}

pub(super) fn check_list_result(result: &serde_json::Value) -> Result<(), String> {
    check(&list_tools_result(), result)
}

fn listing(members: &[&'static str]) -> Schema {
    object(
        members
            .iter()
            .map(|m| (*m, optional(boolean())))
            .collect::<Vec<_>>(),
    )
    .optional()
}

fn server_capabilities() -> Schema {
    let any = || optional(assert_object());
    let tasks = loose_object([
        ("list", any()),
        ("cancel", any()),
        (
            "requests",
            optional(loose_object([(
                "tools",
                optional(loose_object([("call", any())])),
            )])),
        ),
    ]);
    object([
        ("experimental", optional(record(string(), assert_object()))),
        ("logging", any()),
        ("completions", any()),
        ("prompts", listing(&["listChanged"])),
        ("resources", listing(&["subscribe", "listChanged"])),
        ("tools", listing(&["listChanged"])),
        ("tasks", optional(tasks)),
        ("extensions", optional(record(string(), assert_object()))),
    ])
}

fn initialize_result() -> Schema {
    loose_object([
        ("_meta", result_meta()),
        ("protocolVersion", string()),
        ("capabilities", server_capabilities()),
        (
            "serverInfo",
            object([
                ("name", string()),
                ("title", optional(string())),
                ("icons", icons()),
                ("version", string()),
                ("websiteUrl", optional(string())),
                ("description", optional(string())),
            ]),
        ),
        ("instructions", optional(string())),
    ])
}

pub(super) fn check_initialize_result(result: &serde_json::Value) -> Result<(), String> {
    check(&initialize_result(), result)
}

/// `JSONRPCMessageSchema`: whether the SDK takes the line at all.
pub(super) fn is_message(message: &serde_json::Value) -> bool {
    let Some(members) = message.as_object() else {
        return false;
    };
    let only = |names: &[&str]| members.keys().all(|k| names.contains(&k.as_str()));
    let id = members
        .get("id")
        .map(|id| check(&union([string(), number().int()]), id).is_ok());
    let with_meta = || loose_object([("_meta", result_meta())]);
    if members.get("jsonrpc") != Some(&"2.0".into()) || id == Some(false) {
        return false;
    }
    if let Some(method) = members.get("method") {
        return method.is_string()
            && only(&["jsonrpc", "id", "method", "params"])
            && members
                .get("params")
                .is_none_or(|p| check(&with_meta(), p).is_ok());
    }
    if let Some(result) = members.get("result") {
        return id.is_some()
            && only(&["jsonrpc", "id", "result"])
            && check(&with_meta(), result).is_ok();
    }
    let error = object([("code", number().int()), ("message", string())]);
    only(&["jsonrpc", "id", "error"])
        && members
            .get("error")
            .is_some_and(|e| check(&error, e).is_ok())
}
