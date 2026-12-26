//! The judge's input and verdict, and the acceptance files they name.

use sb_js::json::Value;
use sb_values::agents::autonomy::terminal_key::{RunIntegritySource, TerminalKey};

use super::ledger::{decode_result, decode_row, encode_result, encode_row};
use super::{
    Obj, array, flag, js, js_strings, js_text, list, number, object, string, strings, text, truthy,
    word,
};
use crate::campaign::scope_types::{
    AcceptanceCheckBody, AcceptanceCompileError, AcceptanceFailure, AcceptanceRefusal,
    AcceptanceRefusalKind, AcceptanceRunResult, AcceptanceSource, AcceptanceTestRef,
    AcceptanceWriter, CompileMeasure, GateOutcome, Gates, GreenBasis, GreenInput, GreenIntegrity,
    GreenReason, GreenReasonCode, Judgement, ReasonClass, ScopeGateMode, Unbound,
    WriterIndependence,
};

/// A writer whose independence is not stated counts as the same model: it proves no scope.
pub fn decode_writer(value: &Value) -> AcceptanceWriter {
    AcceptanceWriter {
        provider: string(value, "provider").unwrap_or_default(),
        model: string(value, "model").unwrap_or_default(),
        independence: word(value, "independence", WriterIndependence::parse)
            .unwrap_or(WriterIndependence::SameModel),
    }
}

pub fn encode_writer(writer: &AcceptanceWriter) -> Value {
    Obj::new()
        .put("provider", writer.provider.as_str())
        .put("model", writer.model.as_str())
        .put("independence", writer.independence.as_str())
        .done()
}

pub fn decode_test_ref(value: &Value) -> AcceptanceTestRef {
    AcceptanceTestRef {
        rid: string(value, "rid").unwrap_or_default(),
        test_name: string(value, "testName").unwrap_or_default(),
        body_sha: string(value, "bodySha").unwrap_or_default(),
        constructs: strings(value, "constructs"),
        writer: object(value, "writer").map(decode_writer),
        check: object(value, "check").map(|c| AcceptanceCheckBody {
            rid: string(c, "rid").unwrap_or_default(),
            setup: js(c, "setup"),
            act: js(c, "act"),
            observe: js(c, "observe"),
            body: js(c, "body"),
        }),
    }
}

pub fn encode_test_ref(test: &AcceptanceTestRef) -> Value {
    Obj::new()
        .put("rid", test.rid.as_str())
        .put("testName", test.test_name.as_str())
        .put("bodySha", test.body_sha.as_str())
        .opt("constructs", test.constructs.clone())
        .opt(
            "check",
            test.check.as_ref().map(|c| {
                Obj::new()
                    .put("rid", c.rid.as_str())
                    .opt("setup", c.setup.clone())
                    .opt("act", c.act.clone())
                    .opt("observe", c.observe.clone())
                    .opt("body", c.body.clone())
                    .done()
            }),
        )
        .opt("writer", test.writer.as_ref().map(encode_writer))
        .done()
}

fn decode_source(value: &Value) -> AcceptanceSource {
    AcceptanceSource {
        milestone_id: string(value, "milestoneId").unwrap_or_default(),
        path: string(value, "path").unwrap_or_default(),
        sha256: string(value, "sha256").unwrap_or_default(),
        source: js(value, "source").unwrap_or_default(),
        writer: decode_writer(value.get("writer").unwrap_or(&Value::Null)),
        revisions: number(value, "revisions").unwrap_or_default(),
        tests: list(value, "tests", decode_test_ref).unwrap_or_default(),
    }
}

fn encode_source(source: &AcceptanceSource) -> Value {
    Obj::new()
        .put("milestoneId", source.milestone_id.as_str())
        .put("path", source.path.as_str())
        .put("sha256", source.sha256.as_str())
        .put("source", source.source.clone())
        .put("writer", encode_writer(&source.writer))
        .put("revisions", source.revisions)
        .put("tests", array(&source.tests, encode_test_ref))
        .done()
}

fn decode_run(value: &Value) -> AcceptanceRunResult {
    AcceptanceRunResult {
        admitted: truthy(value, "admitted"),
        refusal: object(value, "refusal").map(|r| AcceptanceRefusal {
            kind: word(r, "kind", AcceptanceRefusalKind::parse)
                .unwrap_or(AcceptanceRefusalKind::RunnerError),
            detail: js(r, "detail").unwrap_or_default(),
        }),
        run_id: string(value, "runId"),
        revision: string(value, "revision").unwrap_or_default(),
        expected: js_strings(value, "expected").unwrap_or_default(),
        total: number(value, "total"),
        failed_names: js_strings(value, "failedNames").unwrap_or_default(),
        unattributed: number(value, "unattributed").unwrap_or_default(),
        flaky: js_strings(value, "flaky").unwrap_or_default(),
        acceptance_compile_errors: list(value, "acceptanceCompileErrors", |e| {
            AcceptanceCompileError {
                path: js(e, "path").unwrap_or_default(),
                line: number(e, "line"),
                code: js(e, "code"),
                message: js(e, "message").unwrap_or_default(),
            }
        })
        .unwrap_or_default(),
        tamper: strings(value, "tamper").unwrap_or_default(),
        failures: list(value, "failures", |f| AcceptanceFailure {
            name: js(f, "name").unwrap_or_default(),
            message: js(f, "message").unwrap_or_default(),
        })
        .unwrap_or_default(),
    }
}

