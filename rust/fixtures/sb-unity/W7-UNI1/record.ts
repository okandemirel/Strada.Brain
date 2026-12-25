// Records the original of W7-UNI1 at its public surface. A world is built step by step and `$T`
// stands for its folder; each tool case keeps what was returned or thrown, what reached the code
// index or the memory manager, what was logged, and every file outside Packages/ afterwards.
// SB_SEED draws held-out inputs.
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { registerCheckoutCodeIndex } from "../../../../src/agents/multi/lease-code-index.js";
import { AnalyzeProjectTool } from "../../../../src/agents/tools/strada/analyze-project.js";
import { ComponentCreateTool } from "../../../../src/agents/tools/strada/component-create.js";
import { MediatorCreateTool } from "../../../../src/agents/tools/strada/mediator-create.js";
import { ModuleCreateTool } from "../../../../src/agents/tools/strada/module-create.js";
import { SystemCreateTool } from "../../../../src/agents/tools/strada/system-create.js";
import { CORE_DECLARATION_SOURCE, CORE_LAYOUT_CONFIG_SOURCE, CORE_LAYOUT_SOURCE } from "../../../../src/agents/tools/strada/core-declaration-fixture.js";
import { CORE_TEMPLATES_SOURCE } from "../../../../src/agents/tools/strada/core-templates-fixture.js";
import { describeFrameworkInstall, foldersForModule, folderForComponent, optionalFolderPaths, parseDeclaredFolders, parseFolderOwners, readModuleLayout } from "../../../../src/agents/tools/strada/module-folders.js";
import { parseModuleSourceTemplates } from "../../../../src/agents/tools/strada/module-templates.js";
import { paletteFromText, StyleAnalysis } from "../../../../src/agents/style/style-analysis.js";
import { describeStyleForPrompt, familyDefaults, loadStyleProfile, saveStyleProfile, styleProfileSchema } from "../../../../src/agents/style/style-profile.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

pin({ now: 1_790_000_000_000 });
const record = recorder("sb-unity/W7-UNI1");
const heldOut = process.env.SB_SEED !== undefined;
const seed = Number(process.env.SB_SEED ?? 7171);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (p: number) => rand() < p;

const logRoot = mkdtempSync(join(tmpdir(), "uni1-log-"));
createLogger("debug", join(logRoot, "log.txt"));
let seen = new Set<unknown>();
const takeLog = () => {
  const fresh = getLogRingBuffer().filter((e) => !seen.has(e));
  seen = new Set(getLogRingBuffer());
  return fresh.map((e) => [e.level, e.message, e.meta ?? null]);
};

const sha = (text: string) => createHash("sha256").update(Buffer.from(text, "utf8")).digest("hex").slice(0, 16);
let caseNo = 0;
const next = (label: string) => `${label} #${caseNo++}`;

// A rejected `Promise.all` leaves folders still being made, and the logger's file stream holds
// entries back until the event loop turns: both are waited out before looking.
const settle = () => new Promise((done) => setTimeout(done, 20));

// ---- worlds ----------------------------------------------------------------------------------------
const CORE = "Packages/Submodules/Strada.Core";
type Step =
  | { core: "layout" | "decl" | "templates" | "config-only" | "empty" | "manifest" }
  | { templates: [string, string][] }
  | { file: string; text?: string }
  | { dir: string }
  | { link: string; to: string };

function put(root: string, rel: string, text: string) {
  const target = join(root, rel);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, text);
}
const CONFIG = `${CORE}/Editor/ModuleGenerator/Config`;
const TEMPLATES = `${CORE}/Editor/ModuleGenerator/Templates/ModuleSourceTemplates.cs`;
const applied = (source: string, edits: [string, string][]) => edits.reduce((text, [from, to]) => text.replace(from, () => to), source);
function build(steps: Step[]): string {
  const root = mkdtempSync(join(tmpdir(), "uni1-"));
  for (const step of steps) {
    if ("core" in step) {
      if (step.core === "layout" || step.core === "config-only") {
        put(root, `${CONFIG}/DirectoryStructureConfig.cs`, CORE_LAYOUT_CONFIG_SOURCE);
        if (step.core === "layout") put(root, `${CONFIG}/ModuleLayout.cs`, CORE_LAYOUT_SOURCE);
      } else if (step.core === "decl") put(root, `${CONFIG}/DirectoryStructureConfig.cs`, CORE_DECLARATION_SOURCE);
      else if (step.core === "templates") put(root, TEMPLATES, CORE_TEMPLATES_SOURCE);
      else if (step.core === "manifest") put(root, `${CORE}/package.json`, "{}");
      else mkdirSync(join(root, CORE), { recursive: true });
    } else if ("templates" in step) put(root, TEMPLATES, applied(CORE_TEMPLATES_SOURCE, step.templates));
    else if ("file" in step) put(root, step.file, step.text ?? "");
    else if ("dir" in step) mkdirSync(join(root, step.dir), { recursive: true });
    else {
      mkdirSync(dirname(join(root, step.link)), { recursive: true });
      symlinkSync(step.to.replaceAll("$T", root), join(root, step.link));
    }
  }
  return root;
}

/** Every entry outside Packages/, sorted: `name/`, `name ->` with its target, or a file's text. */
function tree(root: string): unknown[] {
  const out: unknown[] = [];
  const walk = (dir: string, prefix: string) => {
    for (const name of readdirSync(dir).sort()) {
      if (prefix === "" && name === "Packages") continue;
      const full = join(dir, name);
      const rel = `${prefix}${name}`;
      const st = lstatSync(full);
      if (st.isSymbolicLink()) out.push([`${rel} ->`, readlinkSync(full)]);
      else if (st.isDirectory()) {
        out.push([`${rel}/`, null]);
        walk(full, `${rel}/`);
      } else out.push([rel, readFileSync(full, "utf8")]);
    }
  };
  walk(root, "");
  return out;
}

