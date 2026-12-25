// Records the project analysis of the original: what `analyze` returns and logs, and the text
// of `formatAnalysis`. The first worlds run without a schema provider, the later ones with one.
import { spawnSync } from "node:child_process";
if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const again = spawnSync(process.execPath, [...process.execArgv, ...process.argv.slice(1)], { stdio: "inherit", env: { ...process.env, UV_THREADPOOL_SIZE: "1" } });
  process.exit(again.status ?? 1);
}
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { FrameworkKnowledgeStore } from "../../../../src/intelligence/framework/framework-knowledge-store.js";
import { initializeFrameworkSchemaProvider } from "../../../../src/intelligence/framework/framework-schema-provider.js";
import { StradaAnalyzer } from "../../../../src/intelligence/strada-analyzer.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { put } from "./fake.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-codeintel/W3-CI2/analyzer");
createLogger("debug", join(tmpdir(), "w3ci2a.log"));

const rand = random(Number(process.env.SB_SEED ?? 77));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]) => list[int(list.length)]!;
const some = <T>(n: number, make: (i: number) => T) => Array.from({ length: n }, (_, i) => make(i));

const NAMES = ["Health", "Move", "Spawn", "Score", "Audio", "Game", "éclair"] as const;
const BASES = ["SystemBase", "JobSystemBase", "BurstSystem<T1, T2>", "ModuleConfig", "Controller<HealthModel>", "Controller", "EntityMediator<HealthView>", "EntityMediator", "View", "ImmutableDataStore", "IService", "IMoveService<int>", "I", "IndexedNode", "GameModuleBase", "MySystem", "MyModule", "Base"] as const;

function type(i: number): string {
  const name = `${pick(NAMES)}${pick(["", "System", "Module", "ModuleConfig", "Controller", "Mediator", "Service"])}${int(3) === 0 ? "" : i}`;
  const attrs = int(5) === 0 ? "[AutoRegister]\n" : "";
  const members = [
    int(3) === 0 ? `public ${name}(IScoreService score, Repo<int> repo) {}` : "",
    int(3) === 0 ? "[Inject] private IAudioService _audio;" : "",
    int(3) === 0 ? "[Inject] private Catalog<Item> _catalog;" : "",
    int(2) === 0 ? `void Run() { bus.${pick(["Publish", "Subscribe", "Send"])}<${pick(NAMES)}Changed>(x); _bus.${pick(["Publish", "Subscribe"])}<Tick>(y); }` : "",
  ].join("\n");
  switch (int(7)) {
    case 0: return `public ${pick(["", "readonly "])}struct ${name}Data : ${pick(["IComponent", "IDisposable", "IComponent, IEquatable<int>", "IMarkedComponent"])} { public int V; }`;
    case 1: return `public class Outer${i} { ${attrs}public class ${name} : ${pick(BASES)} { ${members} } }`;
    case 2: return `public interface I${name} : IComponent { }`;
    default: {
      const bases = int(5) === 0 ? "" : ` : ${pick(BASES)}${int(4) === 0 ? ", IDisposable" : ""}`;
      return `${attrs}public ${pick(["", "abstract ", "sealed "])}class ${name}${bases}\n{\n${members}\n}`;
    }
  }
}

function csharp(): string {
  const body = some(int(5), type).join("\n");
  return int(5) === 0 ? body : `namespace Game.${pick(NAMES)}\n{\n${body}\n}\n`;
}

const guid = () => some(32, () => pick([..."0123456789abcdef"])).join("");

