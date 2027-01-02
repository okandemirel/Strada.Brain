// `trackAndRecordToolResults` of the original over the real trackers, for calls whose arguments
// are `null`, a list or a text: what it throws, and how many results it had emitted by then.
import { mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { trackAndRecordToolResults } from "../../../../src/agents/orchestrator-tool-execution.js";
import { SelfVerification } from "../../../../src/agents/autonomy/self-verification.js";
import { StradaConformanceGuard } from "../../../../src/agents/autonomy/strada-conformance.js";
import { TaskPlanner } from "../../../../src/agents/autonomy/task-planner.js";
import { ErrorRecoveryEngine } from "../../../../src/agents/autonomy/error-recovery.js";
import { ExecutionJournal } from "../../../../src/agents/autonomy/execution-journal.js";

const root = realpathSync(mkdtempSync(join(tmpdir(), "null1v-")));
createLogger("error", join(root, "log"));
pin({ now: 1_800_000_000_000, seed: 5 });
const rec = recorder("W12-NULL1-tracking");

const names = [
  "file_write", "file_edit", "file_delete", "file_rename", "file_create", "file_delete_directory",
  "shell_exec", "strada_create_component", "strada_create_module", "unity_create_script",
  "unity_bind_sprite", "unity_place_prefab", "unity_generate_sprite", "unity_scene_build",
  "batch_execute", "file_read", "git_push", "dotnet_build", "dotnet_test", "unity_verify_change",
  "unity_console_read", "vault_search", "my_build", "unknown_tool",
];
for (const name of names) {
  for (const [label, input] of [["null", null], ["list", ["a"]], ["text", "x"]] as const) {
    for (const isError of [false, true]) {
      let emitted = 0;
      const call = { id: "tc1", name, input };
      const first = { id: "tc0", name: "file_read", input: { path: "a.cs" } };
      rec.case(`${name} ${label}${isError ? " failed" : ""}`, "track", { name, input, isError }, () => {
        const params: any = {
          chatId: "c", toolCalls: [first, call],
          toolResults: [{ toolCallId: "tc0", content: "one" }, { toolCallId: "tc1", content: "ran", isError }],
          taskPlanner: new TaskPlanner(), selfVerification: new SelfVerification(),
          stradaConformance: new StradaConformanceGuard({ coreInstalled: true } as never),
          errorRecovery: new ErrorRecoveryEngine(), executionJournal: new ExecutionJournal("task"),
          agentPhase: "executing", providerName: "p", emitToolResult: () => { emitted += 1; },
        };
        try {
          trackAndRecordToolResults(params);
          return { emitted };
        } catch (error: any) {
          return { emitted, thrown: String(error.name), message: String(error.message) };
        }
      });
    }
  }
}
rec.write();
rmSync(root, { recursive: true, force: true });
process.exit(0);