function mask<T>(value: T, root: string): T {
  let text = JSON.stringify(value === undefined ? null : value);
  for (const spelled of [realpathSync(root), root]) text = text.replaceAll(spelled, "$T");
  // The analyzer stamps its report with the wall clock.
  text = text.replace(/Analyzed: \d{4}-\d\d-\d\d \d\d:\d\d:\d\d/g, "Analyzed: $$NOW");
  return JSON.parse(text) as T;
}

// ---- tools -----------------------------------------------------------------------------------------
const TOOLS = {
  component: () => new ComponentCreateTool(),
  mediator: () => new MediatorCreateTool(),
  system: () => new SystemCreateTool(),
  module: () => new ModuleCreateTool(),
  analyze: () => new AnalyzeProjectTool(),
};
type Kind = keyof typeof TOOLS;

async function tool(label: string, kind: Kind, world: Step[], input: unknown, readOnly = false, fail: string | null = null) {
  const root = build(world);
  const calls: unknown[] = [];
  const memory = {
    cacheAnalysis: async (analysis: { csFileCount: number }, path: string, options?: unknown) => {
      calls.push(["cache", path, analysis.csFileCount, options ?? null]);
      if (fail === "cache-down") throw new Error("memory is down");
      return { kind: "ok" } as never;
    },
  };
  const unregister = registerCheckoutCodeIndex(root, {
    indexFile: async (path: string, content: string) => {
      calls.push(["index", path, sha(content)]);
      if (fail === "index") throw new Error("index is down");
      return 1 as never;
    },
    removeFile: async (path: string) => void calls.push(["remove", path]),
  });
  takeLog();
  const name = next(label);
  let outcome: { ok: unknown } | { err: unknown };
  try {
    const made = kind === "analyze" && fail?.startsWith("cache") ? new AnalyzeProjectTool(memory as never) : TOOLS[kind]();
    const result = await made.execute(JSON.parse(JSON.stringify(input)) as never, { projectPath: root, workingDirectory: root, readOnly } as never);
    outcome = { ok: result };
  } catch (error) {
    outcome = { err: { name: (error as Error).name, message: (error as Error).message } };
  }
  unregister();
  await settle();
  const seenBy = { calls, logs: takeLog(), tree: tree(root) };
  record.case(name, "tool", { kind, world, input: input as never, readOnly, fail }, () => mask({ ...outcome, ...seenBy }, root));
  rmSync(root, { recursive: true, force: true });
}

// ---- pools -----------------------------------------------------------------------------------------
const NAMES = ["Orbit", "Quarry", "UIModule", "Modulator", "aModule", "Module", "lower", "Has Space", "", "Ünit", "A".repeat(260), "Harbor", "InventoryModule", "ModuleModule"];
const NS = ["Game.Modules.Orbit", "Game", "Game..X", "1Game", "", "Game.Modules.Ünit", "a.b.c"];
const TYPES = ["float", "int", "float3", "Float3", "bool", "List<int>", "int[]", "float2", "quaternion", "float4x4", "bad;type", "", "int?", "Dictionary<int, float>", "a b"];
const DEFAULTS = ["1", "-2.5f", "true", "false", "\"text\"", "'x'", "'xy'", "Vector.Zero", "a b", "\"a\\\\b\"", "new()", "", "0"];
const FIELD_NAMES = ["Value", "Speed", "_x", "1x", "", "a-b", "X".repeat(3)];
const IDENT = ["Health", "Position", "A", "B", "C", "D", "E", "velocity", "bad name", "", "I", "IFooService", "I2", "IinputService", "Ab.c"];
const PATHS = [
  "Assets/Modules/OrbitModule/Scripts/X.cs",
  "Assets/X.CS",
  "Assets/X.txt",
  "Assets/NoExt",
  "../outside/X.cs",
  "/etc/x.cs",
  "",
  "Assets/a b/Ünit.cs",
  "Packages/Submodules/Strada.Core/X.cs",
  ".env.cs",
  "Assets//Double//X.cs",
  "Assets/Existing.cs",
  "Assets/Folder.cs",
];
const maybe = <T>(value: T, p = 0.85) => (chance(p) ? value : undefined);
const clean = (o: Record<string, unknown>) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));
const many = <T>(list: () => T, most: number) => Array.from({ length: int(most + 1) }, list);
const ODD = [null, 0, 1, -1, true, false, "", "Ab", [], {}, ["Abc"], 2.5, { length: 0 }, { length: 2 }, [[1]], [null], { toString: 1 }];
const odd = () => pick(ODD);
const BASE_WORLD: Step[] = [{ file: "Assets/Existing.cs", text: "// mine" }, { dir: "Assets/Folder.cs" }];

const componentInput = () =>
  clean({
    name: maybe(pick([...NAMES, "HealthComponent", "Component"]), 0.95),
    path: maybe(chance(0.6) ? "Assets/C/HealthComponent.cs" : pick(PATHS), 0.95),
    namespace: maybe(chance(0.8) ? "Game.Modules.C" : pick(NS), 0.95),
    fields: maybe(many(() => clean({ name: chance(0.85) ? pick(["Value", "Speed", "_x"]) : pick(FIELD_NAMES), type: chance(0.8) ? pick(["float", "int", "float3", "List<int>"]) : pick(TYPES), default_value: maybe(pick(DEFAULTS), 0.3) }), 4), 0.95),
  });
const mediatorInput = () =>
  clean({
    name: maybe(pick([...NAMES, "EnemyMediator", "Mediator"]), 0.95),
    view_type: maybe(chance(0.8) ? "EnemyView" : pick(IDENT), 0.95),
    path: maybe(chance(0.6) ? "Assets/V/EnemyMediator.cs" : pick(PATHS), 0.95),
    namespace: maybe(chance(0.8) ? "Game.Modules.V" : pick(NS), 0.95),
    bindings: maybe(many(() => ({ component: chance(0.9) ? "Health" : pick(IDENT), property: chance(0.9) ? "Value" : pick(IDENT), property_type: chance(0.85) ? pick(["float", "int", "List<int>"]) : pick(TYPES), view_method: chance(0.9) ? "SetHealth" : pick(IDENT) }), 3), 0.7),
  });
