/**
 * Tripwire: a production path that writes the project in bulk and leaves the
 * shared code index behind (board task #141).
 *
 * Three tasks in a row each found one more path that changed the checkout's
 * files while code_search kept answering with what was no longer there: a
 * run in a lease (#138), a lease's publication (#140), then an undo of
 * published changes and the boot salvage of a crashed run's lease (#141).
 * lease-code-index.ts is now the one point a change to the checkout's files
 * goes through (indexChangedFiles, or indexPublishedFiles for a lease
 * commit's own result).
 *
 * A bulk writer does one of two things this test can see: it takes the
 * project write lock (acquireProjectWriteLock), which every bulk writer holds
 * so that two of them never interleave in one tree, or it publishes a lease
 * (WorkspaceLeaseManager.commitLease). The file tools and the Strada code
 * generators take neither: in a run without a lease they change the checkout
 * itself (board task #144). What each of them does is ask the path guard for
 * a target to write (validatePath with `write: true`), so that call counts as
 * a write too; a file tool calls indexRunFileChanges, which decides for the
 * run whether its root is the checkout. This test parses every source file under
 * src/ (TypeScript AST: comments and strings do not count) and finds the
 * top-level function or class method around each such call. That function
 * must also call the point, or be listed below with the reason it need not.
 * The list only shrinks: an entry whose function now calls the point, or no
 * longer writes, is red until it is taken off.
 *
 * What it cannot see: a writer that takes no lock, publishes no lease and
 * asks the path guard for no write target (shell_exec, git tools, the Unity
 * editor and the MCP tools that drive it, a person's editor; among the
 * built-in tools scene binding, the generated-asset tools and browser
 * downloads, none of which wrote a .cs file when #144 looked); a call to the
 * point made somewhere that does not run after the write; and code outside
 * src/.
 */

import { readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const SRC = join(import.meta.dirname, "..", "..");
const WRITES = new Set(["acquireProjectWriteLock", "commitLease"]);
/** validatePath(…, { write: true }): the path guard asked for a target to write in the project. */
const WRITE_CHECK = "validatePath";
const THE_POINT = new Set(["indexChangedFiles", "indexPublishedFiles", "indexRunFileChanges"]);

/**
 * Bulk writers that do not update the code index, keyed "<file under src>#<function>",
 * each with the reason. Removing an entry is always right once it is true.
 */
const UNROUTED: Readonly<Record<string, string>> = {
  "agents/multi/workspace-lease-manager.ts#WorkspaceLeaseManager.commitLease":
    "the write-back itself: every function that calls commitLease is judged instead (a lease's commit(), the boot salvage)",
  "campaign/campaign-manager.ts#CampaignManager.commitMilestoneWork":
    "stages and commits what is already in the tree; it changes no file in it",
  "agents/tools/unity/asset-store-cloud.ts#UnityAssetStoreClient.refreshAccessToken":
    "locks the folder of the Unity account link file, which is outside every project",
  // Not routed yet: each writes the checkout and is a known gap (board #141's inventory).
  "campaign/campaign-manager.ts#CampaignManager.commitAcceptance":
    "KNOWN GAP: writes the campaign's acceptance checks (Assets/StradaAcceptance) into the checkout before committing them",
  "campaign/campaign-manager.ts#CampaignManager.acceptanceGateDeps":
    "KNOWN GAP: the acceptance gate restores and removes its acceptance checks in the checkout under this lock",
  // Found when the scan began to count write targets (board #144): each generates .cs files into the run's root.
  "agents/tools/strada/component-create.ts#ComponentCreateTool.execute":
    "KNOWN GAP: writes a generated component .cs into the run's root; in a run without a lease that is the checkout",
  "agents/tools/strada/mediator-create.ts#MediatorCreateTool.execute":
    "KNOWN GAP: writes a generated mediator .cs into the run's root; in a run without a lease that is the checkout",
  "agents/tools/strada/module-create.ts#ModuleCreateTool.execute":
    "KNOWN GAP: writes a generated module's .cs files into the run's root; in a run without a lease that is the checkout",
  "agents/tools/strada/system-create.ts#SystemCreateTool.execute":
    "KNOWN GAP: writes a generated system .cs into the run's root; in a run without a lease that is the checkout",
};

interface Writer {
  /** "<file under src>#<function>" */
  readonly key: string;
  readonly callsThePoint: boolean;
}

/** Whether `call` asks the path guard for a target to write: an object literal argument holds `write: true`. */
function isWriteCheck(call: ts.CallExpression): boolean {
  return call.arguments.some((arg) =>
    ts.isObjectLiteralExpression(arg) &&
    arg.properties.some((p) => ts.isPropertyAssignment(p) && p.name.getText() === "write" && p.initializer.kind === ts.SyntaxKind.TrueKeyword),
  );
}

function calleeName(call: ts.CallExpression): string | undefined {
  let callee: ts.Expression = call.expression;
  while (ts.isParenthesizedExpression(callee) || ts.isNonNullExpression(callee) || ts.isAsExpression(callee)) callee = callee.expression;
  if (ts.isIdentifier(callee)) return callee.text;
  if (ts.isPropertyAccessExpression(callee)) return callee.name.text;
  return undefined;
}

/** The top-level function or class method `node` sits in, as "Class.method" or "function". */
function unitOf(node: ts.Node): ts.Node | undefined {
  let unit: ts.Node | undefined;
  for (let at: ts.Node | undefined = node.parent; at; at = at.parent) {
    // A method of an object literal is not a unit: its class method or function is.
    const classMember = ts.isClassLike(at.parent);
    if (classMember && (ts.isMethodDeclaration(at) || ts.isConstructorDeclaration(at) || ts.isGetAccessor(at) || ts.isSetAccessor(at))) return at;
    if (ts.isFunctionDeclaration(at)) unit = at;
    if (ts.isVariableStatement(at) && ts.isSourceFile(at.parent)) unit = at;
    if (classMember && ts.isPropertyDeclaration(at)) return at;
  }
  return unit;
}

function unitName(unit: ts.Node): string {
  const named = (n: ts.Node): string =>
    (ts.isMethodDeclaration(n) || ts.isFunctionDeclaration(n) || ts.isPropertyDeclaration(n) || ts.isGetAccessor(n) || ts.isSetAccessor(n)) && n.name
      ? n.name.getText()
      : ts.isConstructorDeclaration(n)
        ? "constructor"
        : ts.isVariableStatement(n)
          ? n.declarationList.declarations.map((d) => d.name.getText()).join(",")
          : "(anonymous)";
  const owner = ts.isClassLike(unit.parent) ? unit.parent.name?.text : undefined;
  return owner ? `${owner}.${named(unit)}` : named(unit);
}

/** The bulk writers in one file's source, and whether each calls the point. */
export function bulkWriters(file: string, source: string): Writer[] {
  const sf = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  const units = new Map<ts.Node, boolean>();
  const writersIn: ts.Node[] = [];
  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node)) {
      const name = calleeName(node);
      const unit = unitOf(node);
      if (name !== undefined && unit !== undefined) {
        const writes = WRITES.has(name) || (name === WRITE_CHECK && isWriteCheck(node));
        if (writes && !writersIn.includes(unit)) writersIn.push(unit);
        if (THE_POINT.has(name)) units.set(unit, true);
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sf);
  return writersIn.map((unit) => ({ key: `${file}#${unitName(unit)}`, callsThePoint: units.get(unit) === true }));
}

function sourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) out.push(...sourceFiles(full));
    else if (entry.name.endsWith(".ts") && !entry.name.endsWith(".test.ts") && !entry.name.endsWith(".d.ts")) out.push(full);
  }
  return out;
}

