// The checker's tool answers for the guardian's compile rung: counts beside each other, the
// edges of the words and of white space, letters that fold to ASCII, and answers that are no
// failure. The rung is a literal inside the stage: its text is cut out and run.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-ITG3/guardian-held-out.ts rust/fixtures/sb-app/W10-ITG3/guardian-held-out.json
import { readFileSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const out = recorder("sb-app/W10-ITG3");
const source = readFileSync(join(import.meta.dirname, "../../../../src/core/bootstrap-stages/stage-runtime.ts"), "utf8");
const from = source.indexOf("async (projectRoot) => {", source.indexOf("realTreeGuardian = new RealTreeGuardian({"));
const literal = source.slice(from, source.indexOf("// The play rung:", from)).trim().replace(/,$/, "");
(0, eval)(ts.transpileModule(`globalThis.__verify = (registry) => ${literal};`, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText);
const verify = (globalThis as any).__verify;

const TEXTS = [
  "", " ", "Connection lost", "compile succeeded", "verification passed", "Compile Succeeded with 0 errors", "failed: verification passed earlier",
  "0 errors, then 2 error(s)", "2 error(s), then 0 errors", "0 error(s)\nAssets/A.cs(1,2): error CS0103: x", "1 error", "1 errors", "1 errorless line", "1 error_x", "1 error-x", "1error", "3 ERRORS",
  "12 warnings, 0 errors", "10 errors", "00 errors", "007 errors", "0.5 errors", "-4 errors", "1,000 errors", "3 compile errors", "errors: 3",
  "3\n\terror(s)", "3\u00a0errors", "3\ufeffERROR(S)", "3\u2028error(s)", "3\u200berrors", "3\u0085errors", "٣ errors", "3 error\u017f", "3 errorş", "3 errors5", "3 error(ſ)",
  "9".repeat(400) + " errors", "0".repeat(400) + "1 errors", "99999999999999999999999 error(s)",
  "error CS1061", "ERROR\ncs1", "errorCS1061", "error CS", "error  CS\u0661", "error \u017fS1", "error C\u017f12", "warning CS0168", "xerror CS0103", "error\ufeffCS7",
  '{"compileErrors":3}', '{"compileErrors" :\n 3}', '{"compileErrors":"3"}', '{"compileErrors":-3}', '{"compileErrors":0,"x":{"compileErrors":4}}', '{"COMPILEERRORS":2}', '{"compileErrors":0.9}', '{"compileErrors":null}', "{'compileErrors':3}",
  '{"compileErrors":0,"note":"5 errors before"}', '{"compileErrors":6,"note":"0 errors before"}', '{\\"compileErrors\\":3}', "\ud800 2 errors", "😀2 errors😀",
];
for (const [n, content] of TEXTS.entries()) {
  for (const isError of [true, false, null]) {
    await out.caseAsync(`answer ${n}, isError ${isError}`, "guardian", { content, isError }, async () => {
      const { ok, ran, detail } = await verify({ getAvailableToolNames: () => ["unity_verify_change"], execute: async () => ({ content, ...(isError === null ? {} : { isError }) }) })("/invented/project");
      return { ok, ran, detail };
    });
  }
}
await out.caseAsync("another tool only", "guardian", { content: null, isError: null }, () =>
  verify({ getAvailableToolNames: () => ["unity_verify"], execute: async () => { throw new Error("asked"); } })("/invented/project"));
out.write();
