// The original's Codex spawner on this machine, for `codex_spawn_live.rs`: reads
// `[command, args, cwd, timeoutMs][]` as JSON and answers what each run gave, or its refusal.
import { readFileSync } from "node:fs";
import { makeCodexSpawn } from "../../../../src/agents/review/codex-second-opinion.js";

const answers: unknown[] = [];
for (const [command, args, cwd, timeoutMs] of JSON.parse(readFileSync(0, "utf8")) as [string, string[], string, number][]) {
  try {
    const { code, stdout, stderr, timedOut } = await makeCodexSpawn(command)(args, { cwd, timeoutMs });
    answers.push({ code, stdout, stderr, timedOut });
  } catch (error) {
    answers.push({ refused: (error as Error).message });
  }
}
// The exit waits for no descendant that outlived its deadline.
process.stdout.write(JSON.stringify(answers), () => process.exit(0));
