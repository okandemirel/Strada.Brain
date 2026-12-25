// A Strada.MCP that does what `scenario.json` says and writes down every call it gets, in order,
// to `trace`. The recording of the original and the replay against Rust both load it.
import { appendFileSync, readFileSync } from "node:fs";
import { EventEmitter } from "node:events";

const at = (name) => new URL(`./${name}`, import.meta.url);
export const scenario = JSON.parse(readFileSync(at("scenario.json"), "utf8"));
export const world = { connects: [], retargets: [], ...scenario.world };
export const trace = (...what) => appendFileSync(at("trace"), `${JSON.stringify(what)}\n`);
export const live = {};
const later = (ms) => new Promise((done) => setTimeout(done, ms));

const clients = {
  capabilities: () => ({ request() {}, getCapabilities: async () => (trace("getCapabilities"), answer()) }),
  ensure: () => ({ request() {}, ensureCapabilities: async (force) => (trace("ensureCapabilities", force ?? null), answer()) }),
  request: () => ({ request: async (method, params) => (trace("request", method, params), answer()) }),
  bare: () => ({}),
  none: () => null,
};
function answer() {
  if (world.capabilitiesError) throw new Error(world.capabilitiesError);
  return world.capabilities;
}
const client = () => clients[world.client ?? "capabilities"]();

export class Manager extends EventEmitter {
  isConnected = false;
  client = null;
  say(state) {
    this.isConnected = String(state).toLowerCase() === "connected";
    this.client = this.isConnected ? client() : null;
    this.emit("stateChange", state);
  }
  async connect() {
    const { states = [], error, wait } = world.connects.shift() ?? { error: "no more" };
    trace("connect");
    for (const state of states) {
      if (wait !== undefined) await later(wait);
      this.say(state);
    }
    if (error) throw new Error(error);
  }
  destroy() {
    trace("manager destroy");
    if (world.destroyThrows) throw new Error(world.destroyThrows);
    this.say("disconnected");
  }
}

export class Router {
  constructor(options) {
    const { logger, toolContext, bridgeAwareTools, bridgeAwareResources, editorRouterAwareTools, ...rest } = options;
    trace("router", rest, toolContext, bridgeAwareTools.length, bridgeAwareResources.length, editorRouterAwareTools.length);
    if (world.routerThrows) throw new Error(world.routerThrows);
    logger.child("router").info("router built", { port: rest.preferredPort });
    this.toolContext = toolContext;
    if (!world.noRetarget) this.retarget = this.ownRetarget;
    if (!world.noList) this.listEditors = () => (trace("listEditors"), world.editors ?? []);
  }
  async initialize() {
    trace("initialize");
    if (world.initializeError) throw new Error(world.initializeError);
    if (world.afterInitialize) Object.assign(world, world.afterInitialize);
  }
  async ownRetarget(request) {
    trace("retarget", request);
    const { error, set } = world.retargets.shift() ?? {};
    Object.assign(world, set);
    if (error) throw new Error(error);
  }
  getStatus(options) {
    trace("getStatus", options, this.toolContext.unityBridgeConnected);
    if (world.statusThrows) throw new Error(world.statusThrows);
    return world.status ?? {};
  }
  getBridgeClient() {
    return client();
  }
  disconnect() {
    trace("disconnect");
    world.status = { connected: false, connectionState: "disconnected" };
  }
  destroy() {
    trace("router destroy");
    if (world.destroyThrows) throw new Error(world.destroyThrows);
  }
}

/** What a tool does when it is run. */
export async function act(steps = []) {
  for (const step of steps) {
    if (step.wait !== undefined) await later(step.wait);
    if (step.set) Object.assign(world, step.set);
    if (step.say) live.manager.say(step.say === "undefined" ? undefined : step.say[0]);
    if (step.error) live.manager.emit("error", new Error(step.error));
    if (step.router) await live.router[step.router]({ projectPath: "/asked" });
    if (step.throw) throw new Error(step.throw);
  }
}
