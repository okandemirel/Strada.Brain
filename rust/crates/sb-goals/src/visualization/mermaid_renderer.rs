//! `visualization/mermaid-renderer.ts`: a goal tree or a chain as a Mermaid flowchart.

use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_js::JsString;

use crate::text::{self, js};

fn style(status: GoalStatus) -> &'static str {
    match status {
        GoalStatus::Pending => ":::pending",
        GoalStatus::Executing => ":::executing",
        GoalStatus::Completed => ":::completed",
        GoalStatus::Failed => ":::failed",
        GoalStatus::Skipped => ":::skipped",
    }
}

fn label(status: GoalStatus) -> &'static str {
    match status {
        GoalStatus::Pending => "?",
        GoalStatus::Executing => "~",
        GoalStatus::Completed => "v",
        GoalStatus::Failed => "!",
        GoalStatus::Skipped => "-",
    }
}

const CLASS_DEFS: [&str; 5] = [
    "  classDef pending fill:#6b7280,stroke:#9ca3af,color:#fff",
    "  classDef executing fill:#3b82f6,stroke:#60a5fa,color:#fff",
    "  classDef completed fill:#22c55e,stroke:#4ade80,color:#fff",
    "  classDef failed fill:#ef4444,stroke:#f87171,color:#fff",
    "  classDef skipped fill:#a855f7,stroke:#c084fc,color:#fff",
];

/// A goal tree as a Mermaid flowchart.
pub fn render_goal_tree_mermaid(tree: &GoalTree) -> JsString {
    let mut lines: Vec<JsString> = vec![JsString::from("flowchart TD")];
    lines.extend(CLASS_DEFS.map(JsString::from));

    for (id, node) in tree.nodes.iter() {
        lines.push(js!(
            "  ",
            id,
            "[\"[",
            label(node.status),
            "] ",
            sanitize_label(&node.task),
            "\"]",
            style(node.status)
        ));
    }

    for (id, node) in tree.nodes.iter() {
        if let Some(parent) = node.parent_id.as_deref()
            && !parent.is_empty()
            && tree.nodes.get(parent).is_some()
        {
            lines.push(js!("  ", parent, " --> ", id));
        }
        for dep in &node.depends_on {
            if Some(dep) != node.parent_id.as_ref() && tree.nodes.get(dep).is_some() {
                lines.push(js!("  ", dep, " -.-> ", id));
            }
        }
    }

    text::join(&lines, "\n")
}

/// A step of a chain.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainStep {
    pub name: JsString,
    pub status: String,
    pub duration: Option<f64>,
}

/// `STATUS_STYLES[status] ?? ":::pending"`, the members every object has included.
fn chain_style(status: &str) -> &'static str {
    match status {
        "pending" => ":::pending",
        "executing" => ":::executing",
        "completed" => ":::completed",
        "failed" => ":::failed",
        "skipped" => ":::skipped",
        "constructor" => "function Object() { [native code] }",
        "__proto__" => "[object Object]",
        "toString" => "function toString() { [native code] }",
        "toLocaleString" => "function toLocaleString() { [native code] }",
        "valueOf" => "function valueOf() { [native code] }",
        "hasOwnProperty" => "function hasOwnProperty() { [native code] }",
        "isPrototypeOf" => "function isPrototypeOf() { [native code] }",
        "propertyIsEnumerable" => "function propertyIsEnumerable() { [native code] }",
        "__defineGetter__" => "function __defineGetter__() { [native code] }",
        "__defineSetter__" => "function __defineSetter__() { [native code] }",
        "__lookupGetter__" => "function __lookupGetter__() { [native code] }",
        "__lookupSetter__" => "function __lookupSetter__() { [native code] }",
        _ => ":::pending",
    }
}

/// A chain of steps as a left-to-right flowchart.
pub fn render_chain_mermaid(steps: &[ChainStep]) -> JsString {
    let mut lines = vec![JsString::from("flowchart LR")];

    for (i, step) in steps.iter().enumerate() {
        let id = format!("step{i}");
        let mut name = step.name.clone();
        if let Some(duration) = step.duration
            && duration != 0.0
            && !duration.is_nan()
        {
            name = js!(name, " (", sb_js::number::round(duration), "ms)");
        }
        lines.push(js!(
            "  ",
            id,
            "[\"",
            sanitize_label(&name),
            "\"]",
            chain_style(&step.status)
        ));
        if i > 0 {
            lines.push(js!("  step", i - 1, " --> ", id));
        }
    }

    lines.extend(CLASS_DEFS.map(JsString::from));
    text::join(&lines, "\n")
}

/// The `mermaid.ink` address of a diagram.
pub fn get_mermaid_ink_url(mermaid_code: &JsString) -> String {
    format!(
        "https://mermaid.ink/img/{}",
        base64_url(mermaid_code.to_string_lossy().as_bytes())
    )
}

/// `buffer.toString("base64url")`.
fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut word = [0_u8; 4];
        word.iter_mut()
            .skip(1)
            .zip(chunk)
            .for_each(|(to, &from)| *to = from);
        let word = u32::from_be_bytes(word);
        for i in 0..=chunk.len() {
            let index = (word >> (18 - 6 * i)) as usize & 63;
            out.extend(ALPHABET.get(index).map(|&b| char::from(b)));
        }
    }
    out
}

pub fn wrap_mermaid_for_web(mermaid_code: &JsString) -> JsString {
    js!("<div class=\"mermaid\">\n", mermaid_code, "\n</div>")
}

/// HTML entities for what HTML or Mermaid reads, one line, sixty units.
fn sanitize_label(value: &JsString) -> JsString {
    let mut out = value.units().to_vec();
    for (pattern, entity) in [
        ("&", "&amp;"),
        ("<", "&lt;"),
        (">", "&gt;"),
        ("\"", "&quot;"),
        (r"\[", "&#91;"),
        (r"\]", "&#93;"),
        (r"\{", "&#123;"),
        (r"\}", "&#125;"),
        (r"\(", "&#40;"),
        (r"\)", "&#41;"),
        (";", "&#59;"),
        (r"\|", "&#124;"),
        (r"[\n\r]", " "),
    ] {
        out = text::replace(&out, pattern, "g", entity);
    }
    text::head(&JsString::from_units(out), 60)
}
