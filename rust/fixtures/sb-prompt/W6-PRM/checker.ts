// Records the checker's cases: other kinds of input than `record.ts` draws, for the same replay.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-prompt/W6-PRM/checker.ts \
//        rust/fixtures/sb-prompt/W6-PRM/checker.json
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import * as sk from "../../../../src/agents/context/strada-knowledge.js";
import * as tu from "../../../../src/agents/orchestrator-text-utils.js";
import { SoulLoader } from "../../../../src/agents/soul/soul-loader.js";
import { suggestTool, unknownToolMessage } from "../../../../src/agents/unknown-tool-hint.js";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

Date.now = () => 1_900_000_000_000;
const next = random(Number(process.env.SB_SEED ?? 41));
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const out = recorder("sb-prompt/W6-PRM");
const realWrite = process.stdout.write.bind(process.stdout);
(process.stdout as any).write = (chunk: any) => (String(chunk).startsWith("sb-replay:") ? realWrite(chunk) : true);
createLogger("debug", join(tmpdir(), "record.log"));
const plain = (value: unknown): any => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
const seen: unknown[] = [];
const log = getLogger() as any;
for (const level of ["error", "warn", "info", "debug"]) {
  log[level] = (message: string, meta?: unknown) => (seen.push([level, message, plain(meta)]), log);
}

// ── text: directives in other cases, forms and spaces, and cut anywhere ──────

const DIRECTIVES = [
  "adım ŞU Işık olsun", "benim adım as Çiğdem ve", "bana İpek diye hitap et", "ismin ŞU OLSUN: Kuş", "kendine şu Sis de", "I'm K-9 but",
  "senin kişiliğin olacak: sıcak ama kısa", "strada'nın rolü'nü be a sceptic", "personality’si should be blunt", "bundan sonra an old sailor act like it",
  "yanıtların şöyle olmalı - tek satır", "following format: k=v", "cevapları kısa yaz", "ayrıntılı açıkla", "samimi üslup", "YALIN TON", "sadece: 'evet' söyle",
  "answer only - ok”", "autonom moda geçin", "onay istemeden çalış, sonra ilerle", "artık otonom olarak devam edin", "bu görev için, tam yetkiyle çalışın…",
  "turn the autonomous mode on right now", "require approval", "onay sor", "geri dön minimal persona", "casual profil’e geçelim", "revert back to the casual",
  "ULTRATHINK kapat", "deeper thinking", "her zaman tablo ver! hep", "Şimdi değil", "müsün çok güzel", "naïve œuvre çà", "¡hola Ñu!", "日本語です hello there", "한국어 日本 x",
];
const ODD = [
  "\u00a0", "\u2028", "\ufeff", "\u180e", "\u0085", "\u200b", "İ", "ı", "ſ", "\u212a", "\u0307", "\u0306", "\u0327", "\u{1d49c}", "\u{10400}", "\ud83d\ude00", "\ud83d",
  "\ude00", "٣", "ǅ", "ς", "ẞ", "ﬁ", "\r", "\v", "\0", "_", "é", "\u30a0", "\u3400", "\u9fb0", "\u9ff0", "\ud7b0", "…", "-",
];
const FORMS: ((t: string) => string)[] = [
  (t) => t, (t) => t.toUpperCase(), (t) => t.toLocaleUpperCase("tr"), (t) => t.normalize("NFD"),
  (t) => t.replace(/s/g, "ſ").replace(/k/g, "\u212a"), (t) => t.replace(/ /g, () => pick(ODD.slice(0, 6))),
];
const mutated = (t: string): string => {
  let r = pick(FORMS)(t);
  for (let i = int(3); i > 0; i--) {
    const at = int(r.length + 1);
    r = next() < 0.7 ? r.slice(0, at) + pick(ODD) + r.slice(at) : r.slice(0, at) + r.slice(at + 1);
  }
  return r;
};
const PERSONAS = ["default", "casual", "Minimal", "\ufeffformal\u00a0", "ſ", "\u212a"];
const PREFERENCES = [{ 2: "b", z: 1, 1: "a", verbosity: null }, "\ud83d\ude00", null, {}];
for (let i = 0; i < 260; i++) {
  const prompt = Array.from({ length: 1 + int(2) }, () => mutated(pick(DIRECTIVES))).join(pick([". ", " ", "\n", ", "]));
  const latest = pick([null, { displayName: pick(["", " ", "Old"]), preferences: pick(PREFERENCES) }]);
  const hours = pick([null, -3, 0.1, 1e300]);
  const reply = mutated("<reasoning>\nx\n</reasoning>\n kept");
  out.case(`text ${i}`, "text", { prompt, latest: plain(latest), personas: PERSONAS, hours, reply }, () => {
    const format = tu.detectResponseFormatPreference(prompt);
    return plain({
      updates: tu.extractNaturalLanguageDirectiveUpdates({ latestProfile: latest as any, prompt, availablePersonas: PERSONAS, autonomousHours: hours ?? undefined }),
      literal: tu.extractExactResponseLiteral(prompt) ?? null,
      directive: tu.buildExactResponseDirective(prompt),
      visible: tu.applyVisibleResponseContract(prompt, reply),
      verbosity: tu.detectVerbosityPreference(prompt) ?? null,
      style: tu.detectCommunicationStylePreference(prompt) ?? null,
      format: { format: format.format ?? null, instruction: format.instruction ?? null },
      persona: tu.detectAssistantPersonaPreference(prompt) ?? null,
      personality: tu.detectAssistantPersonalityPreference(prompt) ?? null,
      active: tu.detectActivePersonaPreference(prompt, PERSONAS) ?? null,
      language: tu.detectLanguageFromText(prompt),
      tail: tu.trimDirectiveTail(prompt),
      pref: tu.sanitizePreferenceText(prompt),
      short: tu.sanitizePreferenceText(prompt, 7),
      display: tu.sanitizeDisplayName(prompt),
      focus: sk.focusFilesFromMessage(prompt),
    });
  });
}

