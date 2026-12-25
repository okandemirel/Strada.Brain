import { act, scenario, trace, world } from "../shared.js";

const aware = (name) => ({
  setBridgeClient(client) {
    if (world.awareThrows) throw new Error(world.awareThrows);
    trace("client", name, client === null ? null : typeof client);
  },
});

export function bootstrap(options) {
  trace("bootstrap", options.config);
  if (scenario.bootstrapThrows) throw new Error(scenario.bootstrapThrows);
  if (scenario.bootstrapResult !== undefined) return scenario.bootstrapResult ?? undefined;
  const tools = (scenario.tools ?? []).map(({ steps, returns, sync, aware: isAware, ...tool }) => ({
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
