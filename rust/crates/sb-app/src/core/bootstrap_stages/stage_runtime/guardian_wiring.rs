//! The real-tree guardian's two rungs on the daemon's registry (`stage-runtime.ts`).

use std::rc::Rc;

use sb_daemon::daemon::real_tree_guardian::{RealTreeVerifier, VerifierAnswer};
use sb_js::json::{MAX_DEPTH, Object, Value, parse_js};
use sb_js::{DepthGuard, JsString, js_concat, js_join};

use super::evidence::verdicts::to_text;
use super::text::{digits, group, says};
use super::tools::{StageTools, project_context};

fn answer(ok: bool, ran: bool, detail: JsString) -> VerifierAnswer {
    VerifierAnswer {
        ok,
        ran: Some(ran),
        detail,
    }
}

/// The compile rung. A missing or unreachable verifier is NOT a red tree, and a red verdict
/// must carry a compile diagnostic.
pub fn make_guardian_verify(registry: Rc<dyn StageTools>) -> RealTreeVerifier {
    Rc::new(move |project_root| {
        let registry = registry.clone();
        Box::pin(async move {
            if !registry.offers("unity_verify_change") {
                return Ok(answer(
                    true,
                    false,
                    "unity_verify_change is not registered — verification skipped".into(),
                ));
            }
            let result = registry
                .run(
                    "unity_verify_change",
                    Object::new(),
                    project_context(&project_root, true),
                )
                .await?;
            let detail = result.content;
            let counted = |pattern: &str| {
                group(pattern, "i", &detail).is_some_and(|count| digits(&count) > 0.0)
            };
            let proven = says(r"error\s+CS\d+", &detail)
                || counted(r"(\d+)\s*(?:error\(s\)|errors?\b)")
                || counted(r#""compileErrors"\s*:\s*(\d+)"#);
            let is_error = result.is_error == Some(true);
            // "failed" with nothing failing is not a measurement, and neither is an error
            // that carries no compile diagnostic at all.
            if is_error && !proven {
                return Ok(answer(true, false, detail));
            }
            Ok(answer(!is_error, true, detail))
        })
    })
}

/// The play rung: `unity_playthrough` on the real tree. Its verdict rides in a fenced JSON
/// block at the end of the content.
pub fn make_guardian_play(registry: Rc<dyn StageTools>) -> RealTreeVerifier {
    Rc::new(move |project_root| {
        let registry = registry.clone();
        Box::pin(async move {
            if !registry.offers("unity_playthrough") {
                return Ok(answer(
                    true,
                    false,
                    "unity_playthrough is not registered — the play rung is skipped".into(),
                ));
            }
            let result = registry
                .run(
                    "unity_playthrough",
                    Object::new(),
                    project_context(&project_root, false),
                )
                .await?;
            Ok(play_verdict(&result.content, result.is_error == Some(true)))
        })
    })
}

fn play_verdict(detail: &JsString, is_error: bool) -> VerifierAnswer {
    let unread = || answer(true, false, detail.slice(0, Some(1500)));
    // No verdict block: the editor did not run, or the tool refused before playing.
    let Some(fenced) =
        group(r"```json\s*\n([\s\S]*?)\n```", "", detail).filter(|body| !body.is_empty())
    else {
        return unread();
    };
    // Reading a property of `null` throws, which the `catch` answers.
    let verdict = match parse_js(&fenced) {
        Ok(Value::Null) | Err(_) => return unread(),
        Ok(verdict) => verdict,
    };
    let empty = Object::new();
    let verdict = verdict.as_object().unwrap_or(&empty);
    let mut reasons = Vec::new();
    if let Some(Value::Array(items)) = verdict.get("reasons") {
        let mut depth = DepthGuard::new(MAX_DEPTH);
        for item in items {
            match to_text(item, &mut depth) {
                Ok(reason) => reasons.push(reason),
                Err(_) => return unread(),
            }
        }
    }
    // A VERDICT IS A RECORD OF PLAY, not the word "ok".
    let record = verdict
        .get("record")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let sessions = record
        .get("sessions")
        .and_then(Value::as_array)
        .is_some_and(|s| !s.is_empty());
    let acted = record
        .get("actions")
        .and_then(Value::as_number)
        .is_some_and(|n| n > 0.0);
    let outcome = record
        .get("outcome")
        .and_then(Value::as_str)
        .is_some_and(|s| !sb_js::trim_units(s.units()).is_empty());
    if !sessions && !acted && !outcome {
        return answer(
            true,
            false,
            js_concat(&[
                &JsString::from(
                    "the play-through verdict carries no record of play (no session, action or \
                     outcome)\n\n",
                ),
                &detail.slice(0, Some(1200)),
            ]),
        );
    }
    // The tool's own error flag counts.
    let ok = matches!(verdict.get("ok"), Some(Value::Bool(true))) && !is_error;
    let shown = if ok {
        detail.slice(0, Some(600))
    } else {
        js_concat(&[
            &js_join(&reasons, "; "),
            &JsString::from("\n\n"),
            &detail.slice(0, Some(1200)),
        ])
    };
    answer(ok, true, shown)
}
