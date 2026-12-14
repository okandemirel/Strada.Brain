---
id: a-replacement-path-is-measured-against-the-old-one
kind: guideline
tier: 1
status: active
topics: ["process", "evidence"]
paths: ["src/**"]
purpose: "Stop a new production path from silently dropping something the old path guaranteed."
summary: "Before replacing a production path, count what the old one provided, run the same inputs on origin/main and on the branch, and write every changed result into the handoff summary"
decided_on: 2026-12-14
supersedes: null
superseded_by: null
conflicts_with: []
links: {"contracts": [], "commits": []}
---
## Context
Five times a change replaced or added a path and lost something the old one provided; each time the reviewer found it, not the author. Three examples: #41 (the verification gate opened early on a new signal, so unverified work was reported done; three QA rejections, each a different input of the same decision), #90 (the fallback chain lost the spending member's name on failure, so the cost model priced with a fallback tariff), and #72 (memory merge and chain health probes bypassed the single billing path, which had to be restored). What went missing was a guarantee: single billing, the correct name, a gate staying closed.

## Decision
Before changing a production path, list what the old path provides (outputs, side effects, guarantees, what stays closed). Run the same inputs on `origin/main` and on the branch, and compare. Write every result that changed, and why that is intended, in the handoff summary. A guarantee with no input that exercises it is not yet counted as kept.

## Rejected alternatives
- **A full-diff gate against main on every change.** Most diffs are intended; the gate would be noise, be bent to green, and cost a run per change.
- **A lesson at tier 1 / a contract detector for the class.** It does not yet meet the bar of a recurring, costly, detectable mistake: the guarantees differ each time, so a detector would be a one-off per case.

## Consequences
The handoff summary names the inputs run on both sides and the results that changed. A reviewer who finds a lost guarantee asks for that comparison first.
