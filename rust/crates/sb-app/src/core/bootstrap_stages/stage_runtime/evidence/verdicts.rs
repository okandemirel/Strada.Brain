//! The build tool's answer as build evidence (`stage-runtime.ts`).

use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::Regex;
use sb_js::json::{MAX_DEPTH, Object, Value, parse_js};
use sb_js::{DepthGuard, ErrorKind, JsString, js_concat, js_join};

use super::player_artifact::{host_platform, looks_like_player};
use crate::core::bootstrap_stages::producer_receipt_text::extract_receipt;

/// `text.split("\n")[0].slice(0, max)`.
pub(crate) fn first_line(text: &JsString, max: i64) -> JsString {
    let units = text.units();
    let end = units.iter().position(|u| *u == 10).unwrap_or(units.len());
    JsString::from_units(units[..end].to_vec()).slice(0, Some(max))
}

fn or_else(text: JsString, fallback: &str) -> JsString {
    if text.is_empty() {
        JsString::from(fallback)
    } else {
        text
    }
}

/// `String(value)`.
pub(crate) fn to_text(value: &Value, depth: &mut DepthGuard) -> Result<JsString, AppError> {
    let thrown = |e: sb_js::JsError| {
        let mut error = AppError::new(e.message);
        error.name = match e.kind {
            ErrorKind::TypeError => "TypeError",
            ErrorKind::RangeError => "RangeError",
            ErrorKind::SyntaxError => "SyntaxError",
        }
        .to_owned();
        error
    };
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Array(items) => depth
            .enter(|deeper| {
                let mut parts = Vec::with_capacity(items.len());
                for item in items {
                    parts.push(match item {
                        Value::Null | Value::Undefined => JsString::new(),
                        item => to_text(item, deeper)?,
                    });
                }
                Ok(js_join(&parts, ","))
            })
            .map_err(thrown)?,
        other => sb_js::template_string(other, depth)
            .map(|s| JsString::from(s.as_str()))
            .map_err(thrown),
    }
}

/// A tool result flagged `isError` is not a successful build, whatever its content says.
pub fn build_evidence_from_tool_result(
    result: &ToolExecutionResult,
) -> Result<PlayerBuildEvidence, AppError> {
    let content = &result.content;
    let receipt = extract_receipt(content);
    let mut evidence = parse_player_build_output(content)?;
    if result.is_error == Some(true) {
        let outer = js_concat(&[
            &JsString::from("the build tool reported an error: "),
            &or_else(first_line(content, 160), "no detail"),
        ]);
        let mut reasons = vec![outer];
        reasons.extend(evidence.reasons.take().unwrap_or_default());
        reasons.truncate(8);
        evidence.ok = Some(false);
        evidence.reasons = Some(reasons);
    }
    if receipt.is_some() {
        evidence.receipt = receipt;
    }
    Ok(evidence)
}

fn not_run(detail: JsString) -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        ran: false,
        detail: Some(detail),
        ..PlayerBuildEvidence::default()
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_number).filter(|n| n.is_finite())
}

fn text(value: Option<&Value>) -> Option<JsString> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .cloned()
}

/// The fenced JSON verdict. No JSON is `ran: false` with the first line as the reason. A
/// fenced `null` is the `TypeError` reading a property of it throws.
pub fn parse_player_build_output(content: &JsString) -> Result<PlayerBuildEvidence, AppError> {
    let body = Regex::new(r"```json\s*\n([\s\S]*?)\n\s*```", "")
        .ok()
        .and_then(|mut fence| {
            let units = content.units();
            let found = fence.engine().try_exec(units).ok().flatten()?;
            found.group(units, 1).map(<[u16]>::to_vec)
        })
        .filter(|body| !body.is_empty());
    let Some(body) = body else {
        return Ok(not_run(or_else(
            first_line(content, 200),
            "the build tool returned no verdict",
        )));
    };
    let Ok(parsed) = parse_js(&JsString::from_units(body)) else {
        return Ok(not_run(
            "the build tool's verdict was not valid JSON".into(),
        ));
    };
    if matches!(parsed, Value::Null) {
        let mut error = AppError::new("Cannot read properties of null (reading 'artifact')");
        error.name = "TypeError".to_owned();
        return Err(error);
    }
    let empty = Object::new();
    let object = |value: Option<&Value>| value.and_then(Value::as_object).cloned();
    let parsed = object(Some(&parsed)).unwrap_or_else(|| empty.clone());
    let artifact = object(parsed.get("artifact")).unwrap_or_else(|| empty.clone());
    let result = object(parsed.get("result")).unwrap_or_else(|| empty.clone());

    // A build is ok when its artifact exists on disk and is a player.
    let artifact_path = text(artifact.get("path"));
    let claimed = matches!(artifact.get("exists"), Some(Value::Bool(true)));
    let on_disk = |path: &JsString| std::fs::metadata(path.to_string_lossy()).is_ok();
    let artifact_exists = claimed
        && artifact_path.as_ref().is_some_and(|path| {
            on_disk(path) && looks_like_player(&path.to_string_lossy(), host_platform())
        });
    let said_ok = matches!(parsed.get("ok"), Some(Value::Bool(true)));
    let mut reasons = Vec::new();
    if let Some(Value::Array(items)) = parsed.get("reasons") {
        let mut depth = DepthGuard::new(MAX_DEPTH);
        for item in items {
            reasons.push(to_text(item, &mut depth)?);
        }
        reasons.truncate(8);
    }
    if said_ok && !artifact_exists {
        reasons.push(match &artifact_path {
            None => "the build reported ok but named no artifact".into(),
            Some(path) => js_concat(&[
                &JsString::from("the build reported ok but "),
                path,
                &JsString::from(if on_disk(path) {
                    " is not a player artifact (expected an app bundle, executable, \
                     apk/aab/ipa or a WebGL folder)"
                } else {
                    " is not on disk"
                }),
            ]),
        });
    }
    Ok(PlayerBuildEvidence {
        ran: true,
        ok: Some(said_ok && artifact_exists),
        reasons: Some(reasons),
        target: text(result.get("target")),
        ios_sdk: text(result.get("iosSdk")),
        builder_exit_code: number(result.get("exitCode")),
        duration_ms: number(result.get("durationMs")),
        scenes: result
            .get("scenes")
            .and_then(Value::as_array)
            .map(|scenes| scenes.len() as f64),
        artifact_path: artifact_path.filter(|_| claimed),
        size_bytes: number(artifact.get("sizeBytes")).filter(|_| claimed),
        detail: Some(first_line(content, 200)),
        measured_at: text(parsed.get("measuredAt")),
        ..PlayerBuildEvidence::default()
    })
}