describe("every bulk writer of the project updates the code index (lease-code-index.ts)", () => {
  it("each function in src/ that takes the project write lock, publishes a lease or validates a write target calls the point, or is listed with its reason", () => {
    const writers: Writer[] = [];
    for (const full of sourceFiles(SRC)) {
      const source = readFileSync(full, "utf8");
      if (!source.includes("acquireProjectWriteLock") && !source.includes("commitLease") && !source.includes(WRITE_CHECK)) continue;
      writers.push(...bulkWriters(relative(SRC, full).split(sep).join("/"), source));
    }
    const keys = writers.map((w) => w.key);

    // The writers this task routed: if one of these is not found, the scan went blind.
    for (const routed of [
      "agents/multi/workspace-lease-manager.ts#WorkspaceLeaseManager.acquireLease",
      "agents/multi/workspace-lease-manager.ts#WorkspaceLeaseManager.salvageOrphanedLeases",
      "agents/multi/workspace-change-review.ts#applyUndo",
      "tasks/background-executor.ts#BackgroundExecutor.integrateMilestoneBranches",
      "agents/tools/file-write.ts#FileWriteTool.execute",
      "agents/tools/file-edit.ts#FileEditTool.execute",
      "agents/tools/file-manage.ts#FileDeleteTool.execute",
      "agents/tools/file-manage.ts#FileRenameTool.execute",
      "agents/tools/file-manage.ts#FileDeleteDirectoryTool.execute",
    ]) {
      expect(writers.find((w) => w.key === routed), `${routed} is found and calls the point`).toEqual({ key: routed, callsThePoint: true });
    }

    const skipping = writers.filter((w) => !w.callsThePoint && UNROUTED[w.key] === undefined).map((w) => w.key);
    expect(skipping, "a bulk writer that does not update the code index: call indexChangedFiles (lease-code-index.ts) after the write, or list it in UNROUTED with the reason").toEqual([]);

    const stale = Object.keys(UNROUTED).filter((key) => !keys.includes(key) || writers.find((w) => w.key === key)?.callsThePoint);
    expect(stale, "UNROUTED entries that no longer write, or now call the point: take them off").toEqual([]);
  }, 120_000);

  it("names a new writer that skips the point, and passes one that calls it", () => {
    const source = `
      import { acquireProjectWriteLock } from "../common/project-write-lock.js";
      import { indexChangedFiles } from "./lease-code-index.js";
      export async function restoreSnapshot(root: string) {
        const lock = await acquireProjectWriteLock(root, { timeoutMs: 1 });
        try { /* copies files into root */ } finally { lock.release(); }
      }
      export async function restoreSnapshotIndexed(root: string) {
        const lock = await (await import("../common/project-write-lock.js")).acquireProjectWriteLock(root, { timeoutMs: 1 });
        try { /* copies files into root */ } finally { lock.release(); }
        await indexChangedFiles(undefined, root, [], { event: "a restore", subject: "the restore" });
      }
      class Publisher {
        // acquireProjectWriteLock( in a comment is not a call
        private async publish() { const r = await this.commitLease(); return "commitLease"; }
        private async commitLease() { return []; }
      }
      class LabelPrinterTool {
        async execute(input: Record<string, unknown>, context: ToolContext) {
          const target = await validatePath(context.projectPath, String(input.path), { allowMissingParents: true, write: true });
          return target;
        }
      }
      class LabelPrinterIndexedTool {
        async execute(input: Record<string, unknown>, context: ToolContext) {
          const target = await validatePath(context.projectPath, String(input.path), { write: true });
          await indexRunFileChanges(context, [String(input.path)]);
          return target;
        }
      }
      class LabelReaderTool {
        async execute(input: Record<string, unknown>, context: ToolContext) {
          return validatePath(context.projectPath, String(input.path), { write: false });
        }
      }
    `;
    expect(bulkWriters("invented/snapshots.ts", source)).toEqual([
      { key: "invented/snapshots.ts#restoreSnapshot", callsThePoint: false },
      { key: "invented/snapshots.ts#restoreSnapshotIndexed", callsThePoint: true },
      { key: "invented/snapshots.ts#Publisher.publish", callsThePoint: false },
      { key: "invented/snapshots.ts#LabelPrinterTool.execute", callsThePoint: false },
      { key: "invented/snapshots.ts#LabelPrinterIndexedTool.execute", callsThePoint: true },
    ]);
  });
});
