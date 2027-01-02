// The Node helper of sb-nodehost: the one process that runs the JavaScript of Strada.MCP and of
// plugins. It speaks frames (a 4-byte big-endian length, then JSON) on descriptor 3, never on
// stdout: modules print there. Every decision is the Rust side's; this file only does what needs a
// live JavaScript value.

import { existsSync } from "node:fs";
import { connect, Socket } from "node:net";
import { basename, resolve } from "node:path";
import { pathToFileURL } from "node:url";

// Windows has no descriptor 3 to inherit: the Rust side names two pipes, one each way.
const at = process.env.SB_NODEHOST_PIPE;
delete process.env.SB_NODEHOST_PIPE;
// Node has started: now the two variables it reads at its start are what the Rust side's
// `process.env` holds.
for (const [name, value] of Object.entries(JSON.parse(process.env.SB_NODEHOST_NODE_ENV ?? "{}"))) {
  if (value === null) delete process.env[name];
  else process.env[name] = value;
}
delete process.env.SB_NODEHOST_NODE_ENV;
const pipe = at ? connect(`${at}-in`) : new Socket({ fd: 3, readable: true, writable: true });
// The outbound pipe is write-only, so Node sees its readable side end at once; without
// `allowHalfOpen` it would then refuse every write.
const out = at ? connect({ path: `${at}-out`, allowHalfOpen: true }) : pipe;
out.on("error", () => process.exit(1));
/** Objects by the handle the Rust side chose. */
const held = new Map();
/** The abort controllers of the calls in flight, by request id. */
const aborts = new Map();

function send(message) {
  const body = Buffer.from(JSON.stringify(message), "utf8");
  const head = Buffer.alloc(4);
  head.writeUInt32BE(body.length);
  out.write(Buffer.concat([head, body]));
}

const messageOf = (error) => {
  try {
    return error instanceof Error ? String(error.message) : String(error);
  } catch (unprintable) {
    return unprintable.message;
  }
};

const thrown = (error) => {
  const out = { message: messageOf(error) };
  try {
    if (Array.isArray(error?.issues)) out.issues = JSON.parse(JSON.stringify(error.issues));
  } catch {
    // Issues that are not data are dropped with their error's message kept.
  }
  return out;
};

/** The request whose synchronous part runs now: the Rust side may be blocked on it. */
let during;

const emit = (event, handle, members) => send({ event, handle, during, ...members });

function sendLog(level, message, meta) {
  let plain;
  try {
    plain = meta === undefined ? undefined : JSON.parse(JSON.stringify(meta));
  } catch {
    plain = undefined;
  }
  send({ event: "log", during, level, message: String(message), meta: plain });
}

process.on("unhandledRejection", (error) => sendLog("error", "Unhandled rejection in the Node helper", thrown(error)));

/** One module file by its file: URL — for tsx as much as for Node. */
async function importModuleFile(candidate) {
  const url = pathToFileURL(candidate).href;
  if (candidate.endsWith(".ts")) {
    const { tsImport } = await import("tsx/esm/api");
    return await tsImport(url, import.meta.url);
  }
  return await import(url);
}

async function importFirstAvailable(paths) {
  let lastError;
  for (const candidate of paths) {
    if (!existsSync(candidate)) continue;
    try {
      return await importModuleFile(candidate);
    } catch (error) {
      lastError = error;
    }
  }
  if (lastError) throw lastError;
  throw new Error(`No loadable module found for: ${paths.map((p) => basename(p)).join(", ")}`);
}

async function importOptionalFirstAvailable(paths) {
  for (const candidate of paths) {
    if (!existsSync(candidate)) continue;
    try {
      return await importModuleFile(candidate);
    } catch {
      continue;
    }
  }
  return null;
}

const isBridgeAware = (value) =>
  typeof value === "object" && value !== null && "setBridgeClient" in value && typeof value.setBridgeClient === "function";
const isEditorRouterAware = (value) =>
  typeof value === "object" && value !== null && "setEditorRouter" in value && typeof value.setEditorRouter === "function";

const maybeBoolean = (value) => (value === undefined ? undefined : Boolean(value));