function world(w: number): Record<string, string> {
  const files: Record<string, string> = {};
  const folder = () => pick(["Assets", "Assets/Scripts", "Assets/A b", "Packages/p", "Library", "Temp", "node_modules/m", "."]);
  const put = (name: string, content: string) => (files[`${folder()}/${name}`.replace(/^\.\//, "")] = content);
  some(int(w % 4 === 3 ? 60 : 12), (i) => put(`F${i}.cs`, csharp()));
  some(int(4), (i) => put(`A${i}.asmdef`, pick([
    `{"name":"Game.${i}","rootNamespace":"Game","references":["Strada.Core","Unity.Burst"]}`,
    '{"name":"Bare"}', '{"references":"no"}', "{", '{"name":null,"rootNamespace":null,"references":[]}', '﻿{"name":"Bom"}',
  ])));
  const shared = guid();
  some(int(3), (i) => put(`P${i}.prefab`, some(int(4), () => `  m_Script: {fileID: 11500000, guid: ${pick([shared, guid(), "ABC"])}, type: 3}`).join("\n")));
  some(int(3), (i) => put(`S${i}.unity`, some(int(5), (k) => pick([`--- !u!1 &${k}`, `--- !u!4 &${k}`, `  --- !u!1 &${k}`])).join(pick(["\n", "\r\n"]))));
  if (w === 2) files["Assets/Big.cs"] = `*${1024 * 1024}*class Big {}\n//`, files["Assets/Fits.cs"] = `*${1024 * 600}*class Fits {}\n//`;
  if (w === 2 || w === 9) some(12, (i) => (files[`Assets/Gone${i}.cs`] = "->nowhere.cs"));
  if (w === 6) files["Assets/Lost.prefab"] = "->nowhere", files["Assets/Lost.unity"] = "->nowhere", files["Assets/Lost.asmdef"] = "->nowhere";
  if (w === 7) some(30, (i) => (files[`Assets/E${i}.cs`] = `class E${i} : SystemBase { void R() { bus.Publish<Shared>(a); bus.${i % 2 ? "Subscribe" : "Publish"}<Shared>(b); } }`));
  return files;
}

/** An asmdef as the port holds it: texts, converted as the report converts them. */
const text = (v: unknown) => (v === null ? "" : `${v}`);
const camel = (analysis: any) => ({
  ...analysis, analyzedAt: "$NOW",
  asmdefs: analysis.asmdefs.map((a: any) => ({ ...a, name: text(a.name), rootNamespace: a.rootNamespace ? text(a.rootNamespace) : "", references: a.references.map(text) })),
});

const given: Record<string, string>[] | undefined = (globalThis as any).checkTrees;
for (let w = 0; w < (given?.length ?? 20); w++) {
  const files = given ? given[w]! : world(w);
  const provider = !given && w >= 14;
  const root = mkdtempSync(join(tmpdir(), "a-"));
  const real = realpathSync(root);
  const mask = (s: string) => s.replaceAll(real, "$T").replaceAll(root, "$T").replace(/(Analyzed: )\d{4}-\d\d-\d\d \d\d:\d\d:\d\d/, "$1$$NOW");
  for (const [path, content] of Object.entries(files)) {
    put(join(root, "project", path), content);
  }
  mkdirSync(join(root, "project"), { recursive: true });
  if (w === 14) {
    const store = new FrameworkKnowledgeStore(join(root, "k.db"));
    store.initialize();
    store.storeSnapshot({
      packageId: "core", packageName: "Strada.Core", version: "1", gitHash: null, namespaces: [],
      baseClasses: new Map([["SystemBase", ["SystemBase", "MySystem"]], ["BurstSystemBase", ["BurstSystemBase", "BurstSystem<T1, T2>"]], ["Base", ["Base"]]]),
      attributes: new Map(), interfaces: [], enums: [], classes: [], structs: [], exportedFunctions: [], tools: [], resources: [], prompts: [],
      extractedAt: new Date(1000), sourcePath: "/nowhere", sourceOrigin: "local", sourceLanguage: "csharp", fileCount: 1,
    });
    initializeFrameworkSchemaProvider(store);
  }
  const logged = getLogRingBuffer().length;
  await record.caseAsync(`analyze ${w}`, "analyze", { files, provider }, async () => {
    const analysis = await new StradaAnalyzer(join(root, "project")).analyze();
    const log = getLogRingBuffer().slice(logged).map((e) => [e.level, e.message, e.meta ?? null]);
    // The asset scans run side by side, so which of their failures is logged first is the disk's.
    const places = log.flatMap((e, i) => (String(e[1]).startsWith("Failed to parse") ? [i] : []));
    const failures = places.map((i) => log[i]!).sort((a, b) => (String(a[1]) < String(b[1]) ? -1 : 1));
    places.forEach((i, k) => (log[i] = failures[k]!));
    return JSON.parse(mask(JSON.stringify({ analysis: camel(analysis), text: StradaAnalyzer.formatAnalysis(analysis).split("\n"), log })));
  });
  rmSync(root, { recursive: true, force: true });
}
record.write();
