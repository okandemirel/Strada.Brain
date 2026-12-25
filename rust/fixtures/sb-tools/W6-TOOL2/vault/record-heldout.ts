// Seeded random calls of the vault and Obsidian tools, drawn after the port was written.
import { pin, random, recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { run, type Scenario, type VaultSpec } from "./world.js";

pin({ now: 1_700_000_000_000 });
const next = random(Number(process.env.SB_SEED ?? 20261225));
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(all: readonly T[]): T => all[int(all.length)]!;
const chance = (p: number) => next() < p;
const some = <T>(all: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(all));
const maybe = <T>(p: number, value: () => T): T | undefined => (chance(p) ? value() : undefined);
const drop = <T extends object>(object: T): T => Object.fromEntries(Object.entries(object).filter(([, v]) => v !== undefined)) as T;

const WORDS = ["spawn", "Player", " ", "  ", "a", "ab", "()", "\u{1F600}", "\ud800", "é", "İ", "PROJECT", "project", "n1", "0", ""];
const text = (most = 4) => some(WORDS, most).join("");
// Where the port's lower crates take a `String` (ids, paths, languages, focus files), a lone
// surrogate arrives as U+FFFD; the record names it. None is drawn there.
const whole = (most = 4) => text(most).toWellFormed();
const scalar = (): unknown => pick<() => unknown>([
  () => text(), () => int(40) - 4, () => next() * 40, () => chance(0.5), () => null, () => [], () => [text()], () => ({}),
  () => "12", () => " 0x10 ", () => 1e21,
])();
const ids = ["unity:abc", "knowledge:k", "self:b", "obsidian:t", "obsidian:u", "core:7", "abc", "k", "unity", "knowledge", "obsidian", "self", "7", "nope", "Framework Core"];
const wholeScalar = (): unknown => JSON.parse(JSON.stringify(scalar()), (_, v) => (typeof v === "string" ? v.toWellFormed() : v));
const vaultId = () => (chance(0.75) ? pick(ids) : wholeScalar());
const PATHS = ["a.cs", "b.md", "Player.cs", "n1", "dir/c.cs", "z\u{1F600}.md", ""];
const delay = () => maybe(0.3, () => int(5));
const failing = (p: number) => (chance(p) ? { err: pick(["locked", "SQLITE_BUSY", "boom $T/x", ""]), ...drop({ delay: delay() }) } : undefined);

const score = () => pick([0, 0.5, 0.25, 0.016, 0.00005, 1, 3.5, -1, 0.12345]);
const hit = () => drop({
  path: pick(PATHS), startLine: int(50), endLine: int(90), content: text(30),
  tokenCount: maybe(0.7, () => int(60)), fts: pick([null, score()]), hnsw: pick([null, null, score()]), rrf: score(),
});
const query = () => failing(0.15) ?? drop({ hits: Array.from({ length: int(5) }, hit), truncated: maybe(0.2, () => true), delay: delay() });
const jsId = () => pick<unknown>(["n1", "n2", "n3", "a.cs", "Player.cs", 1, 0, null, true, "", { a: 1 }, [1]]);
const node = () => drop({ id: maybe(0.9, jsId), file: maybe(0.7, () => pick<unknown>([...PATHS, 5, null])), text: maybe(0.2, () => text()) });
const edge = () => drop({ id: maybe(0.5, () => text(1)), fromNode: maybe(0.9, jsId), toNode: maybe(0.9, jsId) });
const canvas = () => failing(0.05) ?? { value: chance(0.1) ? scalar() : drop({ nodes: Array.from({ length: int(6) }, node), edges: maybe(0.85, () => Array.from({ length: int(7) }, edge)) }), ...drop({ delay: delay() }) };
const ROOTS = ["$T", "$T", "$T/.strada/knowledge", "$T/Packages/Submodules/Strada.Core", "$B/other", "$T/sub", "$B", "/w6-nowhere"];
const KINDS = ["unity-project", "unity-project", "knowledge", "self", "framework", "obsidian"];
const searchAnswer = () => failing(0.25) ?? (chance(0.1) ? {} : {
  value: chance(0.1) ? scalar() : Array.from({ length: int(4) }, () => chance(0.05) ? null : drop({
    filename: maybe(0.95, () => pick(PATHS)), score: maybe(0.95, () => (chance(0.9) ? next() * 20 - 5 : scalar())),
    matches: maybe(0.95, () => (chance(0.9) ? Array.from({ length: int(5) }, () => (chance(0.8) ? text() : scalar())) : scalar())),
  })),
});

function vault(id: string): VaultSpec {
  const kind = id.startsWith("obsidian") ? "obsidian" : pick(KINDS);
  return drop({
    id, kind, root: pick(ROOTS), name: maybe(0.15, () => "Framework Core"),
    query: maybe(0.9, query),
    stats: failing(0.1) ?? { fileCount: int(1000), chunkCount: int(9000), dbBytes: int(2) ? int(1e9) : next() * 1e22 },
    sync: failing(0.1) ?? { changed: int(20), failed: int(3) === 0 ? int(5) : 0, durationMs: int(9000), ...drop({ delay: delay() }) },
    init: failing(0.1) ?? drop({ delay: delay() }),
    startWatch: maybe(0.5, () => failing(0.15) ?? drop({ delay: delay() })),
    canvas: maybe(0.85, canvas),
    write: maybe(0.85, () => failing(0.15) ?? drop({ delay: delay() })),
    reindex: maybe(0.5, () => failing(0.2) ?? drop({ delay: delay() })),
    regen: maybe(0.5, () => failing(0.2) ?? drop({ delay: delay() })),
    append: maybe(kind === "obsidian" ? 0.95 : 0.05, () => failing(0.2) ?? drop({ reindexed: chance(0.7), reindexError: maybe(0.6, () => whole()), delay: delay() })),
    search: maybe(kind === "obsidian" ? 0.95 : 0.05, searchAnswer),
  });
}

const vaults = () => {
  const chosen = new Set(some(["unity:abc", "knowledge:k", "self:b", "obsidian:t", "obsidian:u", "core:7", "x:abc"], 5));
  return [...chosen].map(vault);
};

const inputs: Record<string, () => Record<string, unknown>> = {
  vault_search: () => ({
    query: chance(0.85) ? `${pick(["spawn", "ab", " q ", "Player "])}${text()}` : scalar(), vaultId: maybe(0.35, vaultId),
    topK: maybe(0.4, () => (chance(0.6) ? int(40) - 3 + next() : scalar())), mode: maybe(0.5, () => pick(["semantic", "fts", "hybrid", "FTS", "Semantic", "x", 1])),
    budgetTokens: maybe(0.35, () => (chance(0.8) ? int(120) - 5 + next() : scalar())), langFilter: maybe(0.2, () => (chance(0.8) ? [whole(), "csharp", 3] : wholeScalar())),
    pathGlob: maybe(0.2, () => text()), focusFiles: maybe(0.2, () => [whole(), " a "]),
  }),
  vault_graph_explore: () => ({ query: chance(0.9) ? `p${text()}` : scalar(), vaultId: maybe(0.3, vaultId) }),
  vault_init: () => ({ vaultId: maybe(0.8, vaultId), rootPath: maybe(0.1, () => pick(["", " ", "rel", "$T/none"])), path: maybe(0.1, () => "rel") }),
  vault_status: () => ({ vaultId: maybe(0.6, vaultId) }),
  vault_sync: () => ({ vaultId: maybe(0.9, vaultId) }),
  vault_write_note: () => ({
    path: chance(0.9) ? pick(["notes/a.md", "/b.md", "c\\d.md", "Packages/Submodules/Strada.Core/x.md", "sub/e.md", "Packages/x/manifest.md"]) : wholeScalar(),
    content: chance(0.9) ? `# ${text(8)}` : scalar(), vaultId: maybe(0.35, vaultId),
  }),
  obsidian_append: () => ({
    path: chance(0.9) ? ` n${whole()}.md ` : wholeScalar(), content: chance(0.9) ? `${text(6)}x` : scalar(),
    heading: maybe(0.5, () => (chance(0.8) ? text() : scalar())), vaultId: maybe(0.4, vaultId),
  }),
  obsidian_search: () => ({ query: chance(0.9) ? `ne${text()}` : scalar(), vaultId: maybe(0.3, vaultId) }),
};

const record = recorder("sb-tools/W6-TOOL2/vault/heldout");
const count = Number(process.env.SB_COUNT ?? 50);
for (const [tool, input] of Object.entries(inputs)) {
  for (let i = 0; i < count; i++) {
    const scenario: Scenario = drop({
      tool, input: drop(input()), vaults: vaults(),
      files: [{ path: ".strada/knowledge", dir: true as const }, { path: "Packages/Submodules/Strada.Core", dir: true as const }, { path: "sub", dir: true as const }],
      states: undefined,
      context: maybe(0.6, () => drop({
        readOnly: maybe(0.1, () => true), noRegistry: maybe(0.05, () => true),
        project: maybe(0.5, () => pick(["$T", "$T/sub", "$B/lease", "", "/w6-nowhere"])), source: maybe(0.35, () => pick(["$T", "$T/sub", "", "/w6-nowhere"])),
      })),
    });
    if (chance(0.3) && scenario.vaults!.length > 0) {
      scenario.states = { [pick(scenario.vaults!).id]: pick(["indexing", "ready", "walk failed: SQLITE_FULL"]) };
    }
    await record.caseAsync(`${tool} ${i}`, "call", scenario, () => run(scenario));
  }
}
record.write();