function metadataOf(metadata) {
  return {
    category: metadata?.category,
    requiresBridge: maybeBoolean(metadata?.requiresBridge),
    requiredBridgeMethods: metadata?.requiredBridgeMethods,
    requiredBridgeCapabilities: metadata?.requiredBridgeCapabilities,
    dangerous: maybeBoolean(metadata?.dangerous),
    readOnly: maybeBoolean(metadata?.readOnly),
    timeoutMs: metadata?.timeoutMs,
    absent: metadata === undefined || metadata === null ? String(metadata) : undefined,
  };
}

function bootstrap({ handle, config }) {
  const entry = held.get(handle);
  const [{ bootstrap: run }, { ToolRegistry }] = entry.modules;
  const noOp = () => {};
  const result = run({
    config,
    server: { registerTool: noOp, resource: noOp, prompt: noOp },
    toolRegistry: new ToolRegistry(),
    resourceRegistry: { register: noOp },
    promptRegistry: { register: noOp },
  });
  entry.tools = [...(result.tools ?? [])];
  entry.resources = [...(result.resources ?? [])];
  const prompts = [...(result.prompts ?? [])];
  entry.bridgeAwareTools = (result.bridgeAwareTools ?? []).filter(isBridgeAware);
  entry.bridgeAwareResources = (result.bridgeAwareResources ?? []).filter(isBridgeAware);
  entry.editorRouterAwareTools = (result.editorRouterAwareTools ?? []).filter(isEditorRouterAware);
  const context = result.toolContext;
  return {
    tools: entry.tools.map((tool) => ({
      name: tool.name,
      description: tool.description,
      inputSchema: tool.inputSchema,
      metadata: metadataOf(tool.metadata),
      resolves: typeof tool.setToolResolver === "function",
    })),
    resources: entry.resources.length,
    prompts: prompts.length,
    bridgeAwareTools: entry.bridgeAwareTools.length,
    bridgeAwareResources: entry.bridgeAwareResources.length,
    editorRouterAwareTools: entry.editorRouterAwareTools.length,
    toolContext: {
      projectPath: context?.projectPath,
      workingDirectory: context?.workingDirectory,
      readOnly: context?.readOnly,
      unityBridgeConnected: context?.unityBridgeConnected,
      allowedPaths: context?.allowedPaths,
    },
  };
}

function build({ handle, routerOptions, managerConfig }) {
  const entry = held.get(handle);
  const [, , bridgeModule, routerModule] = entry.modules;
  // The object the router and the runtime share: the runtime writes unityBridgeConnected to it.
  entry.toolContext = routerOptions.toolContext;
  if (routerModule?.UnityEditorRouter) {
    const logger = {
      debug: (message, meta) => sendLog("debug", message, meta),
      info: (message, meta) => sendLog("info", message, meta),
      warn: (message, meta) => sendLog("warn", message, meta),
      error: (message, meta) => sendLog("error", message, meta),
      child() {
        return this;
      },
    };
    entry.router = new routerModule.UnityEditorRouter({
      ...routerOptions,
      preferredInstanceId: undefined,
      logger,
      toolContext: entry.toolContext,
      bridgeAwareTools: entry.bridgeAwareTools,
      bridgeAwareResources: entry.bridgeAwareResources,
      editorRouterAwareTools: entry.editorRouterAwareTools,
    });
  }
  entry.manager = entry.router ? null : (bridgeModule?.BridgeManager?.fromConfig(managerConfig) ?? null);
  return {
    router: Boolean(entry.router),
    manager: Boolean(entry.manager),
    retarget: Boolean(entry.router?.retarget),
    listEditors: Boolean(entry.router?.listEditors),
  };
}

function follow({ handle }) {
  const entry = held.get(handle);
  const router = entry.router;
  const retarget = router.retarget?.bind(router);
  entry.retarget = retarget;
  const disconnect = router.disconnect?.bind(router);
  if (disconnect) {
    router.disconnect = () => {
      emit("router.disconnect", handle);
      return disconnect();
    };
  }
  if (retarget) {
    router.retarget = (request) => {
      emit("router.retarget", handle);
      return retarget(request);
    };
  }
}

/** What Node says where a path is no text. */
function noPath(path) {
  if (typeof path === "string") return undefined;
  try {
    resolve(path);
  } catch (error) {
    return error.message;
  }
}

const clientOf = (entry) => entry.manager?.client;
const hasRequest = (client) => Boolean(client && typeof client.request === "function");

