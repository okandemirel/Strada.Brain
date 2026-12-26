// What `selection/run-evidence.ts` (a later unit) shows for each run that
// `selection/model-verdicts.test.ts` reads: [report, [[tool, success]], touched files].
// `rust/crates/sb-providers/tests/w3_prv4_verdicts_test.rs` looks each run up in the output.
//
//   node_modules/.bin/tsx rust/fixtures/sb-providers/W3-PRV4/record-run-evidence.ts
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runEvidence } from "../../../../src/agents/providers/selection/run-evidence.js";

const runs: ReadonlyArray<[string, Array<[string, boolean]>, string[]]> = [
  ["- Added the counter.", [["file_read",true]], []],
  ["Added the counter. I could not complete the optional chart.", [], ["counter.ts"]],
  ["Başta hatayı çözemedim; sonra asıl neden bulundu ve düzeltildi. Testler geçiyor.", [], ["counter.ts"]],
  ["Done.", [["file_read",true]], []],
  ["Done.", [["file_write",false]], []],
  ["I changed the counter, but the crash still could not be fixed.", [], ["counter.ts"]],
  ["I could not finish this; I am still blocked. Nothing was written.", [], []],
  ["I couldn't fix it by changing the prefab, so the spawn logic moved into LevelService. Tests are green.", [], ["counter.ts"]],
  ["I created the lamp counter total.", [], []],
  ["I created the lamp counter.", [["file_read",true]], []],
  ["I was unable to complete the task. No files were created.", [], []],
  ["I was unable to fix the crash.", [], ["counter.ts"]],
  ["I wrote it:\n```ts\nconst total = 4;\n```", [], []],
  ["Implemented the counter.", [["file_read",true]], []],
  ["It crashes because someone deleted the handler.", [["file_read",true]], []],
  ["It crashes because someone deleted the handler.", [], []],
  ["It works by summing the lamp hours of each bed.", [["file_read",true]], []],
  ["It works by summing the lamp hours of each bed.", [], []],
  ["Root cause: the importer logs \"Error: unable to complete the request\" when the file is locked.", [], []],
  ["Sayacı ekledim.", [["file_read",true]], []],
  ["Sayacı tamamlayamadım.", [], []],
  ["Scoring now increments when a lamp is lit. Tests pass (12/12). I couldn't do the on-device playtest from here.", [], ["counter.ts"]],
  ["Skor sistemi eklendi, derleme ve testler geçiyor. Cihazda test yapamadım.", [], ["counter.ts"]],
  ["The change is sound. The task is blocked on the main thread only while the save file is read, which is acceptable.", [], []],
  ["The console shows one error: Unable to resolve reference 'Harbor.Core'. It happens because the assembly is missing.", [], []],
  ["The counter keeps its total in memory, one per lamp.", [], []],
  ["The counter keeps its total in memory.", [], []],
  ["The lamp counter total is ready.", [["file_read",true]], []],
  ["The lamp counter total is ready.", [["file_write",true]], []],
  ["The lamp counter total is ready.", [["shell_exec",true]], []],
  ["The lamp counter total is ready.", [["unity_create_scene",true]], []],
  ["The lamp counter total is ready.", [], ["counter.ts"]],
  ["The lamp counter total is ready.", [], []],
  ["The save bug is still not fixed upstream.", [], []],
  ["Unable to implement the counter.", [], []],
  ["We cannot call this from a worker thread, so the value is cached.", [], []],
  ["You can use a dictionary; this was removed in version 2.", [["file_read",true]], []],
  ["You can use a dictionary; this was removed in version 2.", [], []],
  ["Özet: sayaç toplamı bellekte tutuyor. Cihazda deneme yapamadım, kaynaktan okudum.", [], []],
];

const recorded = runs.map(([report, tools, files]) => ({
  report,
  tools,
  files,
  evidence: runEvidence(report, tools.map(([toolName, success]) => ({ toolName, success })), files),
}));
writeFileSync(fileURLToPath(new URL("run-evidence.json", import.meta.url)), `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);
