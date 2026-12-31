// One case against the original as it is shipped (the tsc build in `dist/`), under plain Node.
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

const [repository, root, kind, caseFile] = process.argv.slice(2);
const the = JSON.parse(readFileSync(caseFile, "utf8"));
const unmask = (value) => JSON.parse(JSON.stringify(value).replaceAll("<root>", root));
const built = (path) => import(pathToFileURL(join(repository, "dist", path)).href);

registerHooks({
  resolve(specifier, context, next) {
    // The speech packages are the case's stand-ins, never the repository's.
    if (specifier === "@huggingface/transformers" || specifier === "wavefile") {
      return next(specifier, { ...context, parentURL: pathToFileURL(join(root, "engine.mjs")).href });
    }
    return next(specifier, context);
  },
});

const { createLogger } = await built("utils/logger.js");
const logFile = join(root, "..", "log.txt");
createLogger("debug", logFile);
const results = [];
const failure = (error) => ({
  message: error instanceof Error ? error.message : String(error),
  name: error instanceof Error ? error.name : "Error",
  ...(error instanceof Error && error.code !== undefined ? { code: String(error.code) } : {}),
});
const waitFor = async (path) => {
  const until = Date.now() + 60_000;
  while (!existsSync(path)) {
    if (Date.now() > until) throw new Error(`no ${path}`);
    await new Promise((r) => setTimeout(r, 5));
  }
};

if (kind === "bundled") {
  const { loadSkillTools } = await built("skills/skill-loader.js");
  for (const name of the.names) {
    const skill = { manifest: { name, version: "1", description: "d" }, tier: "bundled", path: join(repository, "dist/skills/bundled", name) };
    const tools = await loadSkillTools(skill);
    results.push(tools.map((t) => ({ name: t.name, description: t.description, inputSchema: t.inputSchema, metadata: t.metadata, isPlugin: t.isPlugin })));
  }
} else if (kind === "skill") {
  const { loadSkillTools } = await built("skills/skill-loader.js");
  const skillDir = join(root, "demo");
  const skill = { manifest: { name: "demo", version: "1", description: "d" }, tier: "workspace", path: skillDir };
  let tools = [];
  let old = [];
  for (const step of unmask(the.steps)) {
    if (step.op === "write") {
      for (const [name, text] of Object.entries(step.files)) writeFileSync(join(skillDir, name), text);
      results.push({});
    } else if (step.op === "load") {
      try {
        const loaded = await loadSkillTools(skill);
        old = tools;
        tools = loaded;
        results.push({
          tools: tools.map((t) => ({
            name: t.name,
            description: t.description,
            inputSchema: t.inputSchema,
            metadata: t.metadata,
            isPlugin: t.isPlugin,
          })),
        });
      } catch (error) {
        results.push({ error: failure(error).message });
      }
    } else {
      const tool = (step.op === "oldCall" ? old : tools).find((t) => t.name === step.tool);
      const context = { ...(step.context ?? { projectPath: root, workingDirectory: root, readOnly: false }) };
      const controller = new AbortController();
      if (step.signal || step.abortAfter) context.signal = controller.signal;
      if (step.signal === "aborted") controller.abort();
      try {
        const running = tool.execute(step.input ?? {}, context);
        if (step.abortAfter) {
          await waitFor(join(root, step.abortAfter));
          controller.abort();
        }
        const result = await running;
        results.push({ result: { content: result.content, isError: result.isError, metadata: result.metadata } });
      } catch (error) {
        results.push({ thrown: failure(error) });
      }
    }
  }
} else {
  const engine = await built("core/local-stt-engine.js");
  for (const step of the.calls) {
    const wav = Buffer.from("RIFF invented audio");
    const calls = Array.from({ length: step.together ?? 1 }, () => engine.transcribeLocal(wav, "audio/wav"));
    results.push(...(await Promise.all(calls)));
  }
}

await new Promise((r) => setTimeout(r, 200));
const lines = (path) => (existsSync(path) ? readFileSync(path, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);
const logs = lines(logFile)
  .filter((entry) => entry.level !== "debug" || /STT|wavefile|transformers/.test(entry.message))
  .map(({ timestamp, service, ...entry }) => entry);
writeFileSync(join(root, "..", "outcome.json"), JSON.stringify({ results, logs, events: lines(join(root, "events.log")) }));