/** The number the Rust side names a manager's client by; an earlier one stays known for a while. */
function numbered(entry, client) {
  entry.clients ??= new Map();
  for (const [number, known] of entry.clients) if (known === client) return number;
  const number = (entry.lastClient = (entry.lastClient ?? 0) + 1);
  entry.clients.set(number, client);
  if (entry.clients.size > 16) entry.clients.delete(entry.clients.keys().next().value);
  return number;
}

/** What the Rust side reads of a manager, as it is now. */
function managerState({ handle }) {
  const entry = held.get(handle);
  const client = clientOf(entry);
  const present = client !== null && client !== undefined;
  return { client: present ? numbered(entry, client) : null, request: hasRequest(client), isConnected: entry.manager?.isConnected === true };
}

async function capabilities({ handle, source, client: number }) {
  const entry = held.get(handle);
  const client = source === "router" ? entry.router?.getBridgeClient?.() : (entry.clients?.get(number) ?? clientOf(entry));
  const answer =
    typeof client.getCapabilities === "function"
      ? await client.getCapabilities()
      : typeof client.ensureCapabilities === "function"
        ? await client.ensureCapabilities()
        : await client.request("bridge.getCapabilities", {});
  return answer ?? null;
}

/** The call a context was made for. A copy of the context keeps it. */
const CALL = Symbol("call");

/** The reason the Rust side's signal was aborted with; `undefined` is `abort()`'s own. */
function reasonOf(reason) {
  if (reason?.timedOut) return new DOMException("The operation was aborted due to timeout", "TimeoutError");
  return reason?.error === undefined ? reason?.value : new Error(reason.error);
}

function contextFor(id, { context, hasSignal, aborted, reason }) {
  context[CALL] = id;
  if (hasSignal) {
    const controller = new AbortController();
    if (aborted) controller.abort(reasonOf(reason));
    aborts.set(id, controller);
    context.signal = controller.signal;
  }
  return context;
}

/** What settles the calls of the Rust side's tools, by the number each call was given. */
const awaited = new Map();
let calls = 0;

/** A tool of the Rust side as a module sees it: its members, and an `execute` that runs there. */
function brainTool(handle, index, { number, ...members }) {
  return {
    ...members,
    execute(input, context) {
      const call = ++calls;
      const signal = context?.signal;
      const own = signal !== undefined && signal !== null && signal === aborts.get(context[CALL])?.signal;
      const abort = () => emit(`brain.abort:${index}`, handle, { call });
      return new Promise((resolve, reject) => {
        emit(`brain.execute:${index}`, handle, {
          call,
          number,
          input,
          within: context?.[CALL],
          context: { ...context, signal: undefined },
          signal: own ? "own" : signal ? (signal.aborted ? "aborted" : "other") : undefined,
        });
        awaited.set(call, { resolve, reject });
        if (signal && !own) signal.addEventListener("abort", abort, { once: true });
      }).finally(() => signal?.removeEventListener?.("abort", abort));
    },
  };
}

/** The Rust side's tools that the resolver of one tool answers with, by name. */
function brainTools(handle, index) {
  const entry = held.get(handle);
  if (!entry) return new Map();
  entry.brain ??= new Map();
  if (!entry.brain.has(index)) entry.brain.set(index, new Map());
  return entry.brain.get(index);
}

/** JSON's reading of a value, or nothing where it has none. */
function data(value) {
  if (typeof value === "string") return value;
  try {
    return value === undefined ? undefined : JSON.parse(JSON.stringify(value));
  } catch {
    return undefined;
  }
}

/** One tool of a skill, read and copied as `loadSkillTools` and `namespaceRuntimeTool` do. */
function skillCopy(tool, name) {
  let metadata;
  let failed;
  try {
    metadata = tool.metadata ? tool.metadata : typeof tool.getMetadata === "function" ? tool.getMetadata() : undefined;
  } catch (error) {
    failed = thrown(error);
    // The declaration that stands in for it holds the description, which may throw in turn.
    void tool.description;
  }
  const copy = {
    ...tool,
    name,
    execute: tool.execute.bind(tool),
    isPlugin: true,
    ...(metadata ? { metadata } : {}),
  };
  return { copy, failed };
}

const METADATA = ["name", "description", "category", "riskLevel", "isReadOnly", "requiresConfirmation", "version", "author", "dependencies", "tags"];

/** Declared metadata, its members read one by one: they may be a class's, or a function's. */
function declaredMetadata(metadata) {
  if (!metadata) return undefined;
  const out = {};
  for (const key of METADATA) {
    try {
      out[key] = data(metadata[key]);
    } catch {
      // A member that cannot be read is left out.
    }
  }
  return out;
}

