// Vitest setup file of the recording: every `runGolden` of the original's own golden tests is
// wrapped, and what the run left is written to `$SB_GOLDEN_DUMP/<n>.json` before the file's
// sandbox is removed.
import { readdirSync, readFileSync, statSync, writeFileSync, existsSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import { vi, expect } from "vitest";
import Database from "better-sqlite3";

// record.mjs fences `fetch` off with an error of its own. The golden runs refuse the network
// themselves, and log what undici throws for a refused connection: the same refusal here.
globalThis.fetch = async () => {
  throw new TypeError("fetch failed", {
    cause: Object.assign(new Error("connect ECONNREFUSED (golden run: no network)"), { code: "ECONNREFUSED" }),
  });
};

vi.mock("../../../../src/tests/helpers/golden-run-harness.js", async (original) => {
  const harness = await original<typeof import("../../../../src/tests/helpers/golden-run-harness.js")>();
  return {
    ...harness,
    runGolden: async (request: Parameters<typeof harness.runGolden>[0]) => {
      const outcome = await harness.runGolden(request);
      dump(request.name, outcome);
      return outcome;
    },
  };
});

function walk(folder: string): string[] {
  if (!existsSync(folder)) return [];
  return readdirSync(folder, { withFileTypes: true })
    .flatMap((entry) => (entry.isDirectory() ? walk(join(folder, entry.name)) : [join(folder, entry.name)]))
    .sort();
}

const TEXT = /\.(md|txt|json|jsonl|cs|ts|js|yml|yaml|log)$/;

function files(folder: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const file of walk(folder)) {
    const name = relative(folder, file).split(sep).join("/");
    if (TEXT.test(name) && statSync(file).size < 200_000) out[name] = readFileSync(file, "utf8");
    else out[name] = "<binary>";
  }
  return out;
}

function databases(folder: string): Record<string, Record<string, unknown[]>> {
  const out: Record<string, Record<string, unknown[]>> = {};
  for (const file of walk(folder).filter((f) => /\.(db|sqlite)$/.test(f))) {
    const db = new Database(file, { readonly: true });
    const tables = db
      .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
      .all() as Array<{ name: string }>;
    const held: Record<string, unknown[]> = {};
    for (const { name } of tables) {
      try {
        held[name] = db
          .prepare(`SELECT * FROM "${name}"`)
          .all()
          .map((row) =>
            Object.fromEntries(
              Object.entries(row as Record<string, unknown>).map(([k, v]) => [k, Buffer.isBuffer(v) ? "<blob>" : v]),
            ),
          );
      } catch (error) {
        held[name] = [`<unreadable: ${(error as Error).message}>`];
      }
    }
    out[relative(folder, file).split(sep).join("/")] = held;
    db.close();
  }
  return out;
}

let count = 0;

function dump(name: string, outcome: Awaited<ReturnType<typeof import("../../../../src/tests/helpers/golden-run-harness.js")["runGolden"]>>): void {
  const folder = dirname(outcome.project);
  const memory = join(folder, "memory");
  const value = {
    test: expect.getState().currentTestName,
    name,
    served: outcome.served,
    violations: outcome.violations,
    calls: outcome.calls.map((call) => ({
      seat: call.seat,
      systemPrompt: call.systemPrompt,
      messages: call.messages,
      tools: call.tools.map((t) => t.name),
    })),
    delivered: outcome.delivered,
    toolResults: outcome.toolResults,
    tasks: outcome.tasks,
    logged: outcome.logged,
    strayEntries: outcome.strayEntries,
    project: files(outcome.project),
    memory: files(memory),
    leases: files(outcome.leaseRoot),
    databases: databases(memory),
    // The folders of the run, which the expected result never holds.
    folders: [
      [outcome.project, "<project>"],
      [outcome.leaseRoot, "<leases>"],
      [memory, "<memory>"],
      [folder, "<run>"],
      [dirname(folder), "<sandbox>"],
      [process.cwd(), "<repo>"],
      [process.env["HOME"] ?? "<none>", "<home>"],
    ],
  };
  count += 1;
  const json = JSON.stringify(value, (_k, v) => (v instanceof Map ? [...v] : v));
  writeFileSync(join(process.env["SB_GOLDEN_DUMP"]!, `${process.pid}-${count}.json`), json);
}