const sysList = (odds = 0.9) => many(() => (chance(odds) ? pick(["Health", "Position", "Velocity", "Aim", "IInputService"]) : pick(IDENT)), 3);
const systemInput = () =>
  clean({
    name: maybe(pick([...NAMES, "DamageSystem", "System"]), 0.95),
    path: maybe(chance(0.6) ? "Assets/S/DamageSystem.cs" : pick(PATHS), 0.95),
    namespace: maybe(chance(0.8) ? "Game.Modules.S" : pick(NS), 0.95),
    query_components: maybe(chance(0.15) ? many(() => pick(["A", "B", "C"]), 6) : sysList(), 0.9),
    base_class: maybe(pick(["SystemBase", "JobSystemBase", "", "BurstSystem", "Other"]), 0.5),
    burst_component_count: maybe(pick([0, 1, 2, 3, 4, 5, -1, 1.5, -0, "2", null]), 0.35),
    inject_services: maybe(sysList(0.95), 0.4),
    system_order: maybe(pick([0, 5, -3, 1.5, 1e21, -0, "4", null]), 0.4),
    update_phase: maybe(pick(["Update", "FixedUpdate", "LateUpdate", "", "Nope"]), 0.4),
    run_before: maybe(sysList(0.95), 0.25),
    run_after: maybe(sysList(0.95), 0.25),
    requires_system: maybe(sysList(0.95), 0.25),
  });
const FLAGS = ["include_system", "include_service", "include_controller", "include_events", "include_signals", "include_model", "include_view", "include_data", "include_commands", "include_editor", "include_tests"];
const WORLDS: Step[][] = [
  [{ core: "layout" }],
  [{ core: "layout" }, { core: "templates" }],
  [{ core: "decl" }],
  [{ core: "decl" }, { core: "templates" }],
];
const MOD = "Assets/Modules/QuarryModule";
const PRESENT: Step[] = [
  { file: `${MOD}/Scripts/Systems/QuarrySystem.cs`, text: "class QuarrySystem {}" },
  { file: `${MOD}/Scripts/Services/QuarryService.cs`, text: "class QuarryService {}" },
  { file: `${MOD}/Scripts/Interfaces/IQuarryService.cs`, text: "public interface IQuarryService {}" },
  { file: `${MOD}/Scripts/Other/Stuff.cs`, text: "namespace X { public sealed class QuarryController : Controller { } }" },
  { file: `${MOD}/Scripts/Other/Commented.cs`, text: "// class QuarryModel\n/* class QuarryView */\nstruct  QuarryConfig {}" },
  { file: `${MOD}/Scripts/Other/Types.cs`, text: "record QuarryView; enum QuarryEvents { }\nclass CD_QuarryX {}" },
  { file: `${MOD}/Scripts/QuarryModuleConfig.cs`, text: "class QuarryModuleConfig {}" },
  { file: `${MOD}/quarrymoduleconfig.cs.bak`, text: "x" },
  { file: `${MOD}/Game.Modules.Quarry.asmdef`, text: "{\"name\":\"Hand.Made\"}" },
  { file: `${MOD}/Quarry.asmdef`, text: "not json" },
  { file: `${MOD}/Scripts/Deep/Other.asmdef`, text: "{\"name\":5}" },
  { file: `${MOD}/Tests/Tests.asmdef`, text: "{\"name\":\"Game.Modules.Quarry.Tests\"}" },
  { file: `${MOD}/Tests/Runtime/R.asmdef`, text: "\ufeff{\"name\":\"R\"}" },
  { file: `${MOD}/Elsewhere/Named.asmdef`, text: "{\"name\":\"Game.Modules.Quarry\"}" },
];
const moduleInput = (name: string) => {
  const input: Record<string, unknown> = { name };
  for (const flag of FLAGS) if (chance(0.3)) input[flag] = chance(0.75);
  if (chance(0.15)) input["path"] = pick(["Assets/Modules/QuarryModule", "Assets/Other/Q", "", "../x", "Assets/Modules/QuarryModule/"]);
  if (chance(0.15)) input["namespace"] = pick(NS);
  if (chance(0.25)) input["asset_folders"] = pick([[], ["Art"], ["Art/"], ["Prefabs", "Art/Models"], ["Nope"], ["Ar"], "Art", [5, null], ["Art//", "Scenes"]]);
  return input;
};

