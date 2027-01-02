// The options each side of a delegation gets its orchestrator built with: the keys written at the
// root's and at the delegate's `new Orchestrator({`, read as `agent-manager-run-deps.test.ts`
// reads them (the function below is that file's).
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W12-APP1/root-deps.ts \
//     rust/fixtures/sb-app/W12-APP1/root-deps.json
import { readFileSync } from "node:fs";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const rec = recorder("sb-app/W12-APP1/root-deps");

/** Top-level keys and spreads of the object literal passed to `new Orchestrator({`. */
function orchestratorOptionKeys(source: string, anchor: string): { keys: Set<string>; spreads: string[] } {
  const at = source.indexOf(anchor);
  if (at < 0) throw new Error(`construction site not found: ${anchor}`);
  // Comments first: they hold apostrophes and braces the walk below would misread.
  const body = source
    .slice(at + anchor.length - 1)
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/(^|\s)\/\/.*$/gm, "$1");
  const keys = new Set<string>();
  const spreads: string[] = [];
  let depth = 0;
  let segment = "";
  const flush = () => {
    const entry = segment.trim();
    segment = "";
    if (!entry) return;
    if (entry.startsWith("...")) spreads.push(entry.slice(3).trim());
    else {
      const key = /^([A-Za-z_$][\w$]*)/.exec(entry)?.[1];
      if (key) keys.add(key);
    }
  };
  for (let i = 0; i < body.length; i++) {
    const ch = body[i]!;
    if (ch === '"' || ch === "'" || ch === "`") {
      const end = body.indexOf(ch, i + 1);
      segment += body.slice(i, end + 1);
      i = end;
      continue;
    }
    if (ch === "{" || ch === "(" || ch === "[") {
      depth++;
      if (depth === 1) continue;
    } else if (ch === "}" || ch === ")" || ch === "]") {
      depth--;
      if (depth === 0) {
        flush();
        return { keys, spreads };
      }
    } else if (ch === "," && depth === 1) {
      flush();
      continue;
    }
    if (depth >= 1) segment += ch;
  }
  throw new Error(`unterminated construction at ${anchor}`);
}

const site = (file: string) =>
  [...orchestratorOptionKeys(readFileSync(file, "utf8"), "const orchestrator = new Orchestrator({").keys];
rec.case("the root orchestrator", "keys", { file: "src/core/bootstrap.ts" }, () => site("src/core/bootstrap.ts"));
rec.case("a delegate's orchestrator", "keys", { file: "delegation-manager.ts" }, () =>
  site("src/agents/multi/delegation/delegation-manager.ts"),
);
rec.write();
