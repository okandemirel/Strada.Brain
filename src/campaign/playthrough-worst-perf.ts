import type { PlaythroughEvidence } from "./types.js";

/** The last round's verdict, with the timing of the WORST round across all of them (round 5 #3). */
export function withWorstPerf(last: PlaythroughEvidence, rounds: readonly PlaythroughEvidence[]): PlaythroughEvidence {
  const perfs = rounds.map((r) => r.perf).filter((p): p is NonNullable<PlaythroughEvidence["perf"]> => p !== undefined);
  if (perfs.length === 0 || last.perf === undefined) return last;
  const min = (values: number[]): number | undefined => (values.length === 0 ? undefined : Math.min(...values));
  const max = (values: number[]): number | undefined => (values.length === 0 ? undefined : Math.max(...values));
  const avgFps = min(perfs.map((p) => p.avgFps).filter((v): v is number => typeof v === "number"));
  const worstFrameMs = max(perfs.map((p) => p.worstFrameMs).filter((v): v is number => typeof v === "number"));
  const bootSeconds = max(perfs.map((p) => p.bootSeconds).filter((v): v is number => typeof v === "number"));
  // EVERY ROUND'S SESSIONS, each with its own clock: summing play time made
  // two 40 s rounds an 80 s session, and only the last round's sessions
  // reached the duration claims (round 6 #21). Play time is the longest
  // round's, never a sum.
  const byIndex = new Map<number, NonNullable<PlaythroughEvidence["sessions"]>[number]>();
  for (const round of rounds) for (const session of round.sessions ?? []) if (typeof session.index === "number") byIndex.set(session.index, session);
  const sessions = [...byIndex.values()].sort((a, b) => (a.index ?? 0) - (b.index ?? 0));
  return {
    ...last,
    ...(sessions.length > 0 ? { sessions } : {}),
    perf: {
      ...last.perf,
      playSeconds: Math.max(...perfs.map((p) => p.playSeconds)),
      playFrames: Math.max(...perfs.map((p) => p.playFrames)),
      ...(avgFps === undefined ? {} : { avgFps }),
      ...(worstFrameMs === undefined ? {} : { worstFrameMs }),
      ...(bootSeconds === undefined ? {} : { bootSeconds }),
    },
  };
}