// ---- tool cases ------------------------------------------------------------------------------------
if (!heldOut) {
  for (const kind of Object.keys(TOOLS) as Kind[]) {
    const t = TOOLS[kind]();
    record.case(next("schema"), "schema", { kind }, () => ({ name: t.name, description: t.description, inputSchema: JSON.stringify(t.inputSchema) }));
    await tool("read only", kind, [], { name: "X" }, true);
  }
}
const good: Record<"component" | "mediator" | "system", Record<string, unknown>> = {
  component: { name: "Health", path: "Assets/C/HealthComponent.cs", namespace: "Game.C", fields: [{ name: "Value", type: "float" }] },
  mediator: { name: "Enemy", view_type: "EnemyView", path: "Assets/V/EnemyMediator.cs", namespace: "Game.V", bindings: [{ component: "Health", property: "Value", property_type: "float", view_method: "Set" }] },
  system: { name: "Damage", path: "Assets/S/DamageSystem.cs", namespace: "Game.S", query_components: ["Health", "Position"] },
};
if (!heldOut) {
  for (const kind of ["component", "mediator", "system"] as const) {
    await tool("plain", kind, BASE_WORLD, good[kind]);
    await tool("index down", kind, BASE_WORLD, good[kind], false, "index");
    await tool("taken", kind, BASE_WORLD, { ...good[kind], path: "Assets/Existing.cs" });
    await tool("folder in the way", kind, BASE_WORLD, { ...good[kind], path: "Assets/Folder.cs" });
    await tool("file as folder", kind, BASE_WORLD, { ...good[kind], path: "Assets/Existing.cs/X.cs" });
    await tool("link out", kind, [{ link: "Assets/Out", to: "/usr" }], { ...good[kind], path: "Assets/Out/X.cs" });
    await tool("link inside", kind, [{ dir: "Assets/Real" }, { link: "Assets/In", to: "$T/Assets/Real" }], { ...good[kind], path: "Assets/In/X.cs" });
    await tool("empty input", kind, [], {});
    for (const key of Object.keys(good[kind])) {
      for (const value of ODD) await tool(`odd ${key}`, kind, [], { ...good[kind], [key]: value });
    }
  }
  const list = { component: ["fields", ["name", "type", "default_value"]], mediator: ["bindings", ["component", "property", "property_type", "view_method"]] } as const;
  for (const kind of ["component", "mediator"] as const) {
    const [key, props] = list[kind];
    const base = (good[kind][key] as Record<string, unknown>[])[0]!;
    for (const prop of props) for (const value of ODD) await tool(`odd ${key}.${prop}`, kind, [], { ...good[kind], [key]: [{ ...base, [prop]: value }] });
    await tool("math stops the search", kind, [], { ...good[kind], [key]: [{ ...base, type: "float3", property_type: "float" }, { ...base, type: true }] });
  }
  for (const key of ["query_components", "inject_services", "run_before", "run_after", "requires_system", "base_class", "burst_component_count", "system_order", "update_phase"]) {
    for (const value of [...ODD, ["true"], [true], [5], "AB"]) {
      await tool(`odd system.${key}`, "system", [], { ...good.system, [key]: value });
      if (key !== "base_class") await tool(`odd job system.${key}`, "system", [], { ...good.system, base_class: "JobSystemBase", [key]: value });
    }
    await tool(`burst with ${key}`, "system", [], { ...good.system, burst_component_count: 2, [key]: "AB" });
  }
}
for (let i = 0; i < (heldOut ? 250 : 150); i++) {
  await tool("component", "component", BASE_WORLD, componentInput(), chance(0.02));
  await tool("mediator", "mediator", BASE_WORLD, mediatorInput(), chance(0.02));
  await tool("system", "system", BASE_WORLD, systemInput(), chance(0.02));
}

// analysis
const SOURCES: Step[] = [
  { file: "Assets/Modules/AModule/Scripts/AModuleConfig.cs", text: "using Strada.Core.Modules;\nnamespace Game.A { public class AModuleConfig : ModuleConfig { protected override void Configure(IModuleBuilder builder) { builder.RegisterService<IAService, AService>(); } } }" },
  { file: "Assets/Modules/AModule/Scripts/AService.cs", text: "namespace Game.A { public interface IAService {} public class AService : Service, IAService {} }" },
  { file: "Assets/Modules/AModule/Scripts/Health.cs", text: "namespace Game.A { public struct Health : IComponent { public float Value; } }" },
  { file: "Assets/Modules/AModule/Scripts/HealthSystem.cs", text: "namespace Game.A { [StradaSystem] public class HealthSystem : SystemBase { protected override void OnUpdate(float dt) { ForEach<Health>((int e, ref Health h) => {}); } } }" },
  { file: "Assets/Modules/AModule/Scripts/HudMediator.cs", text: "namespace Game.A { public class HudMediator : EntityMediator<HudView> {} public class HudController : Controller {} }" },
  { file: "Assets/Modules/AModule/Scripts/Events.cs", text: "namespace Game.A { public struct Died : IEvent {} class B { void C() { EventBus.Publish(new Died()); EventBus.Subscribe<Died>(x => {}); } } }" },
  { file: "Assets/Modules/AModule/Scripts/Broken.cs", text: "class {{{ \ud83c\udfa8" },
  { file: "Library/Skipped.cs", text: "class Skipped {}" },
];
if (!heldOut) {
  for (const fail of [null, "cache", "cache-down"]) {
    await tool(`analysis of nothing ${fail}`, "analyze", [], {}, false, fail);
    await tool(`analysis ${fail}`, "analyze", SOURCES, {}, false, fail);
  }
}
for (let i = 0; i < (heldOut ? 40 : 15); i++) await tool("analysis", "analyze", SOURCES.filter(() => chance(0.6)), {}, chance(0.2), pick([null, "cache"]));

