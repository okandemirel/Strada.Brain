//! `src/agents/providers/billed-call-tripwire.test.ts`: a direct provider call that bypasses
//! the billing path (contract `docs/contracts/provider-call-billing.md`, `direct-provider-call-is-billed`).
//!
//! The TS parses `src/` with the TypeScript AST. Here the Rust sources of every crate
//! (`rust/crates/*/src`) are cut into tokens, so comments and strings do not count, and items
//! under `#[cfg(test)]` are passed over as the TS passes over test files. What counts:
//!   - `x.chat(…)`, `.chat_stream(…)`, `.chat_stream_structured(…)`, with `?`, `unwrap()`,
//!     casts, turbofish or line breaks around them;
//!   - the same method named by path, `IAIProvider::chat` or `<P as IAIProvider>::chat`,
//!     called or only named (the TS's `call`, `apply` and `bind`);
//!   - `stream_or_chat_text(…)`, bare, by path or in parentheses, and any import renaming it.
//!
//! How the TS spellings map: `p?.chat(` is `p?.chat(`; `p.chat?.(` is a call inside `map`; a
//! quoted member is the raw identifier `r#chat`; a template-quoted one is the trait path;
//! `p.chat!(` is `p.unwrap().chat(`; casts are `as`; `call`, `apply` and `bind` are the trait
//! path in its three forms.
//!
//! What it cannot see: a closure or wrapper that calls in an allowlisted file and is used
//! elsewhere, a macro that pastes the method name together, other paid endpoints, and code
//! outside `rust/crates/*/src`.
//!
//! Left with the later units: the list of call sites moved onto the choke point (none of those
//! files is a Rust file yet), and the case that bootstrap installs the ledger.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const PROVIDER_METHODS: [&str; 3] = ["chat", "chat_stream", "chat_stream_structured"];
const STREAM_OR_CHAT: &str = "stream_or_chat_text";

/// Files (under `rust/crates/`) allowed to call a provider directly, with their exact count.
const ALLOWED: [(&str, usize, &str); 14] = [
    (
        "sb-agent/src/agents/orchestrator/supervisor_admission.rs",
        1,
        "the supervisor planning call, billed with record_provider_usage on its reply",
    ),
    (
        "sb-agent/src/agents/orchestrator/synthesis.rs",
        1,
        "the synthesis call, billed with record_provider_usage on its reply",
    ),
    (
        "sb-agent/src/agents/orchestrator/turn_call.rs",
        2,
        "model turns: the silent stream and its non-streaming fallback, billed with \
         record_provider_usage on the reply",
    ),
    (
        "sb-kernel/src/agent_core/routing/consensus/reviewer.rs",
        1,
        "reviewer spend collected per call (usage_entry_of / the error's usage) and billed by \
         the consumer through its consensus usage sink",
    ),
    (
        "sb-budget/src/agents/providers/billed_call.rs",
        2,
        "the choke point: billed_chat and billed_stream_or_chat_text make the call they bill",
    ),
    (
        "sb-contracts/src/agents/providers/provider_interface.rs",
        2,
        "stream_or_chat_text's own body: the unbilled primitive billed_call.rs wraps",
    ),
    (
        "sb-goals/src/goals/decompose/llm_call.rs",
        1,
        "each reply billed through DecomposeOptions.on_usage",
    ),
    (
        "sb-providers/src/agents/providers/fallback_chain/attempt.rs",
        3,
        "a chain calling its members: the consumer bills the chain's reply (served_by, \
         auxiliary_usage, spend), and the health probe bills its own call",
    ),
    (
        "sb-verify/src/agents/autonomy/progress_assessment.rs",
        1,
        "the assessment bills record_auxiliary_usage",
    ),
    (
        "sb-engine/src/agent_core/engine/review.rs",
        2,
        "review and verify calls billed with record_auxiliary_usage",
    ),
    (
        "sb-devtools/src/scripts/ci/live_verify_providers.rs",
        4,
        "scripts/ci/live-verify-providers.mjs, outside the src/ the TS scans: a developer check \
         with no ledger, whose probes are what it runs",
    ),
    (
        "sb-devtools/src/scripts/provider_smoke.rs",
        1,
        "scripts/provider-smoke.mjs, outside the src/ the TS scans: a developer check with no \
         ledger, whose one call is what it runs",
    ),
    (
        "sb-turn/src/agents/providers/selection/chosen_provider.rs",
        5,
        "a pass-through: a boot-time holder calls the wrapper and bills the reply it gets back, \
         so billing here would book it twice",
    ),
    (
        "sb-turn/src/agents/orchestrator_intervention_pipeline/review/clarification.rs",
        1,
        "reviewer calls billed with record_auxiliary_usage; the two reviews share one helper",
    ),
];

