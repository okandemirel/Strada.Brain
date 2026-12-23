/**
 * The selection modules import each other in a cycle through the profile store.
 * Whichever is loaded first has to load, so none may read another's constant
 * while the cycle is being set up. A real Node process loads them: vitest's own
 * module loader hides the error.
 */

import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { expect, it } from "vitest";

const MODULES = ["../dynamic-behavioral-profiles.ts", "./model-verdicts.ts", "../../../agent-core/routing/provider-router.ts"];

it.each(MODULES)("%s can be the first module loaded", async (module) => {
  const url = new URL(module, import.meta.url).href;
  const { stdout } = await promisify(execFile)(process.execPath, [
    "--import", "tsx", "--input-type=module", "-e", `await import(${JSON.stringify(url)}); console.log("loaded"); process.exit(0);`,
  ]);
  expect(stdout).toContain("loaded");
}, 60_000);