/** The Rust side's `process.env` as this process last took it over. */
let environment = { ...process.env };

/** Takes over what changed there, so that what a module set here itself stays. */
function takeEnvironment(given) {
  for (const name of Object.keys(environment)) if (!Object.hasOwn(given, name)) delete process.env[name];
  for (const [name, value] of Object.entries(given)) if (environment[name] !== value) process.env[name] = value;
  environment = given;
}

/** The base64 of a typed array, with the kind of its numbers. */
function samplesOut(samples) {
  const array = samples instanceof Float32Array || samples instanceof Float64Array ? samples : Float64Array.from(samples);
  return {
    kind: array instanceof Float32Array ? "f32" : "f64",
    bytes: Buffer.from(array.buffer, array.byteOffset, array.byteLength).toString("base64"),
  };
}

function samplesIn(kind, bytes) {
  const buffer = Buffer.from(bytes, "base64");
  const own = new Uint8Array(buffer.length);
  own.set(buffer);
  return kind === "f32" ? new Float32Array(own.buffer) : new Float64Array(own.buffer);
}

/** The speech packages, and what they made. */
let transformers;
let wavefile;
const pipelines = new Map();
const waves = new Map();

async function loadTransformers() {
  if (transformers) return transformers;
  // The string concatenation is the original's.
  const module = await import("@huggingface/transformers" + "");
  return (transformers = { factory: module["pipeline"], env: module["env"] });
}

async function loadWavefile() {
  if (wavefile) return wavefile;
  const module = await import("wavefile" + "");
  return (wavefile = { ctor: module["WaveFile"] ?? module["default"]?.["WaveFile"] ?? null });
}

/** Sets the cache folder, once in the life of this process. */
async function setCacheDir(cacheDir) {
  const loaded = await loadTransformers();
  if (loaded.env && cacheDir !== undefined && loaded.cacheDir !== cacheDir) {
    loaded.env["cacheDir"] = cacheDir;
    loaded.cacheDir = cacheDir;
  }
  return loaded;
}

async function makePipeline(task, model, cacheDir) {
  const { factory: pipelineFactory } = await setCacheDir(cacheDir);
  return await pipelineFactory(task, model);
}

/** The pipeline a handle stands for; a helper started after the one that made it makes it again. */
function pipelineOf({ handle, task, model, cacheDir }) {
  let made = pipelines.get(handle);
  if (!made) {
    made = makePipeline(task, model, cacheDir).then((pipeline) => ({ pipeline }));
    pipelines.set(handle, made);
    made.catch(() => pipelines.delete(handle));
  }
  return made;
}

let validators;

