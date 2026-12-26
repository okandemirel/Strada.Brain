// Records F3-DIFF item 2: the workload scores for context windows whose `Math.log10` shows in
// them. `rust/crates/sb-providers/tests/f3_diff_context_score.rs` runs the same cases.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-providers/F3-DIFF/record-score.ts \
//     rust/fixtures/sb-providers/F3-DIFF/score-cases.json
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { getProviderIntelligenceSnapshot } from "../../../../src/agents/providers/provider-knowledge.js";

const out = recorder("F3-DIFF-score");
for (const window of [0, 1, 4000, 4591, 5268, 5427, 5888, 8192, 21298, 22033, 24668, 25514, 26008, 44000, 44218, 50118, 80114, 85639, 88034, 88505, 89404, 100437, 109521, 128000, 149700, 153395, 193834, 200000, 1000000, 2000000]) {
  out.case(`a window of ${window}`, "score", { window }, () =>
    getProviderIntelligenceSnapshot("nobody", undefined, undefined, { contextWindow: window }).workloadScores);
}
out.write();
