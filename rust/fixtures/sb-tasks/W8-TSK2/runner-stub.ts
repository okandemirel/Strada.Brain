// The runner seam of the original, answered by the scenario's scripted runner.
export * from "../../../../src/agent-core/runner/index.js";
export function selectAgentRunner(host: any, mode: string) {
  return host.__runner(mode);
}