/// The engine's own billing calls: a file that also bills through billed_call.rs would count one
/// reply twice.
const SELF_BILLING: [&str; 3] = [
    "record_provider_usage",
    "record_auxiliary_usage",
    "consensus_usage_sink",
];
const BILLED_HELPERS: [&str; 2] = ["billed_chat", "billed_stream_or_chat_text"];

/// A word or a punctuation mark, with its line. `::` is one token.
#[derive(Debug)]
struct Token {
    text: String,
    line: usize,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Cuts Rust source into tokens, dropping comments and the insides of string and char literals.
fn tokens(source: &str) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    let mut out: Vec<Token> = Vec::new();
    let (mut i, mut line) = (0, 1);
    while i < chars.len() {
        let c = chars[i];
        let start = i;
        if c == '/' && at(i + 1) == '/' {
            while i < chars.len() && at(i) != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && at(i + 1) == '*' {
            let mut depth = 0;
            while i < chars.len() {
                if at(i) == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if at(i) == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if c == '"' {
            i += 1;
            while i < chars.len() && at(i) != '"' {
                i += if at(i) == '\\' { 2 } else { 1 };
            }
            i += 1;
        } else if c == '\'' {
            // A char literal; otherwise a lifetime, whose name then reads as a word.
            if at(i + 1) == '\\' {
                i += 3;
                while i < chars.len() && at(i) != '\'' {
                    i += 1;
                }
                i += 1;
            } else if at(i + 2) == '\'' {
                i += 3;
            } else {
                i += 1;
            }
        } else if is_word(c) {
            while is_word(at(i)) {
                i += 1;
            }
            let mut word: String = chars[start..i].iter().collect();
            let hashes = (i..).take_while(|&k| at(k) == '#').count();
            if matches!(word.as_str(), "r" | "br" | "cr") && at(i + hashes) == '"' {
                // A raw string: ends at a quote followed by as many hashes.
                i += hashes + 1;
                while i < chars.len() && !(at(i) == '"' && (1..=hashes).all(|k| at(i + k) == '#')) {
                    i += 1;
                }
                i += 1 + hashes;
            } else {
                if word == "r" && at(i) == '#' && is_word(at(i + 1)) {
                    // A raw identifier names the same thing.
                    let from = i + 1;
                    i = from;
                    while is_word(at(i)) {
                        i += 1;
                    }
                    word = chars[from..i].iter().collect();
                }
                out.push(Token { text: word, line });
            }
        } else if c.is_whitespace() {
            i += 1;
        } else {
            let text = if c == ':' && at(i + 1) == ':' {
                i += 2;
                "::".to_owned()
            } else {
                i += 1;
                c.to_string()
            };
            out.push(Token { text, line });
        }
        let end = i.min(chars.len());
        line += chars[start..end].iter().filter(|&&c| c == '\n').count();
    }
    out
}

/// The tokens without the items under `#[cfg(test)]`.
fn without_test_items(all: Vec<Token>) -> Vec<Token> {
    const MARK: [&str; 7] = ["#", "[", "cfg", "(", "test", ")", "]"];
    let mut out = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let marked =
            all.len() >= i + MARK.len() && MARK.iter().zip(&all[i..]).all(|(m, t)| t.text == *m);
        if !marked {
            out.push(Token {
                text: all[i].text.clone(),
                line: all[i].line,
            });
            i += 1;
            continue;
        }
        i += MARK.len();
        let mut depth = 0_i32;
        while i < all.len() {
            let text = all[i].text.as_str();
            i += 1;
            match text {
                "{" | "(" | "[" => depth += 1,
                ")" | "]" => depth -= 1,
                "}" => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                ";" if depth == 0 => break,
                _ => {}
            }
        }
    }
    out
}

#[derive(Default)]
struct Findings {
    calls: Vec<usize>,
    renamed_imports: Vec<usize>,
    billed: Vec<usize>,
    self_billed: Vec<usize>,
}

fn direct_calls_in(source: &str) -> Findings {
    let all = without_test_items(tokens(source));
    let text = |i: usize| all.get(i).map_or("", |t| t.text.as_str());
    let mut found = Findings::default();
    for (i, token) in all.iter().enumerate() {
        let word = token.text.as_str();
        let before = if i == 0 { "" } else { text(i - 1) };
        if before == "fn" {
            continue;
        }
        let next = text(i + 1);
        let turbofish = next == "::" && text(i + 2) == "<";
        let called = next == "(" || turbofish;
        let direct = if PROVIDER_METHODS.contains(&word) {
            // `.chat(`, or `…::chat` where `chat` is not a module on the way to something else.
            (before == "." && called) || (before == "::" && (next != "::" || turbofish))
        } else {
            word == STREAM_OR_CHAT && (called || (next == ")" && text(i + 2) == "("))
        };
        if direct {
            found.calls.push(token.line);
        }
        if word == STREAM_OR_CHAT && next == "as" && text(i + 2) != STREAM_OR_CHAT {
            found.renamed_imports.push(token.line);
        }
        if called && BILLED_HELPERS.contains(&word) {
            found.billed.push(token.line);
        }
        if called && SELF_BILLING.contains(&word) {
            found.self_billed.push(token.line);
        }
    }
    found
}

// ── the tripwire's matcher, on every spelling of a direct call ──

fn count(snippet: &str) -> usize {
    direct_calls_in(snippet).calls.len()
}

macro_rules! cases {
    ($expected:literal: $($name:ident => $snippet:expr,)*) => {
        $(
            #[test]
            fn $name() {
                assert_eq!(count($snippet), $expected);
            }
        )*
    };
}

cases! { 1:
    counts_a_method_call => "p.chat(s, m, t);",
    counts_an_optional_receiver => "p?.chat(s, m, t);",
    counts_an_optional_call => "p.map(|p| p.chat(s, m, t));",
    counts_a_quoted_member => "p.r#chat(s, m, t);",
    counts_a_template_quoted_member => "IAIProvider::chat(p, s, m, t);",
    counts_a_parenthesized_callee => "(IAIProvider::chat)(p, s, m, t);",
    counts_a_non_null_callee => "p.unwrap().chat(s, m, t);",
    counts_a_cast_receiver => "(p as Rc<dyn IAIProvider>).chat(s, m, t);",
    counts_a_cast_callee => "(IAIProvider::chat as Chat)(p, s, m, t);",
    counts_call => "<dyn IAIProvider>::chat(p, s, m, t);",
    counts_apply => "<P as IAIProvider>::chat(p, s, m, t);",
    counts_bind => "let bound = IAIProvider::chat;",
    counts_a_call_split_over_lines => "provider\n  .chat(\n    s,\n    m,\n    t,\n  );",
    counts_chatstream => "p.chat_stream(s, m, t, on_chunk);",
    counts_chatstreamstructured => "p.chat_stream_structured(s, m, t, on_chunk);",
    counts_streamorchattext => "stream_or_chat_text(p, s, u);",
    counts_streamorchattext_through_a_namespace_import =>
        "provider_interface::stream_or_chat_text(p, s, u);",
    counts_streamorchattext_through_a_quoted_namespace_member =>
        "provider_interface::r#stream_or_chat_text(p, s, u);",
    counts_a_parenthesized_streamorchattext => "(stream_or_chat_text)(p, s, u);",
}

cases! { 0:
    does_not_count_a_line_comment => "// p.chat(s, m, t)",
    does_not_count_a_block_comment => "/* stream_or_chat_text(p, s, u) /* p.chat() */ p.chat() */",
    does_not_count_a_string => r##"let doc = "p.chat(s, m, t)"; let raw = r#"" p.chat()"#;"##,
    does_not_count_a_method_declaration =>
        "impl P { async fn chat(&self, s: &str) -> usize { s.len() } }",
    does_not_count_a_billed_call =>
        "billed_chat(p, b, s, m, t, None); billed_stream_or_chat_text(p, b, s, u, None, None);",
    does_not_count_a_longer_name => "p.chats(s); p.chatty(s); stream_or_chat_textual(p);",
    cannot_see_a_method_taken_into_a_variable => "let f = p.chat; f(s, m, t);",
    cannot_see_a_destructured_method => "let P { chat, .. } = p; chat(s, m, t);",
}

#[test]
fn sees_streamorchattext_imported_under_another_name() {
    let found = direct_calls_in("use provider_interface::stream_or_chat_text as soct;");
    assert_eq!(found.renamed_imports.len(), 1);
}

// ── direct provider calls go through the billing path ──

/// `rust/crates`.
fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            source_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The tree, read once and shared by the cases.
fn scanned() -> &'static [(String, Findings)] {
    static SCANNED: OnceLock<Vec<(String, Findings)>> = OnceLock::new();
    SCANNED.get_or_init(|| {
        let root = crates();
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&root).unwrap() {
            let src = entry.unwrap().path().join("src");
            if src.is_dir() {
                source_files(&src, &mut files);
            }
        }
        files.sort();
        // The original skips `src/tests/`, its test helpers; these are their port.
        let helpers = root.join("sb-testkit").join("src").join("tests");
        files
            .iter()
            .filter(|path| !path.starts_with(&helpers))
            .map(|path| {
                let relative = path.strip_prefix(&root).unwrap();
                let name: Vec<_> = relative
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect();
                let source = std::fs::read_to_string(path).unwrap();
                (name.join("/"), direct_calls_in(&source))
            })
            .collect()
    })
}

