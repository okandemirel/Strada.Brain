/**
 * The label a leased run's bridge answer carries, spelled out. The writer and
 * the trackers share one constant, so a test that only goes from one to the
 * other holds whatever the constant says, missing included.
 */

import { describe, expect, it } from "vitest";
import { expandExecutedToolCalls } from "./executed-tools.js";

const LABEL = "[Answered by the Unity Editor on another copy of the project (/work/harbor)]";
const ANSWER = '{"status":"passed","compile":"ok"}';

describe("a verifier's answer about another copy of the project", () => {
  const calls = (content: string) =>
    expandExecutedToolCalls("unity_compile_wait", {}, { toolCallId: "t", content });

  it("is not counted as a call that verified this run's tree", () => {
    expect(calls(`${LABEL}\n${ANSWER}`)).toEqual([]);
  });

  it("is counted when it carries no such label", () => {
    expect(calls(ANSWER)).toHaveLength(1);
  });
});