/// Whether the run ended before any batch was judged: its object is then built from the empty
/// result, which lists the failure fields first.
fn refused_early(run: &AcceptanceRunResult) -> bool {
    use AcceptanceRefusalKind as Kind;
    !run.admitted
        && run.total.is_none()
        && run.failed_names.is_empty()
        && run.flaky.is_empty()
        && run.failures.is_empty()
        && run.refusal.as_ref().is_some_and(|r| {
            matches!(
                r.kind,
                Kind::NoRunner | Kind::NoAssembly | Kind::Lock | Kind::TreeMoved
            ) || (r.kind == Kind::RunnerError && run.run_id.is_none())
        })
}

fn encode_run(run: &AcceptanceRunResult) -> Value {
    let refusal = run.refusal.as_ref().map(|r| {
        Obj::new()
            .put("kind", r.kind.as_str())
            .put("detail", r.detail.clone())
            .done()
    });
    let errors = array(&run.acceptance_compile_errors, |e| {
        Obj::new()
            .put("path", e.path.clone())
            .opt("line", e.line)
            .opt("code", e.code.clone())
            .put("message", e.message.clone())
            .done()
    });
    let failures = array(&run.failures, |f| {
        Obj::new()
            .put("name", f.name.clone())
            .put("message", f.message.clone())
            .done()
    });
    let out = if refused_early(run) {
        Obj::new()
            .put("failedNames", run.failed_names.clone())
            .put("unattributed", run.unattributed)
            .put("flaky", run.flaky.clone())
            .put("acceptanceCompileErrors", errors)
            .put("failures", failures)
            .put("admitted", run.admitted)
            .opt("refusal", refusal)
            .put("tamper", run.tamper.clone())
            .opt("runId", run.run_id.as_deref())
    } else {
        Obj::new()
            .put("admitted", run.admitted)
            .opt("refusal", refusal)
            .opt("runId", run.run_id.as_deref())
            .opt("total", run.total)
            .put("failedNames", run.failed_names.clone())
            .put("unattributed", run.unattributed)
            .put("flaky", run.flaky.clone())
            .put("acceptanceCompileErrors", errors)
            .put("tamper", run.tamper.clone())
            .put("failures", failures)
    };
    out.put("expected", run.expected.clone())
        .put("revision", run.revision.as_str())
        .done()
}

/// Only readable terminal keys are kept, and an unreadable `worst` is no key.
fn decode_integrity(value: &Value) -> GreenIntegrity {
    GreenIntegrity {
        terminal_keys: value
            .get("terminalKeys")
            .and_then(Value::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(|k| TerminalKey::parse(&text(k)))
                    .collect()
            })
            .unwrap_or_default(),
        worst: word(value, "worst", TerminalKey::parse),
        source: word(value, "source", |s| match s {
            "spine" => Some(RunIntegritySource::Spine),
            "legacy-stamp" => Some(RunIntegritySource::LegacyStamp),
            _ => None,
        }),
        worker_models: strings(value, "workerModels").unwrap_or_default(),
        infrastructure_errors: number(value, "infrastructureErrors"),
    }
}

fn encode_integrity(integrity: &GreenIntegrity) -> Value {
    let keys: Vec<&str> = integrity.terminal_keys.iter().map(|k| k.as_str()).collect();
    Obj::new()
        .put("terminalKeys", keys)
        .opt("worst", integrity.worst.map(TerminalKey::as_str))
        .opt("source", integrity.source.map(RunIntegritySource::as_str))
        .put("workerModels", integrity.worker_models.clone())
        .opt("infrastructureErrors", integrity.infrastructure_errors)
        .done()
}

const GATE_KEYS: [&str; 4] = ["visualEvidence", "noWork", "art", "prosOnly"];