const TOOLS = ["shell_exec", "file_read", "Grep_Search", "vault_search", "İnfo", "\u212aelvin_tool", ""];
for (let i = 0; i < 60; i++) {
  const name = mutated(pick(["BASH", "Read", "kelvin", "info", "search-vault", "exec\n", ""])).toWellFormed();
  const registered = Array.from({ length: int(6) }, () => pick(TOOLS));
  out.case(`unknown ${i}`, "unknown", { name, registered }, () => ({ suggestion: suggestTool(name, registered) ?? null, message: unknownToolMessage(name, registered) }));
}

// ── soul loader: what stands where a file or folder should ───────────────────

type Soul = { files?: [string, string][]; dirs?: string[]; links?: [string, string][]; rootLink?: boolean; options?: any; ops: [string, string, string?][] };
const CUSTOM = ".strada-memory/profiles";
const ALL: Soul["ops"] = [["save", "mine", "text"], ["profile", "mine"], ["custom", "mine"], ["profiles", ""], ["delete", "mine"], ["profile", "mine"], ["profiles", ""], ["content", "web"]];
const SOULS: Record<string, Soul> = {
  "a folder as soul.md": { dirs: ["soul.md"], ops: ALL },
  "a file as profiles": { files: [["profiles", "x"]], ops: [["profile", "casual"], ...ALL] },
  "a file as .strada-memory": { files: [[".strada-memory", "x"]], ops: ALL },
  "a file as the custom folder": { files: [[CUSTOM, "x"]], ops: ALL },
  "a folder as a custom profile": { dirs: [`${CUSTOM}/mine.md`], ops: ALL.slice(0, 4) },
  "the project behind a link": { rootLink: true, files: [["soul.md", "s"], ["web.md", "w"]], options: { channelOverrides: { web: "web.md" } }, ops: ALL },
  "a custom profile linked inside": { files: [["soul.md", "s"], ["kept.md", "k"]], links: [[`${CUSTOM}/mine.md`, "../../kept.md"]], ops: [["profile", "mine"], ...ALL] },
  "a custom profile linked outside": { links: [[`${CUSTOM}/mine.md`, "../../../outside.md"]], ops: ALL },
  "a custom profile linked nowhere": { links: [[`${CUSTOM}/mine.md`, "gone.md"]], ops: ALL },
  "a link to itself": { links: [["soul.md", "soul.md"], [`${CUSTOM}/mine.md`, "mine.md"]], ops: ALL },
  "the custom folder linked outside": { dirs: ["../elsewhere", ".strada-memory"], links: [[CUSTOM, "../../elsewhere"]], ops: ALL },
  "the custom folder linked nowhere": { dirs: [".strada-memory"], links: [[CUSTOM, "gone"]], ops: ALL },
  "a system profile of the same name": { files: [["profiles/mine.md", "system"]], ops: ALL },
  "odd names": { files: [["profiles/.md", "e"], ["profiles/a.md.md", "a"], ["profiles/default.md", "d"], ["profiles/b c.md", "b"]], ops: [["profiles", ""], ["profile", "b c"], ["profile", "a\n"], ["save", "ı", "x"], ["custom", "default"]] },
  "blank contents": { files: [["soul.md", " \ufeff\u2028"], ["web.md", "\u0085"], ["cli.md", "\n"]], options: { channelOverrides: { web: "web.md", cli: "cli.md" } }, ops: [["content", "web"], ["content", "cli"], ["content", ""]] },
  "an override named default": { files: [["soul.md", "s"], ["o.md", "o"]], options: { channelOverrides: { default: "o.md" } }, ops: [["content", "default"], ["overrides", ""]] },
  "a missing override named default": { files: [["soul.md", "s"]], options: { channelOverrides: { default: "gone.md" } }, ops: [["content", "default"]] },
  "file names that name the project": { files: [["soul.md", "s"]], options: { soulFile: ".", channelOverrides: { a: "", b: "./soul.md", c: "soul.md/", d: "x/./y..md", e: "é:", f: "\\x" } }, ops: [["content", "a"], ["content", "b"], ["content", "c"]] },
  "an empty soul file name": { files: [["soul.md", "s"]], options: { soulFile: "" }, ops: [["content", "a"]] },
  "a pair at the size limit": { files: [["soul.md", "x".repeat(10239) + "\ud83d\ude00"]], ops: [["content", ""], ["save", "mine", "y".repeat(10238) + "\ud83d\ude00"], ["save", "over", "y".repeat(10239) + "\ud83d\ude00"], ["save", "half", "a\ud83db"], ["profile", "half"]] },
};
for (const [name, soul] of Object.entries(SOULS)) {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "soul-")));
  const root = join(base, "project");
  mkdirSync(root);
  writeFileSync(join(base, "outside.md"), "outside");
  for (const dir of soul.dirs ?? []) mkdirSync(join(root, dir), { recursive: true });
  for (const [file, body] of soul.files ?? []) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), body);
  }
  for (const [link, to] of soul.links ?? []) {
    mkdirSync(dirname(join(root, link)), { recursive: true });
    symlinkSync(to, join(root, link));
  }
  if (soul.rootLink) symlinkSync("project", join(base, "linked"));
  const from = seen.length;
  const results: unknown[] = [];
  const loader = new SoulLoader(soul.rootLink ? join(base, "linked") : root, { ...soul.options, watchIntervalMs: 3_600_000 });
  await loader.initialize();
  for (const [op, arg, body] of soul.ops) {
    if (op === "content") results.push([loader.getContent(arg), loader.getContent()]);
    else if (op === "profile") results.push(await loader.getProfileContent(arg));
    else if (op === "save") results.push(await loader.saveProfile(arg, body!));
    else if (op === "delete") results.push(await loader.deleteProfile(arg));
    else if (op === "custom") results.push(loader.isCustomProfile(arg));
    else if (op === "profiles") results.push(loader.getProfiles());
    else results.push(loader.getChannelOverrides());
  }
  loader.shutdown();
  results.push([loader.getContent(), loader.getProfiles()]);
  const masked = JSON.parse(JSON.stringify({ results, logs: seen.slice(from) }).replaceAll(root, "<root>").replaceAll(base, "<base>"));
  out.case(`soul: ${name}`, "soul", plain({ files: [], links: [], options: {}, ...soul }), () => masked);
  rmSync(base, { recursive: true, force: true });
}

out.write();