// modules
if (!heldOut) {
  for (const [i, world] of WORLDS.entries()) {
    await tool(`fresh ${i}`, "module", world, { name: "Quarry" });
    const all = Object.fromEntries(FLAGS.map((f) => [f, true]));
    await tool(`everything ${i}`, "module", world, { name: "Quarry", ...all });
    await tool(`nothing ${i}`, "module", world, { name: "Quarry", ...Object.fromEntries(FLAGS.map((f) => [f, false])), asset_folders: [] });
    await tool(`present ${i}`, "module", [...world, ...PRESENT], { name: "Quarry", ...all });
    for (let k = 0; k < PRESENT.length; k++) await tool(`one present ${i}.${k}`, "module", [...world, PRESENT[k]!], { name: "Quarry", include_system: true, include_controller: true, include_data: true, include_model: true, include_view: true, include_events: true });
    await tool(`twice ${i}`, "module", [...world, ...PRESENT.slice(6, 7)], { name: "QuarryModule" });
  }
  await tool("no core", "module", [], { name: "Quarry" });
  await tool("empty core", "module", [{ core: "empty" }], { name: "Quarry" });
  await tool("core with manifest only", "module", [{ core: "manifest" }], { name: "Quarry" });
  await tool("unreadable layout", "module", [{ core: "config-only" }, { core: "manifest" }], { name: "Quarry" });
  await tool("unreadable templates", "module", [{ core: "layout" }, { templates: [["Files(string name", "AllFiles(string name"]] }], { name: "Quarry" });
  await tool("index down", "module", [{ core: "layout" }], { name: "Quarry" }, false, "index");
  await tool("module root is a file", "module", [{ core: "layout" }, { file: MOD, text: "x" }], { name: "Quarry" });
  await tool("a folder is a file", "module", [{ core: "layout" }, { file: `${MOD}/Scripts`, text: "x" }], { name: "Quarry" });
  await tool("dangling link for a folder", "module", [{ core: "layout" }, { link: `${MOD}/Tests`, to: "$T/nowhere" }], { name: "Quarry" });
  await tool("link inside the module", "module", [{ core: "layout" }, { dir: "Assets/Shared" }, { file: "Assets/Shared/A.asmdef", text: "{\"name\":\"Shared\"}" }, { link: `${MOD}/Tests`, to: "$T/Assets/Shared" }], { name: "Quarry" });
  for (const key of ["name", "path", "namespace", "include_tests", "include_service", "include_system", "asset_folders"]) {
    for (const value of ODD) await tool(`odd module.${key}`, "module", [{ core: "layout" }], { name: "Quarry", [key]: value });
  }
  for (const name of NAMES) await tool("named", "module", [{ core: "layout" }, { core: "templates" }], { name });
  // Cores that rename or drop an option, or drop a folder.
  for (const option of ["EcsSystem", "ModuleConfig", "Controller", "Events"]) {
    const renamed: [string, string][] = [[`public readonly bool ${option};`, `public readonly bool ${option}X;`], [`${option} = `, `${option}X = `]];
    await tool(`renamed ${option}`, "module", [{ core: "layout" }, { templates: renamed }], { name: "Quarry", include_system: true, include_controller: true, include_events: true });
  }
  await tool("no folder for the controller", "module", [{ core: "layout" }, { core: "templates" }, { file: `${CONFIG}/ModuleLayout.cs`, text: "new FolderEntry { Path = \"Code\", IsMandatory = true }\n new FolderEntry { Path = \"Code/S\", RequiredComponent = ComponentType.Service }" }], { name: "Quarry", include_controller: true, include_data: true });
  await tool("no mandatory folder", "module", [{ core: "templates" }, { file: `${CONFIG}/ModuleLayout.cs`, text: "new FolderEntry { Path = \"Code/C\", RequiredComponent = ComponentType.Controller }" }], { name: "Quarry", include_controller: true });
}
for (let i = 0; i < (heldOut ? 120 : 60); i++) {
  const extra = PRESENT.filter(() => chance(0.12));
  await tool("module", "module", [...pick(WORLDS), ...extra], moduleInput(chance(0.85) ? "Quarry" : pick(NAMES)));
}

// ---- layouts ---------------------------------------------------------------------------------------
const COMPONENTS = ["Service", "ServiceInterface", "Signals", "Events", "Commands", "EcsSystem", "View", "EntityMediator", "ModuleConfig", "None", "AssemblyDefinition"];
function layoutCase(source: string, selected: string[], optional: string[]) {
  record.case(next("layout"), "layout", { source, selected, optional }, () => {
    const folders = parseDeclaredFolders(source);
    const owners = parseFolderOwners(source);
    return {
      folders,
      owners: [...owners],
      forModule: foldersForModule(folders, new Set(selected), optional, owners),
      forComponent: COMPONENTS.map((c) => folderForComponent({ folders, folderOwners: owners }, c)),
      optional: optionalFolderPaths(folders),
    };
  });
}
const layoutBits = [
  "new FolderEntry { Path = \"Scripts\", IsMandatory = true },",
  "new FolderEntry{Path=\"Scripts/Services\",RequiredComponent=ComponentType.Service}",
  "new FolderEntry { Path = \"Scripts/Events\", RequiredComponent = ComponentType.Events }",
  "new  FolderEntry\n{ Path = \"Art\", IsOptional = true }",
  "new FolderEntry { Path = \"Art/Models\", IsOptional = true, IsMandatory = false }",
  "new FolderEntry { Path = \"Ärt 🎨\", IsOptional=true }",
  "new FolderEntry { Path = \"\", IsOptional = true }",
  "new FolderEntry { IsMandatory = true }",
  "new FolderEntry { Path = \"X\", RequiredComponent = ComponentType.None }",
  "public static ComponentType FolderOwner(ComponentType type) { switch (type) { case ComponentType.Signals: return ComponentType.Events; case ComponentType.ModuleConfig: case ComponentType.AssemblyDefinition: return ComponentType.None; default: return type; } }",
  "static ComponentType FolderOwner (ComponentType t) => t switch { ComponentType.Signals or ComponentType.Commands => ComponentType.Events, ComponentType.EntityMediator => ComponentType.View, ComponentType.ModuleConfig => ComponentType.None, _ => t };",
  "bool IsSelected(ComponentType t) { switch (t) { case ComponentType.View: return ComponentType.Service; } }",
  "ComponentType FolderOwner(ComponentType t);",
  "case ComponentType.Events or ComponentType.View: return ComponentType.Events;",
  "}", "{", ";",
];
for (let i = 0; i < 60; i++) {
  layoutCase(many(() => pick(layoutBits), 9).join(chance(0.5) ? "\n" : " "), many(() => pick(COMPONENTS), 4), many(() => pick(["Art", "Art/", "Art/Models", "Ärt 🎨", "Scripts", "A"]), 2));
}
if (!heldOut) {
  for (const source of [CORE_LAYOUT_SOURCE, CORE_DECLARATION_SOURCE]) layoutCase(source, ["Signals", "Service", "ModuleConfig"], ["Art"]);
  const worlds: Record<string, Step[]> = {
    none: [], empty: [{ core: "empty" }], manifest: [{ core: "manifest" }], "config only": [{ core: "config-only" }], "config only, installed": [{ core: "config-only" }, { core: "manifest" }],
    layout: [{ core: "layout" }], decl: [{ core: "decl" }], both: [{ core: "layout" }, { core: "decl" }],
    "a directory for a layout": [{ dir: `${CONFIG}/ModuleLayout.cs` }, { core: "manifest" }],
  };
  for (const [label, world] of Object.entries(worlds)) {
    const root = build(world);
    record.case(next(`lookup ${label}`), "lookup", { world }, () => mask({ lookup: readModuleLayout(root), notice: describeFrameworkInstall(root) }, root));
    rmSync(root, { recursive: true, force: true });
  }
  record.case(next("notice without a project"), "notice", {}, () => [describeFrameworkInstall(undefined), describeFrameworkInstall("")]);
}

