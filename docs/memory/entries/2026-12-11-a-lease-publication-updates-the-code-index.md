---
id: a-lease-publication-updates-the-code-index
kind: decision
tier: 1
status: active
topics: ["learning-memory", "agent-loop"]
paths: ["src/agents/multi/lease-code-index.ts", "src/agents/multi/workspace-lease-manager.ts", "src/agents/multi/workspace-change-review.ts", "src/rag/rag-pipeline.ts", "src/core/bootstrap-stages/workspace-lease-setup.ts", "src/agents/tools/rag-index.ts"]
purpose: "stop a path that writes the checkout in bulk from leaving the shared code index behind, from blocking or undoing the write over it, and from indexing lease bytes; stop a full index from undoing an update made while it runs"
summary: "Every bulk write of the checkout (a lease's commit, the boot salvage, an undo of published changes) updates the shared code index through one point, indexChangedFiles in lease-code-index.ts, after the write lock is free: what is on disk decides, awaited up to 30 s, a failure is one warning. RAGPipeline applies one file's updates in call order, and a full index's sweep leaves files updated since it began. A tripwire test holds every lock-taking writer to the point."
decided_on: 2026-12-11
supersedes: null
superseded_by: null
conflicts_with: []
links: {"contracts": ["file-size"], "commits": []}
---
## Context

One RAG pipeline serves every run of the process. Bootstrap indexes the
checkout at start, and since board task #138 a run in a lease indexes that
checkout too, never its copy. Board task #140 measured that nothing
re-indexed when a lease published (`lease-code-index.test.ts`, before the
fix): after a commit that added one C# file and changed another, the root
run's `code_search` did not find the new file, and it answered with the
changed file's old content.

Board task #141 measured the other two bulk writers the same way. After an
undo of a publication, `code_search` still returned the deleted file and the
undone content. After the boot salvage wrote a crashed run's file into the
checkout, `code_search` did not find it. And bootstrap's background
`indexProject`, which the salvage runs beside, undid updates made while it
ran: its sweep dropped a file published after its glob, its own update of a
file landed over a newer one, and a file an undo removed came back
(`rag-pipeline-concurrent-index.test.ts`).

## Decision

- **One point: `indexChangedFiles(index, checkout, paths, change)`** in
  `lease-code-index.ts`. A writer names the files it wrote or removed, and
  what is on disk decides: a file that is there is indexed with its bytes, one
  that is gone is dropped. Keys and content come from the checkout (#138's
  path rule), never from a lease.
- **Its callers.** A lease's `commit()` passes its own result through
  `indexPublishedFiles` (written, and the deletions it applied; nothing when
  it published into another lease). The boot salvage calls it once for every
  orphan it committed. `applyUndo` calls it with what it restored and deleted.
- **Order.** Each writer calls it after it has released the project write
  lock. It is awaited up to `INDEX_WAIT_MS` (30 s), then finishes in the
  background with a warning. A failure is one warning: never a rollback and
  never an entry in `failed`.
- **Where the undo finds the index.** The dashboard holds no index. A
  `WorkspaceLeaseManager` built with `codeIndex` registers it for its checkout
  (`registerCheckoutCodeIndex`) and unregisters it at dispose; the undo asks
  `checkoutCodeIndex(projectRoot)`. Bootstrap's two managers (runtime and
  agents stage) register the same pipeline.
- **The index applies one file's updates in call order** (`RAGPipeline`,
  `inTurn`): `indexFile`, `removeFile`, a full index's turn at a file (it
  reads the file in that turn) and its sweep's removal.
- **A full index's sweep leaves a file whose update was asked for after the
  walk began.** A file deleted and not touched since is still dropped.
- **Tripwire.** `tree-change-index-tripwire.test.ts` parses `src/`: every
  function that takes the project write lock or calls `commitLease` must call
  the point, or be listed in `UNROUTED` with its reason. The list only
  shrinks.

## Rejected alternatives

- **A hook at each caller** (delegation-manager, background-executor's two
  commit sites, dispose). Four copies of one rule; a fifth caller would miss
  it. The manager produces the result, so it owns the hook.
- **Re-index the whole project after a publication or an undo.** That costs
  a glob and a hash of every file per write, for what the writer already
  lists. It also races `indexProject`'s deletion sweep.
- **Fire-and-forget.** The run that published, and a delegate started right
  after it, would search before the index had the code.
- **Unbounded await.** Ollama embeddings use a plain `fetch` with no timeout.
  A stuck provider would hold a task's publication for minutes.
- **Roll back the write, or report the file in `failed`, when indexing
  fails.** The checkout is the truth and the index is a copy that the next
  full index rebuilds. Every caller reads `failed` as lost work and keeps the
  lease for salvage.
- **Pass the index to the undo through the dashboard.** It needs the
  dashboard server, its route and bootstrap to carry the pipeline, for a
  value the lease manager of the same checkout already holds.
- **Look every writer's index up in the registry,** the lease commit's too.
  A manager built with no index would then index into another manager's; the
  manager passes its own.
- **One index update per salvaged orphan.** A stuck provider would cost 30 s
  per orphan while the first lease of the boot waits on the salvage.
- **A check before the store instead of per-file order** ("skip the walk's
  write if a newer update was asked for"). The vector stores await inside
  `removeByFile` and `upsert`, so the two can still interleave, and a newer
  call that found its content already indexed left the walk's earlier removal
  as a hole.
- **A sweep that compares with the index's files as they were before the
  glob.** A file the index had, missing at the glob and published back while
  the walk ran, would still be dropped.

## Consequences

- `rag_index`'s lease note says a lease's edits become searchable when it
  publishes them into the project.
- Known gaps, listed in the tripwire's `UNROUTED`: the background executor's
  merge of a run's delivered branches (`git merge`), and the campaign's
  acceptance checks written, restored and removed in the checkout. The next
  full index picks their files up.
- Not seen by the tripwire: writers that take neither the lock nor a lease,
  such as a run's own file tools when it runs without a lease, and a person's
  or the Unity editor's edits.