const operations = {
  async schemaCompile({ handle, schema }) {
    validators ??= new (await import("@modelcontextprotocol/sdk/validation/ajv")).AjvJsonSchemaValidator();
    held.set(handle, { validate: validators.getValidator(schema) });
  },
  schemaValidate({ handle, content }) {
    const result = held.get(handle).validate(content);
    return result.valid ? null : String(result.errorMessage);
  },
  async import({ handle, bootstrap: boot, registry, bridge, router }) {
    const modules = await Promise.all([
      importFirstAvailable(boot),
      importFirstAvailable(registry),
      importOptionalFirstAvailable(bridge),
      importOptionalFirstAvailable(router),
    ]);
    held.set(handle, { modules });
  },
  bootstrap,
  build,
  follow,
  capabilities,
  context({ handle, connected }) {
    const context = held.get(handle).toolContext;
    if (context) context.unityBridgeConnected = connected;
  },
  bridgeClient({ handle, list, index, client }) {
    const entry = held.get(handle);
    const aware = list === "tools" ? entry.bridgeAwareTools : entry.bridgeAwareResources;
    aware[index].setBridgeClient(client === null ? null : (entry.clients?.get(client) ?? clientOf(entry) ?? null));
  },
  brainTool({ handle, index, name, tool }) {
    const tools = brainTools(handle, index);
    if (tool) tools.set(name, brainTool(handle, index, tool));
    else tools.delete(name);
  },
  setToolResolver({ handle, index }) {
    const tools = brainTools(handle, index);
    held.get(handle).tools[index].setToolResolver({ get: (name) => tools.get(name) });
  },
  clearRouter({ handle, index }) {
    held.get(handle).editorRouterAwareTools[index].setEditorRouter(null);
  },
  async execute(args, id) {
    const tool = held.get(args.handle).tools[args.index];
    const exec = tool.execute(args.input, contextFor(id, args));
    // The original chains on what it gets, and fails where that is no promise.
    exec.finally(() => {}).catch(() => {});
    const result = await exec;
    return {
      content: result.content,
      isError: maybeBoolean(result.isError),
      executionTimeMs: result.metadata?.executionTimeMs,
      filesAffected: result.metadata?.filesAffected,
    };
  },
  managerListen({ handle }) {
    const { manager } = held.get(handle);
    manager.on("stateChange", (state) => emit("bridge.state", handle, { state, manager: managerState({ handle }) }));
    manager.on("error", (error) => emit("bridge.error", handle, { error: thrown(error) }));
  },
  async managerConnect({ handle }) {
    await held.get(handle).manager.connect();
  },
  managerDestroy({ handle }) {
    held.get(handle).manager?.destroy();
  },
  managerState,
  async routerInitialize({ handle }) {
    await held.get(handle).router.initialize();
  },
  async routerRetarget({ handle, request }) {
    const entry = held.get(handle);
    await (entry.retarget ?? entry.router.retarget.bind(entry.router))(request);
  },
  routerStatus({ handle }) {
    const status = held.get(handle).router.getStatus({ includeDiscovered: false });
    return {
      connected: status.connected === true,
      connectionState: status.connectionState,
      activePort: status.activePort,
      instanceId: status.activeInstance?.instanceId,
      projectName: status.activeInstance?.projectName,
      projectPath: status.activeInstance?.projectPath,
      selectionSource: status.selectionSource,
      warning: status.warnings?.[0],
      discoveredCount: status.discoveredCount,
    };
  },
  routerClient({ handle }) {
    return hasRequest(held.get(handle).router.getBridgeClient?.());
  },
  routerEditors({ handle }) {
    return held
      .get(handle)
      .router.listEditors()
      .map((editor) => ({ instanceId: editor.instanceId, projectPath: editor.projectPath, noPath: noPath(editor.projectPath) }));
  },
  routerDisconnect({ handle }) {
    held.get(handle).router.disconnect?.();
  },
  routerDestroy({ handle }) {
    held.get(handle).router.destroy();
  },

  async skillImport({ handle, entryPath, nonce, env }) {
    takeEnvironment(env);
    const url = pathToFileURL(entryPath);
    url.searchParams.set("nonce", String(nonce));
    const module = await import(url.href);
    const kind = Array.isArray(module["default"]) ? "default" : Array.isArray(module["tools"]) ? "tools" : null;
    const copies = [];
    held.set(handle, { copies });
    if (kind === null) return { kind };
    const tools = [];
    const seen = new Set();
    for (const tool of module[kind]) {
      let name;
      try {
        name = `${tool.name}`;
        // A second tool of a name is skipped before anything more of it is read.
        if (seen.has(name)) {
          tools.push({ name });
          continue;
        }
        seen.add(name);
        const { copy, failed } = skillCopy(tool, name);
        copies[tools.length] = copy;
        tools.push({
          name,
          description: data(copy.description),
          inputSchema: data(copy.inputSchema),
          metadata: declaredMetadata(copy.metadata),
          failed,
        });
      } catch (error) {
        tools.push({ name, error: thrown(error) });
        break;
      }
    }
    return { kind, tools };
  },
  async skillExecute(args, id) {
    const copy = held.get(args.handle).copies[args.index];
    takeEnvironment(args.env);
    try {
      const result = await copy.execute(args.input, contextFor(id, args));
      if (result === undefined || result === null) return { result };
      const isError = maybeBoolean(result.isError);
      return { result: { isError, content: data(result.content), metadata: data(result.metadata) } };
    } catch (error) {
      const out = { message: messageOf(error) };
      try {
        if (error instanceof Error) {
          out.name = String(error.name);
          if (error.code !== undefined) out.code = String(error.code);
        }
      } catch {
        // A name or code that cannot be read is left out.
      }
      return { thrown: out };
    }
  },

  async sttImportTransformers() {
    const { factory, env } = await loadTransformers();
    return { hasEnv: Boolean(env), hasPipeline: Boolean(factory) };
  },
  async sttCacheDir({ cacheDir }) {
    await setCacheDir(cacheDir);
  },
  async sttPipeline(args) {
    await pipelineOf(args);
  },
  async sttRun({ kind, bytes, ...args }) {
    const { pipeline } = await pipelineOf(args);
    const result = await pipeline(samplesIn(kind, bytes));
    const text = result?.text;
    if (text === null || text === undefined) return {};
    return { text: typeof text.trim === "function" ? text.trim() : 0 };
  },
  async sttImportWavefile() {
    return Boolean((await loadWavefile()).ctor);
  },
  async sttWaveOpen({ handle, bytes }) {
    const { ctor: WaveFileCtor } = await loadWavefile();
    waves.set(handle, new WaveFileCtor(Buffer.from(bytes, "base64")));
  },
  sttWaveStep({ handle, method, argument }) {
    waves.get(handle)[method](argument);
  },
  sttWaveSamples({ handle }) {
    const raw = waves.get(handle).getSamples();
    if (Array.isArray(raw)) return { channels: raw.slice(0, 2).map((channel) => (channel ? samplesOut(channel) : null)) };
    return raw ? { samples: samplesOut(raw) } : {};
  },
  async pluginImport({ handle, entryPath, nonce }) {
    const url = pathToFileURL(entryPath);
    url.searchParams.set("strada_plugin_nonce", String(nonce));
    const module = await import(url.href);
    const tools = Array.isArray(module["default"]) ? module["default"] : Array.isArray(module["tools"]) ? module["tools"] : null;
    held.set(handle, { tools, copies: [] });
    if (tools === null) return { tools: null };
    const checked = [];
    for (const tool of tools) {
      try {
        const complete = !(!tool.name || !tool.description || !tool.inputSchema || typeof tool.execute !== "function");
        checked.push({ complete, name: complete ? String(tool.name) : "" });
      } catch (error) {
        checked.push({ error: thrown(error) });
        break;
      }
    }
    return { tools: checked };
  },
  pluginNamespace({ handle, index, name }) {
    const entry = held.get(handle);
    const tool = entry.tools[index];
    let metadata;
    let failed;
    try {
      metadata = tool.metadata ? tool.metadata : typeof tool.getMetadata === "function" ? tool.getMetadata() : undefined;
    } catch (error) {
      failed = thrown(error);
    }
    const copy = {
      ...tool,
      name,
      execute: tool.execute.bind(tool),
      isPlugin: true,
      ...(metadata ? { metadata } : {}),
    };
    entry.copies[index] = copy;
    return { description: copy.description, inputSchema: copy.inputSchema, metadata: copy.metadata, failed };
  },
  async pluginExecute(args, id) {
    const copy = held.get(args.handle).copies[args.index];
    return await copy.execute(args.input, contextFor(id, args));
  },
};

