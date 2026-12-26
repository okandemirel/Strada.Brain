// The JSON Schema constructs the built-in tools of the original use (`core/tool-registry.ts`, a
// later unit), read as `selection/model-probe.test.ts` reads them.
// `rust/crates/sb-providers/tests/w3_prv4_probe_test.rs` holds the port's probe tool against them.
//
//   node_modules/.bin/tsx rust/fixtures/sb-providers/W3-PRV4/record-tool-constructs.ts
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createLogger } from "../../../../src/utils/logger.js";
import { ToolRegistry } from "../../../../src/core/tool-registry.js";

function constructs(schema: unknown, found = new Set<string>()): Set<string> {
  if (schema === null || typeof schema !== "object") return found;
  const node = schema as Record<string, unknown>;
  for (const [keyword, value] of Object.entries(node)) {
    found.add(keyword);
    if (keyword === "type") for (const type of [value].flat()) found.add(`type:${String(type)}`);
    if (keyword === "properties") for (const child of Object.values(value as object)) constructs(child, found);
    if (keyword === "items") {
      found.add(`items-of:${String((value as { type?: unknown }).type)}`);
      constructs(value, found);
    }
    if (["anyOf", "oneOf", "allOf"].includes(keyword)) for (const child of value as unknown[]) constructs(child, found);
    if (keyword === "additionalProperties") constructs(value, found);
  }
  return found;
}

const dir = mkdtempSync(join(tmpdir(), "model-probe-"));
createLogger("error", join(dir, "test.log"));
const registry = new ToolRegistry();
await registry.initialize({ unityProjectPath: dir, readOnly: false, security: {} } as never, {} as never);
await registry.waitForRegistrations();
const tools = registry.getAllTools();
const used = [...new Set(tools.flatMap((tool) => [...constructs(tool.inputSchema)]))].sort();
writeFileSync(
  fileURLToPath(new URL("tool-constructs.json", import.meta.url)),
  `${JSON.stringify({ tools: tools.length, constructs: used })}\n`,
);
rmSync(dir, { recursive: true, force: true });
process.exit(0);