pub fn decode_green_input(value: &Value) -> GreenInput {
    let compile = object(value, "compile");
    let gates = object(value, "gates");
    let gate = |key: &str| gates.and_then(|g| word(g, key, GateOutcome::parse));
    let entries = |key: &str| object(value, key).and_then(Value::as_object);
    let [visual_evidence, no_work, art, pros_only] = GATE_KEYS;
    GreenInput {
        milestone_id: string(value, "milestoneId").unwrap_or_default(),
        mode: word(value, "mode", |m| {
            [ScopeGateMode::Off, ScopeGateMode::Shadow, ScopeGateMode::On]
                .into_iter()
                .find(|k| k.as_str() == m)
        })
        .unwrap_or_default(),
        revision: string(value, "revision").unwrap_or_default(),
        compile: CompileMeasure {
            ran: compile.is_some_and(|c| truthy(c, "ran")),
            ok: compile.is_some_and(|c| truthy(c, "ok")),
            detail: compile.and_then(|c| js(c, "detail")),
        },
        tamper: strings(value, "tamper").unwrap_or_default(),
        own: list(value, "own", decode_row).unwrap_or_default(),
        regression: list(value, "regression", decode_row).unwrap_or_default(),
        results: entries("results")
            .map(|results| {
                results
                    .iter()
                    .map(|(rid, result)| (rid.to_string_lossy(), decode_result(result)))
                    .collect()
            })
            .unwrap_or_default(),
        run: object(value, "run").map(decode_run),
        sources: list(value, "sources", decode_source).unwrap_or_default(),
        integrity: object(value, "integrity").map(decode_integrity),
        gates: Gates {
            visual_evidence: gate(visual_evidence),
            no_work: gate(no_work),
            art: gate(art),
            pros_only: gate(pros_only),
        },
        prose_failure: truthy(value, "proseFailure"),
        unbound: entries("unbound").map(|unbound| {
            unbound
                .iter()
                .map(|(rid, u)| {
                    let unbound = Unbound {
                        missing_observable: u
                            .get("missingObservable")
                            .map(js_text)
                            .unwrap_or_default(),
                        told: flag(u, "told") == Some(true),
                    };
                    (rid.to_string_lossy(), unbound)
                })
                .collect()
        }),
    }
}

pub fn encode_green_input(input: &GreenInput) -> Value {
    let compile = Obj::new()
        .put("ran", input.compile.ran)
        .put("ok", input.compile.ok)
        .opt("detail", input.compile.detail.clone())
        .done();
    let results = input
        .results
        .iter()
        .fold(Obj::new(), |out, (rid, result)| {
            out.put(rid, encode_result(result))
        })
        .done();
    let [visual_evidence, no_work, art, pros_only] = GATE_KEYS;
    let gates = Obj::new()
        .opt(
            visual_evidence,
            input.gates.visual_evidence.map(GateOutcome::as_str),
        )
        .opt(no_work, input.gates.no_work.map(GateOutcome::as_str))
        .opt(art, input.gates.art.map(GateOutcome::as_str))
        .opt(pros_only, input.gates.pros_only.map(GateOutcome::as_str))
        .done();
    let unbound = input.unbound.as_ref().map(|unbound| {
        unbound
            .iter()
            .fold(Obj::new(), |out, (rid, u)| {
                out.put(
                    rid,
                    Obj::new()
                        .put("missingObservable", u.missing_observable.clone())
                        .put("told", u.told)
                        .done(),
                )
            })
            .done()
    });
    Obj::new()
        .put("milestoneId", input.milestone_id.as_str())
        .put("mode", input.mode.as_str())
        .put("revision", input.revision.as_str())
        .put("compile", compile)
        .put("tamper", input.tamper.clone())
        .put("own", array(&input.own, encode_row))
        .put("regression", array(&input.regression, encode_row))
        .put("results", results)
        .opt("run", input.run.as_ref().map(encode_run))
        .put("sources", array(&input.sources, encode_source))
        .opt("integrity", input.integrity.as_ref().map(encode_integrity))
        .put("gates", gates)
        .put("proseFailure", input.prose_failure)
        .opt("unbound", unbound)
        .done()
}

pub(super) fn decode_reason(value: &Value) -> GreenReason {
    GreenReason {
        reason_class: word(value, "reasonClass", ReasonClass::parse)
            .unwrap_or(ReasonClass::Unmeasurable),
        code: word(value, "code", GreenReasonCode::parse).unwrap_or(GreenReasonCode::RowUnmeasured),
        detail: js(value, "detail").unwrap_or_default(),
        rid: string(value, "rid"),
        test_name: string(value, "testName"),
        terminal: word(value, "terminal", TerminalKey::parse),
    }
}

pub(super) fn encode_reason(reason: &GreenReason) -> Value {
    Obj::new()
        .put("reasonClass", reason.reason_class.as_str())
        .put("code", reason.code.as_str())
        .put("detail", reason.detail.clone())
        .opt("rid", reason.rid.as_deref())
        .opt("testName", reason.test_name.as_deref())
        .opt("terminal", reason.terminal.map(TerminalKey::as_str))
        .done()
}

/// `{green: true, basis, caveats}` or `{green: false, state, reasons}`.
pub fn encode_judgement(judgement: &Judgement) -> Value {
    match judgement {
        Judgement::Green { basis, caveats } => Obj::new()
            .put("green", true)
            .put("basis", GreenBasis::as_str(*basis))
            .put("caveats", caveats.clone())
            .done(),
        Judgement::NotGreen { state, reasons } => Obj::new()
            .put("green", false)
            .put("state", state.as_str())
            .put("reasons", array(reasons, encode_reason))
            .done(),
    }
}
