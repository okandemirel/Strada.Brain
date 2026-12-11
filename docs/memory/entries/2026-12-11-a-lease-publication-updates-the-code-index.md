---
id: a-lease-publication-updates-the-code-index
kind: decision
tier: 1
status: active
topics: ["learning-memory", "agent-loop"]
paths: ["src/agents/multi/lease-code-index.ts", "src/agents/multi/workspace-lease-manager.ts", "src/core/bootstrap-stages/workspace-lease-setup.ts", "src/agents/tools/rag-index.ts"]
purpose: "stop the code-index update after a lease publication from moving into each commit caller, from blocking or undoing a publication, and from indexing lease bytes"
summary: "A workspace lease's commit() updates the shared code index from its own result (written -> indexFile, applied deletions -> removeFile), keyed and read from the checkout, only when it published into the checkout; awaited up to 30 s, a failure is one warning and never a rollback or a `failed` entry."
decided_on: 2026-12-11
supersedes: null
superseded_by: null
conflicts_with: []
links: {"contracts": ["file-size"], "commits": []}
---
## Context

One RAG pipeline serves every run of the process. Bootstrap indexes the
checkout at start, and since board task #138 a run in a lease indexes that
checkout too, never its copy. Nothing re-indexed when a lease published.
Measured (board task #140, `lease-code-index.test.ts`, before the fix): after
a commit that added one C# file and changed another, the root run's
`code_search` did not find the new file, and it answered with the changed
file's old content. The only callers of `indexFile`/`indexProject` were
bootstrap and `rag_index`.

## Decision

- **One hook, in the lease's `commit()`** (`WorkspaceLeaseManager`, option
  `codeIndex`). The logic is in `lease-code-index.ts`. Both production
  managers get the pipeline through `createWorkspaceLeaseManager`: the runtime
  stage's (background executor tasks) and the agents stage's (delegates).
- **The commit's own result is the input.** `written` .cs files are indexed
  and applied `deleted` files are dropped. Nothing else is read: conflicts,
  refused files and failed writes are not in `written`, and `removed` files
  are still in the checkout.
- **#138's path rule.** The key is `resolve(leaseOwnerRootOf(lease), rel)`,
  the key bootstrap's glob gives the file. The content is read from the
  checkout.
- **Only a publication into the checkout counts.** A delegate seeded from its
  caller's lease publishes into that lease. The index is left alone, and the
  files come in when the outer lease publishes.
- **Order.** The update runs after the commit has released the project write
  lock. It is awaited so the next run finds the code, up to `INDEX_WAIT_MS`
  (30 s), then it finishes in the background with a warning. It stops after
  the first failure. A failure is one warning.

## Rejected alternatives

- **A hook at each caller** (delegation-manager, background-executor's two
  commit sites, dispose). Four copies of one rule; a fifth caller would miss
  it. The manager produces the result, so it owns the hook.
- **Re-index the whole project after a publication.** That costs a glob and a
  hash of every file per commit, for what the commit already lists. It also
  races `indexProject`'s deletion sweep.
- **Fire-and-forget.** The run that called `commit()`, and a delegate started
  right after it, would search before the index had the code.
- **Unbounded await.** Ollama embeddings use a plain `fetch` with no timeout.
  A stuck provider would hold a task's publication for minutes.
- **Roll back the publication, or report the file in `failed`, when indexing
  fails.** The checkout is the truth and the index is a copy that the next
  full index rebuilds. Every caller reads `failed` as lost work and keeps the
  lease for salvage.

## Consequences

- `rag_index`'s lease note now says a lease's edits become searchable when it
  publishes them into the project.
- Not covered: the boot-time salvage of an orphaned lease (it calls
  `commitLease` directly). The next full index picks those files up.
- Not covered: a publication that lands while bootstrap's background
  `indexProject` is still running can be dropped by that index's deletion
  sweep, which only knows its own glob.
