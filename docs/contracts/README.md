# Contracts

Each contract here is a behaviour that broke once and was then pinned. A
contract names three things: the single place its behaviour lives, what not to
do, and the test that fails when the rule is broken. Open the contract
**before** you change code in its area. The "Read when" column says when that
is.

| Contract | Scope | Read when |
| --- | --- | --- |
| [path-containment](path-containment.md) | Whether a path lies inside a project, lease, vault or install root | Writing any "inside / under / within" check; comparing a realpath with a typed path; something is called "outside the project" that is not |
| [esm-no-require](esm-no-require.md) | Loading modules in this ESM package | Writing `require(`, a lazy or optional import, or a try/catch around a load; a capability reads "unavailable" with no logged error |
| [gate-needs-an-asker](gate-needs-an-asker.md) | `[STRADA …]` gates and the prompt sentences that ask for what they judge | Adding, renaming or tightening a gate; editing a planner or knowledge-prompt rule or a Strada tool description; a run fails the same gate sprint after sprint |
| [test-integrity](test-integrity.md) | Changing an existing test: removing, skipping, commenting out or rewriting a case or assertion; moving a ratchet's pinned number | Before editing a test because it fails; before any skip/only/todo; before raising a BASELINE or PINNED number; when check-test-integrity prints |
| [file-size](file-size.md) | How long a source file under `src/` may grow | Adding code to a file near or over 1,000 lines; when the size ratchet names a file |
| [governance](governance.md) | The files that enforce the rules: the commit checker, hooks, workflows, contracts | Before changing the checker, a hook, a workflow, a contract or src/contracts.test.ts; when the checker prints 'governed file changed' |
| [clean-checkout](clean-checkout.md) | What a test run may leave in the checkout it runs from: no new `.strada…` runtime entry at its root | A test builds a config, store, vault or lock from defaults or a hand-made env; a test resolves a runtime path against `process.cwd()`; when the worker setup fails a file with 'left … in the checkout it runs from' |
| [dist-readers](dist-readers.md) | Tests that read, run or import this repository's compiled `dist/`: each fails asking for `npm run build`, the phrase the gates' build step selects readers by | Writing a test that reads a file under the repository's `dist/`; changing `READS_BUILD` in `scripts/ci/dist-build.mjs`; when `src/tests/dist-readers.test.ts` names a file |
| [provider-call-billing](provider-call-billing.md) | Every call from `src/` that reaches an LLM provider outside the engine's model turns: who pays, and the one path that bills it | Writing `provider.chat(`, `.chatStream(`, `streamOrChatText(` or `billedChat(`; when the billing tripwire names a file; a budget wall or /api/metrics reads lower than the provider's bill |
| [wall-clock-assertions](wall-clock-assertions.md) | Tests that assert an upper bound on wall-clock time they measured (pinned per file, only goes down), and gates detectors that walk the repository inside a test (each carries its own limit) | Writing `expect(Date.now() - t).toBeLessThan(…)` or any assertion on how long something took; adding a detector to `DETECTORS` in `scripts/ci/gates.mjs`; when `src/tests/wall-clock-assertions.test.ts` names a file; a test fails with 'Test timed out' on a loaded machine |
| [fix-needs-a-red-test](fix-needs-a-red-test.md) | `fix(...)` commits that change source code: each touches a test vitest runs, and putting back any one of its source files turns that test red | Before you commit a `fix(...)`; when the 'fix guarded' gate or `scripts/ci/check-fix-guarded.mjs` names a file; before you write a `Fix-Unguarded:` line; when QA says a test stays green with the fix reverted |
| [provider-key-literals](provider-key-literals.md) | Every publishable file: no plain text a provider-key pattern of the sanitizer (`DEFAULT_SECRET_PATTERNS`) matches; tests build fake keys with `fakeKey()` | Writing a fake API key, token or webhook URL into a test, fixture or doc; adding an entry to `DEFAULT_SECRET_PATTERNS`; when `src/tests/provider-key-literals.test.ts` names a file; when GitHub secret scanning reports a key |

## Adding a contract

- **When to write one.** Write a contract when the same mistake has been made
  twice, or once at real cost. A decision that was discussed and settled is not
  a contract. A one-off mistake goes nowhere.
- **Anatomy.**
  - The frontmatter holds `id` (the file name), `status` (`active` or `draft`),
    `scope`, `read_trigger`, `keywords`, an optional `single_producer`
    (`{"file", "exports"}`), and `rules`.
  - Each rule has a content-keyed `id` (never a position such as `dn-2`), a
    `severity` (`error` or `warn`), its `text`, and a `detector`.
  - The body has three sections: `## Single producer`, `## Caller rules` and
    `## Don't`. Each rule's id appears on its Don't line as `{#id}`.
- **Every rule needs a detector.** `src/contracts.test.ts` refuses a rule that
  has none. Today the one detector kind is `vitest`: a test file that fails
  when the rule is broken and names `docs/contracts/<id>.md` in its text. A
  detector may not contain `.skip(`, `.only(` or `.todo(`.
- **Frontmatter format.** Frontmatter is YAML, and every structured value is
  written in JSON flow style (`["a", "b"]`, `{"k": "v"}`). This lets the
  checker read it without a YAML library.
- **Drafts cannot gate.** A `draft` contract may not carry an `error` rule.
- **What changes with a new contract.**
  - Add a row to the table above.
  - Add at most one row to the router table in `AGENTS.md`, and only if the
    area is touched weekly.
  - Update the pinned counts in `src/contracts.test.ts`. A count that moves
    shows up in the diff, so a rule cannot quietly stop gating.
  - Add each rule's detector to `DETECTORS` in `scripts/ci/gates.mjs`. The
    gates otherwise run it only when `vitest related` selects it, and a
    detector that scans the tree imports nothing it guards.
