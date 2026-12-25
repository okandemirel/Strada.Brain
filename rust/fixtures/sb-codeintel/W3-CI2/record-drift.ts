// Records the drift reports of the original: the text and the `--json` of the framework report
// and of the legacy Core report.
import { validateFrameworkDrift, formatFrameworkDriftReport, scoreDrift } from "../../../../src/intelligence/framework/framework-drift.js";
import { validateDrift, formatDriftReport, validateAgainstBrainReference } from "../../../../src/intelligence/strada-drift-validator.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { int, live, pick, rand, snapshot } from "./snap.js";

const record = recorder("sb-codeintel/W3-CI2/drift");
const json = (report: unknown) => JSON.stringify(report, null, 2).replace(/"validatedAt": "[^"]*"/, '"validatedAt": "$NOW"');

/** A later snapshot that shares much with an earlier one. */
function changed(from: ReturnType<typeof snapshot>) {
  const other = snapshot(from.packageId);
  return Object.fromEntries(Object.entries(from).map(([k, v]) => [k, rand() < 0.5 ? (other as any)[k] : v])) as typeof from;
}

for (let i = 0; i < 80; i++) {
  const previous = i % 9 === 0 ? null : snapshot();
  const current = previous && int(3) > 0 ? changed(previous) : snapshot(previous?.packageId);
  const packageId = i % 7 === 0 ? pick(["core", "mcp"]) : current.packageId;
  record.case(`validate ${i}`, "validate", { packageId, current, previous }, () => {
    const report = validateFrameworkDrift(packageId, live(current), previous ? live(previous) : null);
    return [json(report), formatFrameworkDriftReport(report)];
  });
}
for (let i = 0; i < 24; i++) {
  const s = snapshot("core");
  record.case(`core ${i}`, "core", { snapshot: s }, () => {
    const full = live(s);
    const legacy = validateDrift(full);
    const brain = validateAgainstBrainReference(full);
    return [json(legacy), formatDriftReport(legacy), json(brain), formatFrameworkDriftReport(brain)];
  });
}
for (const [e, w, n] of [[0, 0, 0], [1, 2, 3], [9, 4, 0], [20, 0, 0], [0, 0, 101], [3, 0, 0], [0, 3, 1]] as const) {
  record.case(`score ${e} ${w} ${n}`, "score", { e, w, n }, () => scoreDrift(e, w, n));
}
record.write();