// ---- templates -------------------------------------------------------------------------------------
const OPTIONS = ["ModuleConfig", "ServiceInterface", "Service", "Controller", "Model", "View", "EcsSystem", "EcsComponent", "EntityMediator", "ConfigData", "ValueObject", "Events", "Signals", "RuntimeTests", "EditorTests", "Summaries"];
type Selection = [string, boolean][];
const selection = (): Selection => OPTIONS.filter(() => chance(0.4)).map((o) => [o, chance(0.8)]);
function templates(label: string, input: Record<string, unknown>, source: string, renders: Selection[], whole = false) {
  record.case(next(label), "templates", { ...input, renders, whole }, () => {
    const parsed = parseModuleSourceTemplates(source, "F");
    return {
      options: parsed.options,
      renders: renders.map((r) => {
        try {
          return parsed.render("Harbor", "Game.Modules.Harbor", Object.fromEntries(r)).map((f) => [f.component, f.fileName, whole ? f.source : sha(f.source)]);
        } catch (error) {
          return { error: (error as Error).message };
        }
      }),
    };
  });
}
if (!heldOut) {
  const singles: Selection[] = [[], OPTIONS.map((o) => [o, true]), OPTIONS.map((o) => [o, false]), ...OPTIONS.map((o): Selection => [[o, true]])];
  templates("core, whole", { source: null }, CORE_TEMPLATES_SOURCE, singles.slice(0, 3), true);
  templates("core, one option", { source: null }, CORE_TEMPLATES_SOURCE, [...singles, [["Nope", true]], [["Nope", false]], [["Summaries", false], ["ModuleConfig", true]]]);
}
for (let i = 0; i < (heldOut ? 60 : 30); i++) templates("core, mixed", { source: null }, CORE_TEMPLATES_SOURCE, [selection(), selection(), selection()]);

// Core's file with tokens taken out, doubled or swapped for others.
const PIECES = [";", "{", "}", "(", ")", "=", "+", ".", ",", "\"", "$\"{name}\"", "null", "name", "switch", "new", "var ", "if", "else", "=>", "?", ":", "[", "]", "<", ">", "!", "==", "&&", "??", "return", "string", "//", "/*", "#", "@", "'", "\\", "x ", "1 ", "true", ".Length", ".Add(1)", "new List<string>()", "\n"];
const TOKEN = /[A-Za-z_][A-Za-z0-9_]*|[0-9]+|=>|==|!=|&&|\|\||\?\?|\S/g;
const coreTokens = [...CORE_TEMPLATES_SOURCE.replace(/\/\/.*$/gm, (m) => " ".repeat(m.length)).matchAll(TOKEN)];
function mutation(): { at: number; drop: number; text: string } {
  const at = pick(coreTokens);
  const mode = int(3);
  return { at: at.index!, drop: mode === 1 ? 0 : at[0].length, text: mode === 0 ? "" : pick(PIECES) };
}
for (let i = 0; i < (heldOut ? 700 : 350); i++) {
  const edits = many(mutation, chance(0.8) ? 1 : 3);
  if (edits.length === 0) edits.push(mutation());
  edits.sort((a, b) => b.at - a.at);
  const source = edits.reduce((s, e) => s.slice(0, e.at) + e.text + s.slice(e.at + e.drop), CORE_TEMPLATES_SOURCE);
  templates("mutated", { source: null, edits }, source, [OPTIONS.map((o) => [o, true]), selection()]);
}

// A small template file around a generated body, for the constructs Core does not use.
const mini = (body: string, extra = "") => `class T {
  public ModuleTemplateOptions(bool a = true, bool b = false) { A = a; B = b; }
  ${extra}
  public static List<GeneratedFile> Files(string name, string ns, ModuleTemplateOptions o) {
    var files = new List<GeneratedFile>();
    var sb = new StringBuilder();
    var list = new[] { "one", "two" };
    int n = 3;
    string s = "s";
    ${body}
    files.Add(new GeneratedFile(Config.ComponentType.Service, $"{name}.cs", sb.ToString()));
    return files;
  }
}`;
const NUM = () => pick(["n", "1", "0", "2", "7", "list.Length", "list.Count", "s.Length", "-n", "10", "1.5f", "100000000000"]);
const STR = (d: number): string =>
  d > 2 || chance(0.4)
    ? pick(["s", "name", "ns", "\"x\"", "\"\"", "@\"a\"\"b\\c\"", "\"\\t\\n\\\"\\u00e9\\uD83D\"", "'c'", "null", "\"é🎨\""])
    : pick([
        () => `${STR(d + 1)} + ${STR(d + 1)}`,
        () => `${STR(d + 1)} + ${NUM()}`,
        () => `${STR(d + 1)} + ${BOOL(d + 1)}`,
        () => `$"a{${NUM()}}b{{c}}{(${BOOL(d + 1)} ? ${STR(d + 1)} : "z")}"`,
        () => `(${BOOL(d + 1)} ? ${STR(d + 1)} : ${STR(d + 1)})`,
        () => `${STR(d + 1)} ?? ${STR(d + 1)}`,
        () => `new string(${STR(d + 1)}, ${NUM()})`,
        () => `Make(${STR(d + 1)})`,
        () => `F(${STR(d + 1)}, x => x + "!")`,
        () => `o.Twice(${STR(d + 1)})`,
      ])();
const BOOL = (d: number): string =>
  d > 2 || chance(0.4)
    ? pick(["true", "false", "A", "B", "o.A", "o.B", "o.C", "string.IsNullOrEmpty(s)", "string.IsNullOrEmpty(null)"])
    : pick([
        () => `!${BOOL(d + 1)}`,
        () => `${BOOL(d + 1)} && ${BOOL(d + 1)}`,
        () => `${BOOL(d + 1)} || ${BOOL(d + 1)}`,
        () => `${NUM()} ${pick(["<", ">", "<=", ">=", "==", "!="])} ${NUM()}`,
        () => `${STR(d + 1)} ${pick(["==", "!="])} ${STR(d + 1)}`,
        () => `list == ${pick(["list", "list.ToArray()", "null"])}`,
        () => `(${NUM()} ${pick(["+", "-", "*", "/", "%"])} ${NUM()}) ${pick([">", "=="])} ${NUM()}`,
      ])();
