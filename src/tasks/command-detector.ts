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

/**
 * A phrase that stops or restarts work is the command only when it is the whole
 * message (a task id and "please" or "now" aside). "iptal etme" and "cancel items older
 * than a week" begin the same way and mean something else.
 */
function action(phrase: string): RegExp {
  return new RegExp(`^(?:${phrase})(?:\\s+(?<taskId>task_[\\w-]+))?(?:[\\s,]+(?:right\\s+now|now|please|pls|lütfen|hemen|şimdi))*\\s*[.!]*$`, "iu");
}

const KEYWORD_PATTERNS: Array<{ pattern: RegExp; command: TaskCommand }> = [
  // Cancel
  { pattern: action("[iİ]ptal\\s+et"), command: "cancel" },
  { pattern: action("cancel(?:\\s+(?:task|it))?(?=\\s+task_)|cancel\\s+(?:task|it)"), command: "cancel" },
  // Status
  { pattern: /^durumu?\s+ne/i, command: "status" },
  { pattern: /^(ne\s+)?durumdas?[ıi]?n?/i, command: "status" },
  { pattern: /^task\s+status/i, command: "status" },
  { pattern: /^what('s| is) the status/i, command: "status" },
  // Tasks list
  { pattern: /^görevleri?(mi?)?\s+(göster|listele)/i, command: "tasks" },
  { pattern: /^(show|list)\s+(my\s+)?tasks/i, command: "tasks" },
  // Pause
  { pattern: action("duraklat"), command: "pause" },
  { pattern: action("pause(?:\\s+(?:task|it))?(?=\\s+task_)|pause\\s+(?:task|it)"), command: "pause" },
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