fn calls_of(file: &str) -> usize {
    scanned()
        .iter()
        .find(|(name, _)| name == file)
        .map_or(0, |(_, f)| f.calls.len())
}

#[test]
fn scans_the_source_tree_a_scan_that_found_nothing_would_pass_vacuously() {
    assert!(scanned().len() > 250, "{}", scanned().len());
    assert!(calls_of("sb-budget/src/agents/providers/billed_call.rs") > 0);
}

#[test]
fn no_file_outside_the_allowlist_calls_a_provider_directly() {
    let offenders: Vec<String> = scanned()
        .iter()
        .filter(|(name, f)| !f.calls.is_empty() && !ALLOWED.iter().any(|a| a.0 == name))
        .map(|(name, f)| format!("rust/crates/{name}: lines {:?}", f.calls))
        .collect();
    assert!(
        offenders.is_empty(),
        "bill the call with billed_chat / billed_stream_or_chat_text and name who pays: {offenders:#?}"
    );
}

#[test]
fn every_allowlisted_file_makes_exactly_the_calls_its_reason_covers() {
    let counted: Vec<(&str, usize)> = ALLOWED.iter().map(|a| (a.0, calls_of(a.0))).collect();
    let expected: Vec<(&str, usize)> = ALLOWED.iter().map(|a| (a.0, a.1)).collect();
    assert_eq!(
        counted, expected,
        "a new direct call in an allowlisted file needs its own billing, or lower the count"
    );
    assert!(ALLOWED.iter().all(|a| !a.2.is_empty()));
}

#[test]
fn nobody_imports_streamorchattext_under_another_name() {
    let renamed: Vec<(&String, &Vec<usize>)> = scanned()
        .iter()
        .filter(|(_, f)| !f.renamed_imports.is_empty())
        .map(|(name, f)| (name, &f.renamed_imports))
        .collect();
    assert!(renamed.is_empty(), "{renamed:?}");
}

#[test]
fn no_file_bills_one_call_twice_through_billed_call_ts_and_through_the_engines_own_billing() {
    let both: Vec<String> = scanned()
        .iter()
        .filter(|(_, f)| !f.billed.is_empty() && !f.self_billed.is_empty())
        .map(|(name, f)| {
            format!(
                "{name}: billed {:?} and self-billed {:?}",
                f.billed, f.self_billed
            )
        })
        .collect();
    assert!(both.is_empty(), "{both:#?}");
    // The matcher does see both kinds, so the list above is not empty by blindness.
    let seen = direct_calls_in("billed_chat(p); deps.record_auxiliary_usage(u);");
    assert_eq!((seen.billed.len(), seen.self_billed.len()), (1, 1));
}