function answer(id, value) {
  try {
    send({ reply: id, ok: value });
  } catch (error) {
    send({ reply: id, error: thrown(error) });
  }
}

function handle(message) {
  const { id, op, args } = message;
  if (id === undefined) {
    if (op === "abort") aborts.get(args.call)?.abort(reasonOf(args.reason));
    if (op === "release") held.delete(args.handle);
    if (op === "waveRelease") waves.delete(args.handle);
    if (op === "brainAnswer") {
      const { resolve, reject } = awaited.get(args.call);
      awaited.delete(args.call);
      const { message, ...members } = args.error ?? {};
      if (args.error) reject(Object.assign(new Error(message), members));
      else resolve(args.ok);
    }
    return;
  }
  const failed = (error) => {
    aborts.delete(id);
    send({ reply: id, error: thrown(error) });
  };
  try {
    let value;
    during = id;
    try {
      value = operations[op](args, id);
    } finally {
      during = undefined;
    }
    if (value instanceof Promise) {
      value.then((settled) => {
        aborts.delete(id);
        answer(id, settled);
      }, failed);
    } else {
      answer(id, value);
    }
  } catch (error) {
    failed(error);
  }
}

let received = Buffer.alloc(0);
pipe.on("data", (chunk) => {
  received = Buffer.concat([received, chunk]);
  while (received.length >= 4) {
    const length = received.readUInt32BE(0);
    if (received.length < 4 + length) break;
    const message = JSON.parse(received.toString("utf8", 4, 4 + length));
    received = received.subarray(4 + length);
    handle(message);
  }
});
// The parent is gone: nothing here has a reason to live on.
pipe.on("end", () => process.exit(0));
pipe.on("error", () => process.exit(1));
