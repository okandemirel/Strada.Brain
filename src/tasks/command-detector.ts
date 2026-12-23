/**
 * Command Detector
 *
 * Deterministic command detection without LLM.
 * Supports prefix commands (/status, /cancel, etc.) and
 * bilingual keyword fallback (Turkish + English).
 */

import type { TaskCommand, ClassificationResult } from "./types.js";

// ─── Prefix Commands ─────────────────────────────────────────────────────────────

const PREFIX_COMMANDS: Record<string, TaskCommand> = {
  "/status": "status",
  "/cancel": "cancel",
  "/tasks": "tasks",
  "/detail": "detail",
  "/help": "help",
  "/pause": "pause",
  "/resume": "resume",
  "/model": "model",
  "/iptal": "cancel",
  "/durum": "status",
  "/gorevler": "tasks",
  "/detay": "detail",
  "/yardim": "help",
  "/duraklat": "pause",
  "/devam": "resume",
  "/goal": "goal",
  "/hedef": "goal",
  "/autonomous": "autonomous",
  "/autonomy": "autonomous",
  "/otonom": "autonomous",
  "/otonomi": "autonomous",
  "/persona": "persona",
  "/kisilik": "persona",
  "/daemon": "daemon",
  "/arka-plan": "daemon",
  "/agent": "agent",
  "/ajan": "agent",
  "/routing": "routing",
  "/yonlendirme": "routing",
  "/token": "token",
  "/budget": "token",
  "/butce": "token",
  "/bütçe": "token",
  "/retry": "retry",
  "/dene": "retry",
  "/continue": "continue",
  "/surdur": "continue",
  "/sürdür": "continue",
  "/vault": "vault",
  "/campaign": "campaign",
  "/kampanya": "campaign",
  "/build": "campaign",
  "/insa": "campaign",
  "/inşa": "campaign",
  "/measure": "measure",
  "/olc": "measure",
  "/ölç": "measure",
  "/guardian": "guardian",
  "/bekci": "guardian",
  "/bekçi": "guardian",
  "/run": "run",
  "/calistir": "run",
  "/çalıştır": "run",
};

// ─── Keyword Patterns (bilingual TR/EN) ──────────────────────────────────────────

const POLITE = "right\\s+now|now|please|pls|lütfen|hemen|şimdi";

/**
 * What a stop may add without meaning something else: words pointing back at the
 * task, and thanks. A closed set, because any other noun makes it a request.
 */
const ABOUT_THE_TASK = [
  "bunu", "[şs]unu", "onu", "(?:(?:[şs]u|bu|o)\\s+)?(?:g[öo]revi|i[şs]i)",
  "it", "this(?:\\s+task)?", "that(?:\\s+task)?", "the(?:\\s+current)?\\s+task",
  "thanks", "thank\\s+you", "te[şs]ekkürler", "art[ıi]k", "for\\s+now", "[şs]imdilik",
].join("|");

/**
 * A phrase that stops or restarts work is the command only when it is the whole
 * message (a task id and the words allowed after it aside). "iptal etme" and
 * "cancel items older than a week" begin the same way and mean something else.
 */
function action(phrase: string, extra = ""): RegExp {
  const words = `(?:[\\s,.!]+(?:${extra ? `${POLITE}|${extra}` : POLITE}))*`;
  return new RegExp(`^(?:${phrase})${words}(?:[\\s,.!]+(?<taskId>task_[\\w-]+)${words})?\\s*[.!]*$`, "iu");
}

// English "cancel"/"pause" alone is a word of too many requests: it needs what it stops.
const english = (verb: string): string =>
  `${verb}(?:\\s+(?:task|it))?(?=\\s+task_)|${verb}\\s+(?:task|it|this(?:\\s+task)?|that(?:\\s+task)?|the(?:\\s+current)?\\s+task)`;

const KEYWORD_PATTERNS: Array<{ pattern: RegExp; command: TaskCommand }> = [
  // Cancel
  { pattern: action("[iİ]ptal\\s+et", ABOUT_THE_TASK), command: "cancel" },
  { pattern: action(english("cancel"), ABOUT_THE_TASK), command: "cancel" },
  // Status
  { pattern: /^durumu?\s+ne/i, command: "status" },
  { pattern: /^(ne\s+)?durumdas?[ıi]?n?/i, command: "status" },
  { pattern: /^task\s+status/i, command: "status" },
  { pattern: /^what('s| is) the status/i, command: "status" },
  // Tasks list
  { pattern: /^görevleri?(mi?)?\s+(göster|listele)/i, command: "tasks" },
  { pattern: /^(show|list)\s+(my\s+)?tasks/i, command: "tasks" },
  // Pause
  { pattern: action("duraklat", ABOUT_THE_TASK), command: "pause" },
  { pattern: action(english("pause"), ABOUT_THE_TASK), command: "pause" },
  // Resume
  { pattern: action("devam\\s+et"), command: "resume" },
  { pattern: action("resume(?:\\s+(?:task|it))?(?=\\s+task_)|resume\\s+(?:task|it)"), command: "resume" },
];

// ─── Detector ────────────────────────────────────────────────────────────────────

export function detectCommand(text: string): ClassificationResult {
  const trimmed = text.trim();

  // 1. Check prefix commands
  const firstWord = trimmed.split(/\s+/)[0]!.toLowerCase();
  const prefixCmd = PREFIX_COMMANDS[firstWord];
  if (prefixCmd) {
    const args = trimmed.split(/\s+/).slice(1);
    return { type: "command", command: prefixCmd, args };
  }

  // 2. Check keyword patterns
  for (const { pattern, command } of KEYWORD_PATTERNS) {
    const match = trimmed.match(pattern);
    if (match) {
      // An action pattern covers the whole message and captures its task id.
      const afterMatch = (match.groups?.["taskId"] ?? trimmed.slice(match[0].length)).trim();
      const args = afterMatch ? afterMatch.split(/\s+/) : [];
      return { type: "command", command, args };
    }
  }

  // 3. Default: treat as task request
  return { type: "task_request", prompt: trimmed };
}