const STMT = (d: number): string =>
  pick([
    () => `sb.AppendLine(${STR(d)});`,
    () => `sb.AppendLine();`,
    () => `sb.Append(${STR(d)}).Append(${NUM()});`,
    () => `var v${int(3)} = ${STR(d)};`,
    () => `s = ${STR(d)};`,
    () => `n = n ${pick(["+", "-", "*", "/", "%"])} ${NUM()};`,
    () => `if (${BOOL(d)}) ${d > 2 ? ";" : STMT(d + 1)}`,
    () => `if (${BOOL(d)}) { ${STMT(d + 1)} } else { ${STMT(d + 1)} }`,
    () => `foreach (var u in list) { sb.AppendLine(u); ${d > 1 ? "" : STMT(d + 1)} }`,
    () => `list.Add(${STR(d)});`,
    () => `list.Insert(${pick(["0", "1", "-1", "99", "1.5f", "n"])}, ${STR(d)});`,
    () => `void W(string a, int b) { sb.AppendLine(a + b); } W(${STR(d)}, ${NUM()});`,
    () => `Action<string> act = a => sb.AppendLine(a); act(${STR(d)});`,
    () => `var g = () => { return ${STR(d)}; }; sb.Append(g());`,
    () => `var h = (a, b) => a + b; sb.Append(h(${NUM()}, ${STR(d)}));`,
    () => `sb.Append(${NUM()} / ${NUM()});`,
    () => `if (s == "s") return files;`,
    () => `return;`,
    () => `var y = Array.Empty<string>(); sb.Append(y.Length);`,
    () => `sb.Append(Config.ComponentType.Service);`,
    () => `sb.Append(list);`,
    () => `var w = new List<string>(4) { "q" }; sb.Append(w.Count);`,
    () => `x = 1;`,
    () => `s.Length = 1;`,
    () => `n();`,
    () => `Make(1, 2);`,
    () => `list[0] = s;`,
    () => `for (;;) {}`,
    () => `#region r\n sb.Append(1);\n#endregion\n`,
    () => `#if X\n`,
    () => `/* c */ // d\n`,
  ])();
const HELPERS = `static string Make(string a) => "<" + a + ">";
  static string F(string a, Func<string, string> f) { return f(a); }
  public string Twice(string a) => A ? a + a : Make(a);`;
for (let i = 0; i < (heldOut ? 1500 : 500); i++) {
  const body = many(() => STMT(0), 5).join("\n    ");
  templates("mini", { source: mini(body, HELPERS) }, mini(body, HELPERS), [[], [["B", true]]], true);
}
if (!heldOut) {
  const odd = [
    mini("", "static string Make(string a) => Make(a);") .replace("var n", "Make(s); var n"),
    mini("var grow = new[] { 1 }; foreach (var g in grow) grow.Add(g);"),
    mini("foreach (var g in s) {}"),
    mini("sb.Append(new string(\"a\", -1));"),
    mini("sb.Append(new string(\"a\", 0 - 1.5f));"),
    mini("sb.Append(new string(\"a\", 1 / 0));"),
    mini("sb.Append(new string(\"abcdefgh\", 100000000000));"),
    mini("sb.Append(1 / 0); sb.Append(0 - 1 / 0); sb.Append(0 % 0); sb.Append(10000000000 * 10000000000000);"),
    mini("var q = \"ab\"; foreach (var i in new[] { 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30 }) q = q + q; sb.Append(q.Length);"),
    mini("").replace("{ A = a; B = b; }", "=> A = a;"),
    mini("").replace("{ A = a; B = b; }", "{ A = a; B = b; A = b; }"),
    mini("").replace("{ A = a; B = b; }", "{ var z = a; }"),
    mini("").replace("{ A = a; B = b; }", "{ A = c; }"),
    mini("").replace("bool b = false", "int b = 0"),
    mini("").replace("public ModuleTemplateOptions", "public Options"),
    mini("").replace("return files;", "return s;"),
    mini("").replace("return files;", "return list;"),
    mini("sb.Append(\"\\q\");"),
    mini("sb.Append(\"\\🎨\");"),
    mini("sb.Append(\"open);"),
    mini("sb.Append($\"{\"a\"}\");"),
    mini("sb.Append($\"{n:x}\");"),
    mini("sb.Append($\"{}\");"),
    mini("sb.Append($\"{n n}\");"),
    mini("sb.Append($@\"x\");"),
    mini("sb.Append('ab');"),
    mini("sb.Append(Make<string>(s));", HELPERS),
    mini("var d = new Dictionary<string, int>();"),
    mini("var d = new Foo();"),
    mini("var d = new();"),
    mini("sb.Append(Make(a: s));", HELPERS),
    mini("var f = (string a) => a;"),
    mini("sb.Append(" + "(".repeat(20) + "1" + ")".repeat(20) + ");"),
    "", "class T {}", "#define X\nclass T {}", "static void Files() {", "int Files(a b c) => ;",
  ];
  for (const [i, source] of odd.entries()) templates(`odd ${i}`, { source }, source, [[], [["B", true]]], true);
}

