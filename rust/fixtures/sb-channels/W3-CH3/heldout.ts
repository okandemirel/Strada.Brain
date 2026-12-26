// Cases drawn after the port, from a seed: random texts for the pure functions, and random
// scenarios whose steps overlap.
import type { Case } from "./scenarios.js";

export function heldout(seed: number): Case[] {
  let state = seed >>> 0;
  const rnd = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const int = (n: number) => Math.floor(rnd() * n);
  const pick = <T>(items: T[]): T => items[int(items.length)]!;
  const some = <T>(items: T[], max: number) => Array.from({ length: int(max) + 1 }, () => pick(items));

  const pieces = ["a", "bb ", " ", "\n", "\n\n", "*", "**", "_", "__", "~~", "`", "```", "#", "## ", "- ", "> ", "[", "](", ")", "<", ">", "&", "!", "|", "$1", "$&", "😀", "é", "İ", "\u00a0", "\u2028", "\ufeff", "1.", ":", "@U1", "http://x.invalid"];
  const words = (max: number) => some(pieces, max).join("");

  const cases: Case[] = [];
  for (let i = 0; i < 120; i++) {
    cases.push([`h mrkdwn ${i}`, "mrkdwn", { text: words(30) }]);
    if (i % 4 === 0) {
      cases.push([`h escape ${i}`, "escape", { text: words(20) }]);
      cases.push([`h split ${i}`, "split", { text: words(60), max: int(20) + 1 }]);
      cases.push([`h confirmation ${i}`, "confirmation", { question: [pick(pieces), int(2500)], details: pick([null, "", words(8), [pick(pieces), int(2000)]]), prefix: "p", options: some([words(4) || "o", "x".repeat(int(90)), "😀".repeat(int(50))], 6) }]);
      cases.push([`h truncate ${i}`, "truncate", { text: [words(6) || "a", int(900)] }]);
      cases.push([`h parse ${i}`, "parse", { id: some(["C1", ":", "1", ".", "23", "a", "", "D"], 6).join("") }]);
      cases.push([`h port ${i}`, "port", { raw: some(["1", "6", "0", " ", ".", "e", "x", "-", "+", "_", "\n"], 6).join("") }]);
      cases.push([`h textInput ${i}`, "textInput", { id: words(3), label: [words(3) || "l", int(40)], placeholder: pick([null, "", [words(3) || "p", int(60)]]), multiline: rnd() < 0.5, required: rnd() < 0.5 }]);
      cases.push([`h modal ${i}`, "modal", { title: words(20), blocks: int(60), submit: pick([null, "", words(3)]), callback: words(3) }]);
    }
  }

  const users = ["U1", "U1", "U1", "U2", "U9", ""];
  const teams = ["T1", "T1", "T1", "T9", ""];
  const texts = () => pick(["hi", "boom", "boom x", "ask it", "<@UBOT> go", "", "  ", words(10)]);
  const chats = ["C123", "C123:1700000000.000100", "D9X"];
  const fails = () => pick([{ fail: "x" }, { fail: "429", statusCode: 429, retryAfter: int(3) }, { fail: "sdk", code: "slack_sdk_rate_limit_error" }]);
  const P = () => `confirm_0000000${int(4) + 1}0000`;
  const S = () => `stream_0000000${int(4) + 1}0000`;
  const step = (): unknown[] => {
    const user = pick(users);
    const team = pick(teams);
    switch (int(16)) {
      case 0: return ["message", { type: "message", user, team, channel: pick(["C123", "D9X"]), text: texts(), ts: "1700000100.000200", ...(rnd() < 0.3 ? { thread_ts: "1700000000.000100" } : {}), ...(rnd() < 0.1 ? { subtype: "file_share" } : {}) }];
      case 1: return ["action", { actions: [{ action_id: `${P()}_opt${int(3)}` }], channel: { id: pick(["C123", "D9X"]) }, user: { id: user, team_id: team }, message: { ts: "1700000000.000001" } }];
      case 2: return ["event", "reaction_added", { user, reaction: pick(["+1", "-1", "eyes"]), item: { channel: "C123", ts: pick(["1.1", "1.2"]) } }, { team_id: team }];
      case 3: return ["event", "reaction_removed", { user, reaction: pick(["+1", "-1"]), item: { ts: pick(["1.1", "1.2"]) } }];
      case 4: return ["command", pick(["/strada-help", "/strada-ask", "/strada-analyze", "/strada-generate", "/strada-autonomous", "/strada-model"]), { user_id: user, team_id: team, channel_id: "C123", text: pick(["", "q", "project", "system A B", "boom"]) }];
      case 5: return ["sendText", pick(chats), pick([texts(), ["long ", 9000]])];
      case 6: return ["sendMarkdown", pick(chats), words(12), ...(rnd() < 0.5 ? ["run"] : [])];
      case 7: return ["confirm", pick(chats), words(5), pick([null, ["a", "b", "c"]]), pick([null, "U1"])];
      case 8: return ["start", pick(chats)];
      case 9: return ["update", "C123", S(), words(8)];
      case 10: return ["finalize", "C123", S(), pick([words(8), "", ["para\n\n", 1200]])];
      case 11: return ["upload", pick(chats), "aGk=", "f.txt"];
      case 12: return ["typing", "C123"];
      case 13: return ["modal", "tr", { type: "modal" }];
      case 14: return ["advance", pick([50, 100, 500, 1000, 5000, 30000, 300000])];
      default: return rnd() < 0.3 ? [pick(["disconnect", "connect"])] : ["healthy"];
    }
  };
  for (let i = 0; i < 160; i++) {
    const plans: Record<string, unknown[]> = {};
    for (const name of ["chat.postMessage", "chat.update", "chat.postEphemeral", "auth.test", "files.uploadV2", "views.open", "say", "ack", "respond", "stop"])
      if (rnd() < 0.25) plans[name] = Array.from({ length: int(4) + 1 }, () => (rnd() < 0.5 ? null : fails()));
    const steps = [{ do: ["connect"] }, ...Array.from({ length: int(14) + 3 }, () => ({ do: step(), ...(rnd() < 0.55 ? { now: true } : {}) })), { do: ["advance", 60000] }];
    cases.push([`h channel ${i}`, "channel", JSON.parse(JSON.stringify({ config: { allowedWorkspaces: ["T1"], allowedUserIds: ["U1", "U2"] }, plans, steps }))]);
  }
  return cases;
}
