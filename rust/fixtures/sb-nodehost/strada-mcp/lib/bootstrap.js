import { act, scenario, trace, world } from "../shared.js";

const aware = (name) => ({
  setBridgeClient(client) {
    if (world.awareThrows) throw new Error(world.awareThrows);
    trace("client", name, client === null ? null : typeof client);
  },
});

// `batch_execute` as Strada.MCP has it: operations are looked up in its own tools, or through the
// resolver it is given.
const batch = (own) => {
  let resolver = { get: (name) => own().find((tool) => tool.name === name) };
  return {
    setToolResolver(given) {
      if (world.resolverThrows) throw new Error(world.resolverThrows);
      resolver = given;
    },
    async execute({ operations }, context) {
      const results = [];
      for (const { tool: name, input = {}, over, look } of operations) {
        const tool = resolver.get(name);
        if (!tool) results.push([name, "not found"]);
        else if (look) results.push([name, tool.name, tool.description, tool.inputSchema, tool.metadata, tool.isPlugin, tool === resolver.get(name)]);
        else {
          try {
            const { content, isError, metadata } = await tool.execute(input, over ? { ...context, ...over } : context);
            results.push([name, content, isError, metadata]);
          } catch (error) {
            results.push([name, "threw", error instanceof Error, error.name, error.message, error.code]);
          }
        }
      }
      return { content: JSON.stringify(results) };
    },
  };
};

export function bootstrap(options) {
  trace("bootstrap", options.config);
  if (scenario.bootstrapThrows) throw new Error(scenario.bootstrapThrows);
  if (scenario.bootstrapResult !== undefined) return scenario.bootstrapResult ?? undefined;
  const tools = (scenario.tools ?? []).map(({ steps, returns, sync, aware: isAware, batch: isBatch, ...tool }) => ({
    description: "d",
    inputSchema: { type: "object", properties: {} },
    ...tool,
    ...(isAware ? aware(tool.name) : {}),
    execute: sync
      ? () => returns
      : async (input, context) => {
          const { projectPath, sourceProjectPath, unityBridgeConnected, allowedPaths } = context;
          trace("execute", tool.name, input, { projectPath, sourceProjectPath, unityBridgeConnected, allowedPaths });
          await act(input.steps ?? steps);
          return returns === "undefined" ? undefined : (returns ?? { content: "ran" });
        },
    ...(isBatch ? batch(() => tools) : {}),
  }));
  return {
    tools,
    resources: [{}, aware("resource")],
    prompts: [{}],
    bridgeAwareTools: [...tools, null, { setBridgeClient: 1 }],
    bridgeAwareResources: [{}, aware("resource")],
    editorRouterAwareTools: [{ setEditorRouter: (router) => {
      trace("router of tool", router);
      if (world.routerAwareThrows) throw new Error(world.routerAwareThrows);
    } }, {}],
    toolContext: scenario.toolContext,
  };
}