// ---- style -----------------------------------------------------------------------------------------
const WORDS = ["pixel art", "Pixel-Art", "16-bit", "8 bit", "low poly", "Low-Poly", "voxel", "painterly", "watercolor", "hand painted", "toon", "cartoon", "cel-shaded", "celshaded", "chibi", "comic book", "realistic", "PBR", "military", "shooter", "simulation", "cartoonish", "real-time 3D", "realtime", "free-rotating camera", "freely rotating camera", "orbit camera", "3d gameplay", "pre-rendered", "prerendered", "sprite sheets", "spritesheet", "billboard", "2d sprites", "sprite-native", "a garden", "#fff", "#FfF", "#1a2B3c", "#123456", "#abcdef", "#000", "#111111", "#222222", "#12345", "#1234567", "#ggg", "İSTANBUL", "Ꭰ", "\n\n"];
const gdd = () => many(() => pick(WORDS), 8).join(pick([" ", ", ", "\n", "\n## "]));
for (let i = 0; i < 60; i++) {
  const text = gdd();
  record.case(next("palette"), "palette", { text }, () => paletteFromText(text));
}
const PROFILE = { family: "pixel", pipeline: "sprite-native", proportions: { widthScale: 1.2, headScale: 0.6 }, palette: ["#aabbcc", "#AABBCC"], outline: { width: 1, color: "#010203" }, shading: "unlit", references: ["A"], notes: "n" };
const BAD = [undefined, null, 0, 4, -1, "x", "#12345", [], ["#ffffff"], [1], {}, true, Array(9).fill("#ffffff"), "glossy", "toon-casual", "unspecified", 0.5, 1.5, 2, 2.01];
const profile = (): unknown => {
  const out: Record<string, unknown> = structuredClone(PROFILE);
  for (let k = int(4); k > 0; k--) {
    const key = pick(["family", "pipeline", "proportions", "palette", "outline", "shading", "references", "notes", "extra", "proportions.widthScale", "outline.width", "outline.color", "proportions.headScale"]);
    const value = pick(BAD);
    const [a, b] = key.split(".") as [string, string?];
    if (b === undefined) out[a] = value;
    else if (typeof out[a] === "object" && out[a] !== null) (out[a] as Record<string, unknown>)[b] = value;
  }
  if (chance(0.2)) out["family"] = pick(["toon-casual", "realistic", "lowpoly", "painterly", "unspecified"]);
  if (chance(0.3)) out["shading"] = pick(["glossy", "flat", "pbr-realistic", "unlit"]);
  if (chance(0.3)) out["notes"] = pick(["", "  padded  ", "n".repeat(119) + "🎨 tail", "\ufeff x \u00a0"]);
  return JSON.parse(JSON.stringify(out));
};
async function analyze(label: string, text: string, provider: { reply?: string; reject?: string; streaming: boolean } | null, option: boolean | null) {
  const calls: unknown[] = [];
  const answer = async (how: string, system: string, user: string) => {
    calls.push([how, sha(system), user.length > 2000 ? [user.length, sha(user)] : user]);
    if (provider!.reject !== undefined) throw new Error(provider!.reject);
    return { text: provider!.reply!, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
  };
  const made = provider === null ? undefined : {
    name: "fake",
    capabilities: { streaming: provider.streaming, maxTokens: 1000, structuredStreaming: false, toolCalling: false, vision: false, systemPrompt: true },
    chat: (system: string, messages: { content: string }[]) => answer("chat", system, messages[0]!.content),
    chatStream: (system: string, messages: { content: string }[]) => answer("stream", system, messages[0]!.content),
  };
  takeLog();
  const name = next(label);
  const outcome = await new StyleAnalysis(made as never, option === null ? {} : { streamingEnabled: option }).analyze(text);
  await settle();
  const logs = takeLog();
  record.case(name, "analyze", { text, provider, option }, () => ({ outcome, calls, logs }));
}
const JSONISH = () => {
  const body = JSON.stringify(profile());
  return pick([
    () => body,
    () => `Here you go:\n\`\`\`json\n${body}\n\`\`\``,
    () => `<reasoning>draft {"family":"x"}</reasoning>\n${body}`,
    () => `<think>{</think>${body}`,
    () => `<reasoning>${body}`,
    () => `<rea<think></think>soning>{"a":1}</reasoning>${body}`,
    () => `<<reasoning>x</reasoning>think>{</think>${body}`,
    () => `<think>x</think><thinking>y</thinking>${body} {`,
    () => body.slice(0, body.length - 1 - int(5)),
    () => `{ "a": "}" } ${body}`,
    () => `no object here`,
    () => `{not json}`,
    () => `{"a":"\\"}{"} tail`,
    () => `\\{ {"x":1}`,
    () => `"{" ${body}`,
    () => ``,
    () => `<thinking>${body}</thinking>`,
    () => `text </think> ${body}`,
  ])();
};
for (let i = 0; i < (heldOut ? 400 : 200); i++) {
  const provider = chance(0.15) ? null : chance(0.08) ? { reject: pick(["boom", "x".repeat(199) + "🎨tail"]), streaming: chance(0.5) } : { reply: JSONISH(), streaming: chance(0.5) };
  await analyze("analyze", gdd(), provider, pick([null, true, false]));
}
if (!heldOut) await analyze("a long document", `${"# Heading\n- point: value\nprose about a cartoon look. ".repeat(12000)} #abc`, { reply: "{}", streaming: false }, null);
for (let i = 0; i < 200; i++) {
  const value = profile();
  record.case(next("profile"), "profile", { value }, () => {
    const parsed = styleProfileSchema.safeParse(value);
    return parsed.success ? { data: parsed.data, prompt: describeStyleForPrompt(parsed.data) } : null;
  });
}
record.case(next("defaults"), "defaults", {}, () => ["toon-casual", "realistic", "pixel", "lowpoly", "painterly", "unspecified", "zzz"].map((f) => familyDefaults(f as never)));
const FILES = [null, "", "not json", "{}", JSON.stringify(PROFILE), "\ufeff" + JSON.stringify(PROFILE), JSON.stringify({ family: "pixel", pipeline: "sprite-native", palette: ["#000000"], shading: "flat", extra: 1 }), "[1]", "null"];
for (const text of FILES) {
  const root = mkdtempSync(join(tmpdir(), "uni1-style-"));
  if (text !== null) writeFileSync(join(root, "style.json"), text);
  record.case(next("load"), "load", { text }, () => {
    const loaded = loadStyleProfile(root);
    if (loaded === undefined) return { loaded: null };
    saveStyleProfile(root, loaded);
    return { loaded, saved: readFileSync(join(root, "style.json"), "utf8") };
  });
  rmSync(root, { recursive: true, force: true });
}

record.write();
rmSync(logRoot, { recursive: true, force: true });
