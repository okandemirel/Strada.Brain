# Writer B: campaign/requirement-identity.ts

## Files and lines
- `src/campaign/requirement-identity.ts` (724 lines) -> `campaign/requirement_identity.rs` (re-exports) and
  `campaign/requirement/{normalize,fingerprint,codec,reconcile}.rs` (731 lines).
- Tests: `tests/requirement_identity.rs` (22), `tests/requirement_identity_closure.rs` (8), `tests/replay_b.rs`.
- Fixtures: `record-b.ts`, `cases-b.json` (2159), `heldout-b.json` (2140), `ported-b.txt`. Node 26.15.0.

## Left out
- `isCosmeticRewording` (lines 350-368). `grep -rnw isCosmeticRewording src scripts`: only its definition and
  comments in requirement-identity.ts, and the two test files. Its rule cases assert `content_fingerprint`.
- `reconcileDeferred` is a field of `types.ts`, not of this file. A requirement tail with keys this codec does
  not know reads as before.
- Cases about `requirementKey`, the planner and the manager: listed in `ported-b.txt`. No trait mock is used,
  since each asserts that later code's own behaviour. `directive-no-audit.test.ts` (all 4) reads
  campaign-manager.ts, which has no Rust counterpart on the base.

## Async
None in the original file, none in the port: no await points.

## As the original has it, and differences of shape
- `stemWord` looks words up in a plain object, so `constructor` (and, called directly, the other inherited
  members) answers with a function; the port answers with that function's text, which is what the fingerprint
  joins and hashes.
- `/[^s]s$/u` does not match behind an astral character in V8; the port matches that (found by held-out cases).
- Requirement texts are `&str`: nothing in this file cuts inside a surrogate pair. A lone surrogate cannot be
  passed in.
- Regex failures (backtracking) come back as `Result<_, JsError>`.
- `ReconcileInput.previous` / `proven` default to empty instead of being optional; `identifyRequirements`
  returns the struct `Identified`.

## Lower crates
No additions. `src/re.rs` is unchanged.
