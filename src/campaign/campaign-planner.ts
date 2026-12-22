/**
 * Campaign Planner
 *
 * One LLM pass that turns a GDD into the milestone ladder — the ordered list
 * of self-contained sprint prompts the campaign will walk. This replaces
 * hand-authored per-sprint kick prompts, each written and started by hand once
 * the previous sprint had ended. The rules below are the distilled shape of
 * those prompts.
 */

import { createHash } from "node:crypto";
import { z } from "zod";
import { stripLeakedReasoning } from "../agents/leaked-reasoning.js";
import type { IAIProvider, ProviderCallOptions } from "../agents/providers/provider.interface.js";
import { getLoggerSafe } from "../utils/logger.js";
import { billedStreamOrChatText } from "../agents/providers/billed-call.js";
import { campaignBilling, PLANNING_BILLING } from "./campaign-billing.js";
import { milestoneLadderSchema, type MilestoneLadder, type PlannedLadder } from "./types.js";
import { measureGddScope, uncoveredSections, type GddScope } from "./gdd-scope.js";
import { ACCEPTANCE_DIR, DEFAULT_SCOPE_GATE_MODE, type ScopeGateMode } from "./scope-types.js";
import {
  decodeIdentities,
  decodeRequirement,
  identifyRequirements,
  measuredContent,
  requirementText,
  stemWord,
  type RequirementIdentity,
} from "./requirement-identity.js";

/**
 * GDD windowing. The old 10k-head + 6k-tail window elided the MIDDLE of a
 * large GDD — which is where the element schedules, level structure, and
 * system tables actually live (a test GDD kept its whole element table well
 * inside the elided middle). A ladder planned from a document whose schedule
 * was cut out cannot cover the game. Now: documents up to
 * FULL_CHARS go through whole; larger ones keep a big head and tail plus a
 * structural outline of the middle (every heading and table row), so nothing
 * the GDD schedules is invisible to the planner.
 */
const GDD_FULL_CHARS = 150_000;
const GDD_HEAD_CHARS = 50_000;
const GDD_TAIL_CHARS = 30_000;
const GDD_OUTLINE_CHARS = 20_000;

/**
 * The planner's instructions, sized by the GDD's measured scope (see gdd-scope.ts).
 * `gddSaved` is false for a design no file in the project holds: its sprints
 * cannot point at the document, so they carry what they need of it.
 * `scopeGate` is the campaign's CAMPAIGN_SCOPE_GATE mode: while the gate runs,
 * a sprint's verification bar includes the system's checks of its GDD rows.
 */
export function plannerSystem(scope: GddScope, gddSaved = true, scopeGate: ScopeGateMode = DEFAULT_SCOPE_GATE_MODE): string {
  const asks: string[] = [];
  if (scope.asks.ui) asks.push("UI/screen flow (every screen the GDD names, wired from the first screen into play and on to the result)");
  if (scope.asks.audio) asks.push("audio (music and SFX bound to AudioSources in the shipped scenes)");
  if (scope.asks.onboarding) asks.push("onboarding/tutorial (FTUE)");
  if (scope.asks.save) asks.push("save/persistence");
  if (scope.asks.settings) asks.push("settings/options");
  if (scope.asks.performance) asks.push("performance targets (the GDD's fps/boot numbers, measured in the built player)");
  if (scope.asks.build) asks.push("the platform build (a runnable artifact for the GDD's platform)");
  const counted =
    `Measured scope of this GDD: ${scope.headings.length} sections, ${scope.elements} scheduled elements` +
    (scope.levels !== undefined ? `, ${scope.levels} levels` : "") +
    `, ${scope.screens} named screens.`;
  // ONE INSTRUCTION ABOUT THE DOCUMENT. A text-only design was told here to
  // "reference the GDD by its path" while the user line said it has none
  // (review campaign-artifacts P3): a sprint pointed at no file sends its
  // agent to whatever design document the repo holds.
  const gddRule = gddSaved
    ? "Reference the GDD by its project-relative path (given below) rather than restating it."
    : "This GDD is NOT saved in the project, so no agent can open it: restate in the prompt, in the GDD's own words and numbers, everything the milestone needs from it (elements, rules, values, screens, art direction), and never send an agent to look for a GDD file — one found in the repo is another document.";
  const promptWords = gddSaved ? "150-600 words" : "150-1000 words, the restated GDD content included";
  // With the gate off there are no such checks, so the bar must not name them.
  const acceptanceBar =
    scopeGate === "off"
      ? ""
      : `the campaign's acceptance checks for this milestone's GDD rows pass (${ACCEPTANCE_DIR}, system-owned), `;
  return `You are a campaign planner for an autonomous game-development system.

You receive a game design document (GDD) for a Unity project built with the Strada.Core framework, and you produce the MILESTONE LADDER: the ordered list of sprints that builds the whole game, start to finish.

${counted}

Rules:
- ${scope.minMilestones} to ${scope.maxMilestones} milestones (sized from the scope above), ordered strictly by dependency: foundations first (project scaffolding, core simulation), then mechanics/elements in the GDD's own groupings, then the content it schedules (levels, chapters, zones, waves — whatever the document calls them), then the non-code areas the GDD asks for, then integration.
- Every milestone returns "coveredSections": the GDD section headings it covers, spelled EXACTLY as the document's headings — the union over the ladder must cover every section of the document that describes work; a section you leave out is reported as unplanned.
- Every milestone returns "deliverables": the concrete things it leaves behind (scenes, prefabs, systems, screens, clips, data).
- The whole shipping list is planned unless the GDD explicitly excludes an item — then it goes in "excluded" with the GDD's own reason. This GDD asks for: ${asks.length > 0 ? asks.join("; ") : "no non-code areas beyond the core game (verify against the document)"}.
- Each milestone's "prompt" is the COMPLETE kick prompt an agent will execute without you in the room. It must name: its scope (the GDD sections/elements it covers), the architecture pattern to follow (the project's existing module pattern — reference it by name once foundations exist), the verification bar (headless compile green, the relevant PlayMode tests green and UNFILTERED, ${acceptanceBar}a captured frame proving something renders), commit discipline (commit per logical unit), and what to produce at the end of the sprint.
- The FINAL milestone is always integration + delivery: full PlayMode suite green with no filter, the assembled scene actually running the game, and a DELIVERY REPORT summarizing what was built against the GDD.
- The FINAL milestone also owns BUILD HYGIENE: the FIRST enabled scene in Build Settings must be the entry scene a person opens to play the game, and every scene enabled after it must be one the game itself loads (menu, levels, results) — a game that spans several scenes keeps them. Every verification/scaffolding scene the campaign created (InitTestScene*, and any scene made only to check, demo or exercise one part on its own) must be DISABLED in Build Settings — not deleted: the write-back carries only deletions of files the system itself wrote — and its report must name the entry scene and list what it disabled.
- Every element the GDD schedules (its own word for them, whatever that is) must end its milestone with a real, BOUND visual: source it with unity_my_assets (local cache) or unity_my_assets_cloud (the account's full purchased library) first, generate it when nothing fits — unity_generate_sprite for what the GDD calls 2D, unity_generate_mesh for what it calls 3D — both use the machine's installed open-weights model automatically and SAY when they fell back to a procedural placeholder; a placeholder is not the element's visual, unity_prerender_frames to turn a 3D prefab into 2D angle frames in the project's own style when the GDD wants 2D rendered from 3D — and bind it into the element's prefab. Code for an element without its visual is a milestone that is not done.
- Never plan a milestone whose output is a question for the user, and never re-plan what the GDD already specifies — the design document is the complete instruction.
- A sprint prompt must be self-contained: it cannot assume a previous sprint's conversation is remembered, only that its commits landed in the repo. ${gddRule}
- Keep each prompt focused: ${promptWords}. Cover the milestone, don't narrate the whole GDD.

Respond ONLY with JSON:
{"milestones": [{"title": "Sprint A — ...", "prompt": "...", "coveredSections": ["<heading>", ...], "deliverables": ["<thing>", ...]}, ...], "excluded": ["<item>: <the GDD's reason>", ...]}`;
}

/**
 * MAP-REDUCE for a document too large to plan from whole (2026-09-10).
 * windowGdd kept a head, a tail and an outline of the middle — a 300k GDD's
 * middle sections (element schedules, level ladders, art direction) reached
 * the planner as heading lines. Now every section is briefed by the model
 * on its own (its elements, rules, screens, numbers, assets — the section's
 * own names and figures), and the planner plans from the briefs, so nothing
 * the document schedules is invisible. A section whose brief fails is
 * represented by its structural outline and counted, never dropped.
 */
export const GDD_BRIEF_CHUNK_CHARS = 40_000;
export const GDD_BRIEF_MAX_CHUNKS = 16;

const BRIEF_SYSTEM = `You brief a planner on ONE section of a game design document.
List everything the section specifies that would need building or measuring: scheduled elements (with where each is first introduced), mechanics and rules, screens and UI flow, systems, content counts (levels, worlds, waves), numbers (frame rate, timings, budgets, sizes), assets (art, audio, VFX, animation), platform and build requirements, save/progression rules.
Keep the section's own names and numbers exactly as written. Omit marketing, KPIs and aspiration.
At most 350 words, plain text, first line = the section heading.`;

/** Any capital opens a numbered section line, as in gdd-scope: "28.4 Çay Molası" and "31. Über uns" are headings. */
const SECTION_LINE_RE = /^\s{0,3}(?:#{1,3}\s+\S|\d{1,2}(?:\.\d{1,2}){0,2}\.?\s+\p{Lu}[^\n]{2,70}$)/u;
/** "Bomb: 3x3 blast…" or "Énergie: …": a short definition line, whatever capital opens it. */
const DEFINITION_LINE_RE = /^\s*\p{Lu}[^:\n]{2,60}:\s+\S/u;

/** The document cut at its headings into chunks of at most `chunkChars`, tiny sections merged, oversize ones split at paragraphs. */
export function splitGddSections(gddText: string, chunkChars: number = GDD_BRIEF_CHUNK_CHARS, maxChunks: number = GDD_BRIEF_MAX_CHUNKS): Array<{ heading: string; text: string }> {
  const lines = gddText.split(/\r?\n/);
  const sections: Array<{ heading: string; text: string }> = [];
  let heading = "(start of document)";
  let buffer: string[] = [];
  const flush = (): void => {
    const text = buffer.join("\n").trim();
    if (text.length > 0) sections.push({ heading, text });
    buffer = [];
  };
  for (const line of lines) {
    if (SECTION_LINE_RE.test(line)) {
      flush();
      heading = line.replace(/^\s{0,3}#{1,3}\s+/, "").trim();
    }
    buffer.push(line);
  }
  flush();
  // Oversize sections split at paragraph boundaries.
  const sized: Array<{ heading: string; text: string }> = [];
  for (const sec of sections) {
    if (sec.text.length <= chunkChars) { sized.push(sec); continue; }
    // A paragraph longer than a chunk (a converted document with no blank
    // lines) is cut at whitespace so the bound holds.
    const paragraphs = sec.text.split(/\n\s*\n/).flatMap((para) => {
      const pieces: string[] = [];
      let rest = para;
      while (rest.length > chunkChars) {
        const cut = Math.max(rest.lastIndexOf("\n", chunkChars), rest.lastIndexOf(" ", chunkChars), Math.floor(chunkChars / 2));
        pieces.push(rest.slice(0, cut));
        rest = rest.slice(cut).trimStart();
      }
      pieces.push(rest);
      return pieces;
    });
    let part: string[] = []; let partLen = 0; let index = 1;
    for (const para of paragraphs) {
      if (partLen + para.length > chunkChars && part.length > 0) {
        sized.push({ heading: `${sec.heading} (part ${index++})`, text: part.join("\n\n") });
        part = []; partLen = 0;
      }
      part.push(para); partLen += para.length + 2;
    }
    if (part.length > 0) sized.push({ heading: index > 1 ? `${sec.heading} (part ${index})` : sec.heading, text: part.join("\n\n") });
  }
  // Tiny neighbours merged, and the whole list held to maxChunks by merging.
  const merged: Array<{ heading: string; text: string }> = [];
  for (const sec of sized) {
    const last = merged[merged.length - 1];
    if (last && last.text.length + sec.text.length + 2 <= chunkChars && (last.text.length < chunkChars / 4 || sec.text.length < chunkChars / 4)) {
      last.text = `${last.text}\n\n${sec.text}`;
      last.heading = `${last.heading} + ${sec.heading}`;
    } else merged.push({ ...sec });
  }
  while (merged.length > maxChunks) {
    // Merge the smallest adjacent pair.
    let best = 0;
    for (let i = 0; i + 1 < merged.length; i++) {
      if (merged[i]!.text.length + merged[i + 1]!.text.length < merged[best]!.text.length + merged[best + 1]!.text.length) best = i;
    }
    merged[best] = { heading: `${merged[best]!.heading} + ${merged[best + 1]!.heading}`, text: `${merged[best]!.text}\n\n${merged[best + 1]!.text}` };
    merged.splice(best + 1, 1);
  }
  return merged;
}

/** The section's headings, tables, lists and short definition lines — what stands in for a brief that could not be made. */
function structuralOutline(text: string, cap = 4_000): string {
  return text
    .split("\n")
    .filter((line) => /^\s*(#{1,6}\s|\||[-*•]\s|\d{1,3}[.)]\s)/.test(line) || (DEFINITION_LINE_RE.test(line) && line.length <= 160))
    .join("\n")
    .slice(0, cap);
}

export function windowGdd(gddText: string, fullThreshold: number = GDD_FULL_CHARS): string {
  if (gddText.length <= fullThreshold) return gddText;
  // The slices SCALE with the threshold. Audited 2026-09-02: fullThreshold
  // gated only the early return while head/tail/outline were fixed module
  // constants, so past 400k the audit's "far larger window" was byte-for-byte
  // the planner's window — the one blind spot the audit exists to catch.
  const scale = Math.max(1, fullThreshold / GDD_FULL_CHARS);
  const headChars = Math.round(GDD_HEAD_CHARS * scale);
  const tailChars = Math.round(GDD_TAIL_CHARS * scale);
  const outlineChars = Math.round(GDD_OUTLINE_CHARS * scale);
  const head = gddText.slice(0, headChars);
  const tail = gddText.slice(-tailChars);
  const middle = gddText.slice(headChars, -tailChars);
  // Structural skeleton of the elided middle. The old filter kept ONLY ATX
  // headings and pipe rows — a .docx/.pdf-converted GDD (the dominant intake
  // path) has neither, so a 150k+ converted document lost its entire middle
  // (element schedules, level ladders, art direction) under a marker claiming
  // the outline was present. Structure now includes list items, numbered
  // schedules and short definition lines; when even that matches almost
  // nothing, fall back to sampling the middle so SOMETHING of it survives.
  const structural = middle
    .split("\n")
    .filter((line) =>
      /^\s*(#{1,6}\s|\||[-*•]\s|\d{1,3}[.)]\s)/.test(line) ||
      (DEFINITION_LINE_RE.test(line) && line.length <= 160),
    )
    .join("\n");
  let outline = structural.slice(0, outlineChars);
  let markerNote = "its structural outline (headings, tables, lists, schedules) follows";
  if (structural.length > outlineChars) {
    // Say so: a marker claiming the outline "follows" while it was cut at
    // the budget hid the loss from the model reading it.
    markerNote += ` (outline truncated to ${outlineChars} of ${structural.length} chars)`;
  }
  if (structural.length < middle.length * 0.02) {
    // Structure-less middle (converted document): take evenly-spaced samples
    // instead of pretending an outline exists.
    const sampleCount = 10;
    const sampleLen = Math.floor(outlineChars / sampleCount);
    const stride = Math.floor(middle.length / sampleCount);
    outline = Array.from({ length: sampleCount }, (_, i) =>
      middle.slice(i * stride, i * stride + sampleLen),
    ).join("\n[...]\n");
    markerNote = "the document has no markdown structure; evenly-spaced samples of the middle follow";
  }
  getLoggerSafe().warn("GDD windowed for planning — middle content reduced", {
    totalChars: gddText.length,
    middleChars: middle.length,
    outlineChars: outline.length,
    structural: structural.length >= middle.length * 0.02,
  });
  return [
    head,
    `\n[... middle elided (${middle.length} chars); ${markerNote} ...]\n`,
    outline,
    `\n[... end of middle extract ...]\n`,
    tail,
  ].join("\n");
}

/**
 * The coverage audit must NOT share the planner's blind spot: it runs once,
 * so it can afford a far larger window — windowing loss the planner suffered
 * is exactly what the audit exists to catch.
 */
export const GDD_AUDIT_FULL_CHARS = 400_000;

/** How many requirements one resolver call judges. */
export const COVERAGE_ASK_WINDOW = 30;

export class CampaignPlanner {
  constructor(
    private readonly provider: IAIProvider | undefined,
    /** STREAMING_ENABLED: false = plan with chat(), never chatStream(). Default true. */
    private readonly options: { readonly streamingEnabled?: boolean } = {},
  ) {}

  /** Every planning call goes through here, so STREAMING_ENABLED governs them all. */
  private ask(
    provider: IAIProvider,
    systemPrompt: string,
    userMessage: string,
    options?: ProviderCallOptions,
  ): ReturnType<typeof billedStreamOrChatText> {
    return billedStreamOrChatText(provider, campaignBilling(PLANNING_BILLING), systemPrompt, userMessage, options, { streaming: this.options.streamingEnabled });
  }

  /**
   * Build the milestone ladder for a campaign. Throws on provider outage or
   * on structurally invalid output (caller fails the campaign with the cause
   * — a campaign that cannot plan must not silently degrade into one giant
   * sprint, which is exactly the failure mode the ladder exists to prevent).
   */
  async planMilestones(
    gddText: string,
    gddPath: string | undefined,
    styleNote?: string,
    opts: { readonly scopeGate?: ScopeGateMode } = {},
  ): Promise<PlannedLadder> {
    if (!this.provider) {
      throw new Error("campaign planning requires an LLM provider");
    }
    const scope = measureGddScope(gddText);
    const system = plannerSystem(scope, gddPath !== undefined, opts.scopeGate);
    const planning = await this.gddForPlanning(gddText);

    // NO FILE, NO PATH: a supplied design that could not be saved into the
    // project has none, and naming a default sent sprints to a file that
    // was absent or held another document (audit campaign#1).
    const pathLine = gddPath !== undefined
      ? `GDD project-relative path: ${gddPath}`
      : "GDD project-relative path: none — this design is not saved in the project, so each sprint prompt must restate what it needs from it";
    const userMessage =
      `${pathLine}\n\n` +
      (styleNote ? `Derived style profile (stored at style.json — generators read it): ${styleNote}\n\n` : "") +
      (planning.briefed
        ? `<gdd-briefs sections="${planning.sections}" original-chars="${gddText.length}">\n${planning.text}\n</gdd-briefs>\n\n`
        : `<gdd>\n${planning.text}\n</gdd>\n\n`) +
      `Produce the milestone ladder for this game.`;

    // One transient failure (provider blink, malformed reply) used to fail
    // the whole campaign terminally at its very first step. One retry.
    let lastError: unknown;
    for (let round = 0; round < 2; round++) {
      try {
        // A RETRY THAT CHANGES NOTHING CHANGES NOTHING. The second round sent
        // the identical message, so a model that answered in prose answered in
        // prose again and the campaign failed at its first step (measured live
        // 2026-09-12 00:42). The second ask names what was wrong with the
        // first reply.
        const ask = round === 0
          ? userMessage
          : `${userMessage}\n\nYour previous reply could not be used: ${
              lastError instanceof Error ? lastError.message : String(lastError)
            }. Do NOT think out loud and do NOT restate the GDD: the FIRST character of your reply must be "{" and the last must be "}". No prose, no explanation, no markdown fence, no <reasoning> block.`;
        let ladder = await this.planOnce(system, ask);
        let uncovered = uncoveredSections(scope.headings, ladder.milestones.flatMap((m) => m.coveredSections));
        if (uncovered.length > 0) {
          // Once: name the sections nobody claimed and ask for a ladder that
          // does. What is still unclaimed after that is recorded, never hidden.
          getLoggerSafe().info("Campaign plan leaves GDD sections unclaimed — asking once more", { uncovered: uncovered.slice(0, 12) });
          try {
            const again = await this.planOnce(
              system,
              `${userMessage}\n\nYour previous ladder claimed no milestone for these GDD sections: ${uncovered.map((h) => `"${h}"`).join(", ")}. ` +
                "Return the ladder again with every one of them covered by some milestone's coveredSections (add or extend milestones), or listed in \"excluded\" with the GDD's own reason.",
            );
            const againUncovered = uncoveredSections(scope.headings, again.milestones.flatMap((m) => m.coveredSections));
            if (againUncovered.length <= uncovered.length) {
              ladder = again;
              uncovered = againUncovered;
            }
          } catch (err) {
            getLoggerSafe().warn("Second planning round failed — keeping the first ladder", { error: err instanceof Error ? err.message : String(err) });
          }
        }
        return { ...ladder, uncoveredSections: uncovered, totalSections: scope.headings.length, minMilestones: scope.minMilestones, maxMilestones: scope.maxMilestones };
      } catch (err) {
        lastError = err;
        getLoggerSafe().warn("Campaign planning round failed", {
          round: round + 1,
          error: err instanceof Error ? err.message : String(err),
        });
        // A second round into a fully-cooling chain is a guaranteed burn —
        // the caller parks the campaign with a self-revival appointment.
        const { allProvidersCoolingDownMs } = await import("../agents/providers/provider-outage.js");
        if (allProvidersCoolingDownMs() > 0) break;
      }
    }
    // TWO SHORT ANSWERS INSTEAD OF ONE LONG ONE. A whole ladder — every
    // milestone with its prompt — is a reply some models cannot finish:
    // measured live 2026-09-12, every attempt was spent enumerating the GDD's
    // headings and the campaign failed at its first step. Asking for the
    // titles alone, then each prompt on its own, is the same ladder in replies
    // any model can complete.
    try {
      const staged = await this.planInStages(system, userMessage, scope);
      const uncovered = uncoveredSections(scope.headings, staged.milestones.flatMap((m) => m.coveredSections));
      getLoggerSafe().warn("Campaign ladder planned in stages after the single-reply plan failed", {
        milestones: staged.milestones.length,
        cause: lastError instanceof Error ? lastError.message : String(lastError),
      });
      return { ...staged, uncoveredSections: uncovered, totalSections: scope.headings.length, minMilestones: scope.minMilestones, maxMilestones: scope.maxMilestones };
    } catch (err) {
      getLoggerSafe().warn("Staged planning failed too", { error: err instanceof Error ? err.message : String(err) });
    }
    throw lastError instanceof Error ? lastError : new Error(String(lastError));
  }

  /**
   * The ladder in two kinds of short reply: the titles and their sections
   * first, then one prompt per milestone. Every reply is small enough for a
   * model that would never finish the whole ladder in one answer.
   */
  private async planInStages(system: string, userMessage: string, scope: GddScope): Promise<MilestoneLadder> {
    if (!this.provider) throw new Error("campaign planning requires an LLM provider");
    // THE HEADINGS, NOT THE DOCUMENT. Sending the whole GDD and asking to
    // "cover every section" invited the model to enumerate every heading
    // inside its reasoning and never answer (measured live 2026-09-12 01:10).
    // They are already measured; grouping a given list is a small answer.
    const headingList = scope.headings.map((h, i) => `${i + 1}. ${h}`).join("\n");
    const titlesAsk =
      `These are the section headings of the game's design document, in order:\n${headingList}\n\n` +
      `Group them into between ${scope.minMilestones} and ${scope.maxMilestones} build milestones, in order, ` +
      `each covering consecutive headings. Reply with this JSON and NOTHING else — no prose, no <reasoning>, no fence:\n` +
      `{"milestones":[{"title":"…","coveredSections":["…"]}]}`;
    let titles = this.readStagedTitles(
      (await this.ask(this.provider, system, titlesAsk, { maxTokens: CampaignPlanner.STAGE_OUTPUT_TOKENS })).text ?? "",
    );
    if (titles.length < 2) {
      // THE DOCUMENT'S OWN SHAPE. A ladder does not need a model to exist: the
      // GDD's top-level sections are milestones, and a model that cannot
      // group a list can still write one sprint instruction at a time.
      titles = groupHeadingsIntoMilestones(scope);
      getLoggerSafe().warn("Staged planning grouped the GDD's headings itself — the model returned no titles", {
        milestones: titles.length,
      });
    }
    if (titles.length < 2) throw new Error("staged planning: no milestone titles");

    const milestones: MilestoneLadder["milestones"] = [];
    for (const [index, item] of titles.entries()) {
      const promptAsk =
        `${userMessage}\n\nThis is step two, milestone ${index + 1} of ${titles.length}: "${item.title}"` +
        `${item.coveredSections.length > 0 ? ` covering ${item.coveredSections.map((h) => `"${h}"`).join(", ")}` : ""}.\n` +
        `Write the sprint instruction for THIS milestone only: what to build, in this project, with what proof. ` +
        `End it by demanding a CAPTURED FRAME of what was built, so the visual gate can run. ` +
        `Reply with the instruction text itself — no JSON, no title, no preamble.`;
      const reply = await this.ask(this.provider, system, promptAsk, { maxTokens: CampaignPlanner.STAGE_OUTPUT_TOKENS });
      // ROOM FOR THE DEMAND. Truncating to the cap, appending the capture
      // requirement and truncating again produced an 8 000-character prompt
      // with the requirement cut off — the gate unarmed and nobody the wiser
      // (Codex 2026-09-12 P#15).
      const prompt = stripLeakedReasoning(reply.text ?? "").text.trim()
        .slice(0, CampaignPlanner.PROMPT_CAP - CampaignPlanner.CAPTURE_DEMAND.length - 2);
      // A milestone with no instruction is not a milestone; the schema's own
      // floor (40 characters) is the measure.
      if (prompt.length < 40) continue;
      // AN INSTRUCTION IS PROSE. A model that answers step two with the
      // ladder-shaped JSON again produced a "sprint instruction" that was
      // literally {"milestones":[…]} — with the capture demand appended to it
      // (Codex 2026-09-12 P#9).
      if (looksLikeJsonEcho(prompt)) {
        getLoggerSafe().warn("Staged planning got JSON where a sprint instruction belongs — milestone dropped", {
          milestone: item.title.slice(0, 80),
        });
        continue;
      }
      // THE VISUAL GATE IS ARMED BY THE SPRINT'S OWN INSTRUCTION, and a model
      // writing one instruction at a time forgets to ask for the frame: a live
      // ladder left sprints ungated (measured 2026-09-12 02:56). Asked for
      // above, and added here when it is still missing — so
      // the sprint genuinely demands the frame rather than the gate arming on
      // boilerplate nobody asked for (the 2026-09-04 audit).
      // …and the demand must be a demand for VISUAL PROOF, not the substring
      // "captur": "implement input capture" armed nothing and asked for
      // nothing (P#15).
      const gated = VISUAL_PROOF_RE.test(prompt)
        ? prompt
        : `${prompt.replace(/\s+$/, "")}${CampaignPlanner.CAPTURE_DEMAND}`;
      milestones.push({ title: item.title, prompt: gated, coveredSections: item.coveredSections, deliverables: [] });
    }
    const validated = milestoneLadderSchema.safeParse({ milestones, excluded: [] });
    if (!validated.success) {
      throw new Error(`staged planning produced no usable ladder (${z.prettifyError(validated.error).slice(0, 200)})`);
    }
    return validated.data;
  }

  /** Titles + sections out of a step-one reply, however it was wrapped. */
  private readStagedTitles(text: string): Array<{ title: string; coveredSections: string[] }> {
    for (const candidate of balancedJsonObjects(stripLeakedReasoning(text).text).reverse()) {
      try {
        const parsed = JSON.parse(candidate) as { milestones?: Array<{ title?: unknown; coveredSections?: unknown }> };
        const rows = Array.isArray(parsed.milestones) ? parsed.milestones : [];
        const titles = rows
          .map((r) => ({
            title: typeof r.title === "string" ? r.title.trim().slice(0, 200) : "",
            coveredSections: Array.isArray(r.coveredSections)
              ? r.coveredSections.filter((h): h is string => typeof h === "string" && h.length > 0).slice(0, 40)
              : [],
          }))
          .filter((r) => r.title.length > 0)
          .slice(0, 24);
        if (titles.length >= 2) return titles;
      } catch {
        continue;
      }
    }
    return [];
  }

  /**
   * The text the planner plans from: the document itself up to GDD_FULL_CHARS,
   * otherwise one model brief per section (see splitGddSections). Failed briefs
   * fall back to the section's structural outline and are counted.
   */
  async gddForPlanning(gddText: string): Promise<{ text: string; briefed: boolean; sections: number; failed: number }> {
    if (gddText.length <= GDD_FULL_CHARS || !this.provider) {
      return { text: gddText.length <= GDD_FULL_CHARS ? gddText : windowGdd(gddText), briefed: false, sections: 0, failed: 0 };
    }
    const chunks = splitGddSections(gddText);
    const briefs: string[] = [];
    let failed = 0;
    for (const chunk of chunks) {
      try {
        const response = await this.ask(this.provider, BRIEF_SYSTEM, `<section heading="${chunk.heading.replace(/"/g, "'")}">\n${chunk.text}\n</section>`);
        const brief = stripLeakedReasoning(response.text ?? "").text.trim();
        if (brief.length === 0) throw new Error("empty brief");
        briefs.push(brief.slice(0, 6_000));
      } catch (err) {
        failed++;
        getLoggerSafe().warn("GDD section brief failed — using its structural outline", {
          heading: chunk.heading.slice(0, 80),
          error: err instanceof Error ? err.message : String(err),
        });
        briefs.push(`${chunk.heading}\n[brief could not be made — structural outline follows]\n${structuralOutline(chunk.text)}`);
      }
    }
    getLoggerSafe().info("GDD briefed section by section for planning", { chars: gddText.length, sections: chunks.length, failed });
    const text =
      `[This GDD is ${gddText.length} characters — beyond the whole-document window — so it was briefed section by section: ` +
      `${chunks.length} sections${failed > 0 ? `, ${failed} represented by outline only (brief failed)` : ""}. Every section is below.]\n\n` +
      briefs.join("\n\n---\n\n");
    return { text, briefed: true, sections: chunks.length, failed };
  }

  /** Output budget for a ladder reply (see planOnce). */
  private static readonly PLAN_OUTPUT_TOKENS = 8000;
  /** One stage of the staged plan: a short answer by construction. */
  private static readonly STAGE_OUTPUT_TOKENS = 2500;
  /** The schema's own ceiling for a sprint instruction. */
  private static readonly PROMPT_CAP = 8000;
  /** What arms the visual gate, appended when the model did not ask for it. */
  private static readonly CAPTURE_DEMAND =
    "\n\nFinish by CAPTURING A FRAME of what this sprint built (unity_capture_frame) and name the captured file in your report — a sprint that shows nothing is not done. " +
    // ONE LOCATION CONTRACT. The frame reader only counts what is under
    // Recordings/ — a picture in Assets/ is an art asset and must not stand in
    // for a frame of the running game — and a sprint told to write its frame
    // under docs/ left the visual gate with nothing to read (Codex 2026-09-12
    // R#9).
    "The frame must land under Recordings/ (that is where the delivery gate reads it from); a picture written anywhere else is not evidence this system can see.";

  private async planOnce(system: string, userMessage: string): Promise<MilestoneLadder> {
    if (!this.provider) {
      throw new Error("campaign planning requires an LLM provider");
    }
    // A LADDER IS A LONG ANSWER. A whole ladder of milestones, each with a
    // prompt and its covered sections, does not fit in a provider's default
    // reply budget — and a model that thinks out loud first never reaches the
    // JSON at all: measured live 2026-09-12 00:52, the whole reply was an
    // unterminated <reasoning> block listing the GDD's headings.
    const response = await this.ask(this.provider, system, userMessage, {
      maxTokens: CampaignPlanner.PLAN_OUTPUT_TOKENS,
    });
    const text = response.text ?? "";
    // EVERY balanced object, last first. Taking the first "{" in the reply
    // handed the parser whatever brace the model's prose happened to contain,
    // and the campaign failed at its first step with "returned no JSON
    // object" — measured live 2026-09-12 00:42 on a long GDD.
    const stripped = stripLeakedReasoning(text);
    const candidates = balancedJsonObjects(stripped.text);
    if (candidates.length === 0) {
      getLoggerSafe().warn("Campaign planner reply carried no JSON object", {
        reply: text.slice(0, 400),
        reasoningOnly: stripped.reasoningOnly,
      });
      throw new Error(
        stripped.reasoningOnly
          ? "campaign planner spent its whole reply thinking out loud and never reached the JSON"
          : "campaign planner returned no JSON object",
      );
    }
    let lastIssues: string | undefined;
    for (const candidate of [...candidates].reverse()) {
      let parsed: unknown;
      try {
        parsed = JSON.parse(candidate);
      } catch {
        continue;
      }
      const validated = milestoneLadderSchema.safeParse(parsed);
      if (validated.success) return validated.data;
      lastIssues = z.prettifyError(validated.error).slice(0, 300);
    }
    if (lastIssues !== undefined) {
      getLoggerSafe().warn("Campaign planner output failed validation", { issues: lastIssues });
      throw new Error("campaign planner output failed schema validation");
    }
    throw new Error("campaign planner returned malformed JSON");
  }

  /**
   * Post-ladder coverage audit: does the finished ladder actually cover what
   * the GDD schedules? "Done" used to mean nothing more than "the last
   * milestone's task completed" — the ladder itself was a one-shot guess from
   * a truncated document, and nothing ever compared it back to the design.
   * Returns the concrete GDD-scheduled items no milestone delivered (empty
   * when coverage holds). Throws on provider outage — the CALLER decides that
   * a failed audit must not wedge delivery.
   */
  async auditCoverage(
    gddText: string,
    milestones: ReadonlyArray<{
      title: string;
      status?: string;
      resultExcerpt?: string;
      testVerdict?: string;
      testVerdictUnfiltered?: boolean;
      commitNote?: string;
      structureFindings?: readonly string[];
      gddClaims?: readonly string[];
      coverageGap?: string;
      coverageClosed?: boolean;
      coverageClosedRevision?: string;
    }>,
    options?: CoverageIdentityOptions,
  ): Promise<string[]> {
    if (!this.provider) {
      throw new Error("coverage audit requires an LLM provider");
    }
    // THE EVIDENCE, NOT THE TITLE. The audit used to see a title and 300
    // characters of prose, so a milestone whose plan mentioned an item read as
    // coverage of it — "plausibly includes it" was the instruction (Codex
    // 2026-09-12 R#15). What each sprint MEASURED travels now: its status, the
    // suite it ran, what it committed, what the structural and numeric checks
    // said about the shipped tree.
    const ladderSummary = milestones
      .map((m, i) => `${i + 1}. ${m.title}${milestoneEvidence(m)}`)
      .join("\n");
    const userMessage =
      `<gdd>\n${windowGdd(gddText, GDD_AUDIT_FULL_CHARS)}\n</gdd>\n\n` +
      `<completed-ladder>\n${ladderSummary}\n</completed-ladder>\n\n` +
      `List the concrete items the GDD schedules (rules, entities, levels, screens, systems, assets) that the EVIDENCE above does not show implemented and shipped. Respond ONLY with JSON: {"missing": ["<item>: <one-line what is missing>", ...]} — an empty array when every scheduled item has evidence behind it.`;

    // RETRY THE SHAPE, not the judgement. One malformed reply used to skip
    // the GDD-coverage check for the whole delivery — measured live
    // 2026-09-03 08:33: "delivered WITHOUT a clean GDD-coverage check"
    // because a model wrapped its JSON in prose. The second ask restates the
    // contract; only then does the audit give up.
    let response = await this.ask(this.provider, COVERAGE_SYSTEM, userMessage);
    let jsonText = extractJsonObject(response.text ?? "");
    let parsedOnce: unknown;
    const tryParse = (text: string | null | undefined): unknown => {
      if (!text) return undefined;
      try {
        return JSON.parse(text);
      } catch {
        return undefined;
      }
    };
    parsedOnce = tryParse(jsonText);
    if (parsedOnce === undefined) {
      getLoggerSafe().warn("Coverage audit reply was not usable JSON — asking once more", {
        replyLength: response.text?.length ?? 0,
      });
      response = await this.ask(
        this.provider,
        COVERAGE_SYSTEM,
        `${userMessage}

Your previous reply was not valid JSON. Reply with the JSON object ALONE — no prose, no code fence: {"missing": [...]}.`,
      );
      jsonText = extractJsonObject(response.text ?? "");
      parsedOnce = tryParse(jsonText);
    }
    if (!jsonText) throw new Error("coverage audit returned no JSON object");
    let parsed: unknown;
    try {
      parsed = parsedOnce !== undefined ? parsedOnce : JSON.parse(jsonText);
    } catch {
      throw new Error("coverage audit returned malformed JSON");
    }
    const validated = coverageResultSchema.safeParse(parsed);
    if (validated.success) return identifyMissing(validated.data.missing, gddText, milestones, options);
    // FAIL-OPEN INVERSION GUARD: a GDD with 31+ uncovered items used to fail
    // the schema, which skipped the audit entirely — the WORSE the build, the
    // MORE likely delivery proceeded unchecked. Clamp instead of reject.
    const raw = (parsed as { missing?: unknown }).missing;
    if (Array.isArray(raw)) {
      const clamped = raw
        .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
        .slice(0, MAX_AUDIT_REQUIREMENTS)
        .map((x) => x.slice(0, 300));
      if (clamped.length > 0 || raw.length === 0) {
        getLoggerSafe().warn("Coverage audit output clamped to schema bounds", {
          rawCount: raw.length,
          kept: clamped.length,
        });
        return identifyMissing(clamped, gddText, milestones, options);
      }
    }
    throw new Error("coverage audit output failed schema validation");
  }

  /**
   * Of these named requirements, which the ladder's evidence now shows
   * delivered — and which it still does not.
   *
   * A repair sprint that spent its attempts left its requirement "failed" for
   * ever: nothing ever re-judged it, so delivery either stepped over known
   * missing work or could never be reached at all. Exhaustion stops the
   * repair; it does not decide whether the work is there (Codex 2026-09-12
   * U#Job2.7). Evidence decides, and the default is OPEN: a requirement with
   * no verdict, or a "delivered" with nothing to point at, stays missing.
   * Throws when it cannot run — the CALLER decides what an unrun audit means.
   */
  async resolveCoverageGaps(
    gddText: string,
    requirements: readonly string[],
    milestones: ReadonlyArray<{
      title: string;
      status?: string;
      resultExcerpt?: string;
      testVerdict?: string;
      testVerdictUnfiltered?: boolean;
      commitNote?: string;
      structureFindings?: readonly string[];
      gddClaims?: readonly string[];
      coverageGap?: string;
    }>,
    options?: CoverageResolutionOptions,
  ): Promise<{ closed: string[]; open: string[]; unasked: string[] }> {
    if (requirements.length === 0) return { closed: [], open: [], unasked: [] };
    if (!this.provider) {
      throw new Error("coverage resolution requires an LLM provider");
    }
    const asked = requirements.slice(0, COVERAGE_ASK_WINDOW);
    // THE TEXT, NOT THE ID TAIL. A persisted requirement may carry its
    // identity (plan 6.2, requirement-identity.ts); the id is machine
    // bookkeeping, so it is stripped before the requirement is shown to a
    // model and before its words are held against a measured line — an id
    // reaching `quoteIsAbout` would add its hex to the requirement's stems,
    // and reaching the prompt would ask the model to audit a fingerprint.
    const askedTexts = asked.map((r) => requirementText(r));
    const ladderSummary = milestones
      .map((m, i) => `${i + 1}. ${m.title}${milestoneEvidence(m)}`)
      .join("\n");
    const list = askedTexts.map((r, i) => `${i + 1}. ${r.slice(0, 300)}`).join("\n");
    const userMessage =
      `<gdd>\n${windowGdd(gddText, GDD_AUDIT_FULL_CHARS)}\n</gdd>\n\n` +
      `<completed-ladder>\n${ladderSummary}\n</completed-ladder>\n\n` +
      `<requirements>\n${list}\n</requirements>\n\n` +
      `For EACH numbered requirement, say whether the evidence above shows it implemented and shipped. ` +
      `Respond ONLY with JSON: {"verdicts": [{"id": <number>, "delivered": true|false, "evidence": "<the evidence line that shows it, when delivered>"}, ...]}. ` +
      `ONE verdict per id. When you answer delivered:true, copy VERBATIM — at least twelve characters — from one of the MEASURED lines of <completed-ladder>: ` +
      `the lines beginning "landed:", "shipped tree:", "document numbers:", or a "suite:" line marked (unfiltered). ` +
      `A "status:" line says how a sprint ended and nothing about this requirement; it closes nothing. ` +
      `A paraphrase, a milestone title, a worker's own "report:" sentence, a plan or a promise is not evidence and closes nothing, and a requirement you cannot judge is delivered:false.`;
    const response = await this.ask(this.provider, COVERAGE_SYSTEM, userMessage);
    let parsed: unknown;
    for (const candidate of balancedJsonObjects(response.text ?? "")) {
      try {
        const maybe = JSON.parse(candidate);
        if (maybe !== null && typeof maybe === "object" && "verdicts" in (maybe as object)) {
          parsed = maybe;
          break;
        }
      } catch {
        // the next candidate span
      }
    }
    const verdicts = coverageResolutionSchema.safeParse(parsed);
    if (!verdicts.success) {
      throw new Error("coverage resolution output failed schema validation");
    }
    // EVIDENCE THAT EXISTS, or the requirement stays open. A length check let
    // twelve characters of invented prose — "The feature is definitely done."
    // — close an absent feature, and a reply carrying both `delivered:false`
    // and `delivered:true` for the same id closed it on the positive one
    // (Codex 2026-09-12 V#2). The quote must be IN the record we sent, and a
    // requirement with more than one verdict is unjudged.
    // CASE IS PART OF THE QUOTE. Lowercasing it made "Added
    // Assets/Art/hero.png" a verbatim quote of "Added Assets/Art/Hero.png",
    // so a commit of one file closed a requirement about another (Codex
    // 2026-09-12 Z#4). Whitespace still is not identity.
    const flat = (text: string): string => text.replace(/\s+/g, " ").trim();
    // THE MEASURED LINES ONLY. The membership test searched the whole summary,
    // so a requirement's own TITLE ("Photo mode: absent") and a failed
    // sprint's prose ("the photo mode is NOT delivered") were both accepted
    // as the evidence that closed it (Codex 2026-09-12 W#3).
    // …AND ONLY THE LINES THAT SAY SOMETHING ABOUT CONTENT. A sprint's own
    // "status: failed" is fourteen characters of the record, so it was a
    // verbatim quote that closed ANY requirement — the failure of the work
    // read back as the evidence it was delivered (Codex 2026-09-12 AD#1). A
    // suite whose scope is unknown says nothing about a particular
    // requirement either. What can close one: what landed, what the shipped
    // tree holds, what the document's own numbers measured, and a suite that
    // ran unfiltered.
    const record = flat(quotableFactsOf(milestones).join("\n"));
    const verdictsById = new Map<number, Array<{ delivered: boolean; evidence?: string }>>();
    for (const v of verdicts.data.verdicts) {
      // An id nobody asked about is simply never consulted below.
      verdictsById.set(v.id, [...(verdictsById.get(v.id) ?? []), { delivered: v.delivered, evidence: v.evidence }]);
    }
    // …AND ABOUT THIS REQUIREMENT. A verbatim quote of a measured line is
    // necessary, not sufficient: an unfiltered all-green suite total is a
    // measured line and closed "Save progress across restarts", and a commit
    // note naming a hero sprite closed the shop (audit 06.5 / D10 / AK#14,
    // Codex plan review #7; plan 0-B.3). A blacklist of line kinds cannot
    // fix that — every kind has an unrelated positive instance — so the
    // quote is held to a TYPED, requirement-specific predicate: a suite
    // total closes only a requirement about the suite; a landed / shipped
    // tree / document-numbers line must name something the requirement
    // names. The quoted FACT (the whole measured line the quote came from)
    // is what is judged, so a note that lists several files closes each
    // requirement it names.
    const facts = quotableFactsOf(milestones).map(flat);
    const closedIds = new Set<number>();
    for (const [id, list] of verdictsById) {
      if (list.length !== 1) continue;
      const only = list[0]!;
      if (only.delivered !== true) continue;
      const quote = flat(only.evidence ?? "");
      if (quote.length < 12 || !record.includes(quote)) continue;
      const requirement = askedTexts[id - 1];
      if (requirement === undefined) continue;
      const fact = facts.find((f) => f.includes(quote));
      if (fact === undefined || !quoteIsAbout(requirement, fact)) continue;
      closedIds.add(id);
    }
    // INHERITED EVIDENCE, AND ONLY ON THE TREE IT WAS MEASURED ON. A
    // revision that reworded a requirement used to lose everything already
    // proven about it — the identity WAS the text — so proven work was
    // repaired again from zero. `carry:1` is set by reconcileRequirements only
    // when the new wording's content fingerprint is identical to that of a
    // predecessor the campaign had PROVEN: same stems, same numbers, same
    // negations, same order. A changed number, an added clause or a fresh
    // diagnosis is not cosmetic — it carries nothing and reopens the
    // requirement instead (plan 6.2).
    //
    // What is inherited is the model's QUOTE, never the closure itself: the
    // record must still hold a measured line about the requirement, read on
    // this tree, or it stays open. A flag that closed a requirement outright
    // would be a permanent closure of exactly the kind Codex 2026-09-12 V#4
    // was about — the implementation could be removed afterwards and nothing
    // would look again.
    //
    // AND THE RECORD IS HISTORY. That is the half this was missing: a
    // `landed:` line stays in the ladder's record for ever, so a requirement
    // proven at one revision, its implementation then REMOVED, and the wording
    // then cosmetically edited, was closed again by the very commit note that
    // had proved it — over the model's own `delivered:false` on the tree in
    // front of it (Codex 2026-09-18 round 13 #31). Carriage is therefore bound
    // to the revision the predecessor's closure was read on, and it applies
    // only while that is the revision being judged. Unbound carriage (no
    // revision recorded, or none supplied by the caller) closes nothing: a
    // topical note from the past cannot renew a closure.
    const revisionNow = options?.revision ?? "";
    asked.forEach((raw, i) => {
      if (closedIds.has(i + 1)) return;
      const identity = decodeRequirement(raw).identity;
      if (identity?.evidenceCarried !== true) return;
      const carriedAt = identity.carriedAtRevision ?? "";
      if (carriedAt === "" || revisionNow === "" || carriedAt !== revisionNow) {
        getLoggerSafe().info("Carried evidence was measured on another tree — the requirement is judged on this one", {
          id: identity.id,
          lineage: identity.lineage,
          carriedAt: carriedAt || "(no revision recorded)",
          revision: revisionNow || "(none supplied)",
        });
        return;
      }
      const fact = closingFact(askedTexts[i]!, facts);
      if (fact === undefined) return;
      closedIds.add(i + 1);
      getLoggerSafe().info("Requirement closed on a cosmetic rewording's inherited evidence", {
        id: identity.id,
        lineage: identity.lineage,
        supersedes: identity.supersedes?.join(",") ?? "",
        revision: revisionNow,
        fact: fact.slice(0, 160),
      });
    });
    const closed: string[] = [];
    const open: string[] = [];
    // The ENCODED requirement goes back, so the identity survives the round
    // trip through the campaign's persisted state.
    asked.forEach((req, i) => (closedIds.has(i + 1) ? closed : open).push(req));
    // ANYTHING PAST THE ASK IS UNASKED — not "open". Returned as open, the
    // caller stamped it as judged, so with 31 requirements and no revision to
    // cache closures against the thirty-first was never asked: every pass
    // judged the same thirty (Codex 2026-09-12 AD#16, 2026-09-17 on
    // d49c420e). The caller asks the rest in further windows.
    return { closed, open, unasked: requirements.slice(asked.length) };
  }

  /**
   * One plain call for a caller outside the planner — the requirement rows'
   * add-only pass — through the same call path, so STREAMING_ENABLED governs
   * it too. The reply's text with leaked thinking removed; a planner with no
   * provider refuses rather than answering with nothing.
   */
  async complete(system: string, user: string): Promise<string> {
    if (!this.provider) throw new Error("campaign planner has no LLM provider");
    const response = await this.ask(this.provider, system, user);
    return stripLeakedReasoning(response.text ?? "").text;
  }
}

/** Words that say nothing about WHICH requirement a line is about. */
const REQUIREMENT_STOPWORDS = new Set([
  "that", "this", "with", "from", "into", "when", "then", "than", "were", "been", "have", "will", "must", "should",
  "after", "before", "their", "there", "which", "while", "about", "every", "each", "also", "only", "more", "some",
  "such", "them", "they", "what", "where", "your", "game", "player", "players", "absent", "missing", "implemented",
  "delivered", "required", "requirement", "milestone", "sprint", "shipped", "landed", "does", "make", "makes",
  "using", "used", "through", "without", "within", "between", "still", "never", "always", "system", "feature",
  "the", "and", "for", "are", "our", "its", "not", "but", "any", "can", "has", "had", "was", "who", "how", "all",
]);

/**
 * The stemmer and its irregular table live in requirement-identity.ts: the
 * evidence matcher below and a requirement's identity fingerprint must fold
 * words the SAME way, or a requirement could be "the same" for matching and
 * "different" for identity (plan 6.2).
 */

/** Action words that say nothing about WHICH feature: "Run offline" is not RunAnalytics.cs (round 7 #2). */
const GENERIC_ACTION_STEMS = new Set(["run", "set", "get", "use", "add", "mak", "show", "open", "clos", "start", "stop", "load", "play", "turn", "put", "tak", "giv", "mov", "work", "need", "allow", "support", "handl", "updat", "chang", "check", "appli", "enabl", "disabl", "creat", "build", "call", "keep", "hold", "read", "writ", "send", "receiv"]);
/**
 * Words that are about the SUITE, not about any feature (round 7 #3) — in the
 * languages a requirement can be written in: a Turkish "Tüm testler geçmeli"
 * could not be closed by a suite total at all (round 8 #15).
 */
const SUITE_STEMS = new Set([
  // Turkish, German, Spanish, French: "all/whole", "test(s)", "pass/green".
  "tüm", "bütün", "her", "testler", "testleri", "testlerin", "geçmeli", "geçiyor", "geçti", "yeşil", "takım",
  "alle", "ganze", "testfälle", "bestehen", "grün",
  "todas", "todos", "pruebas", "pasan", "verde",
  "tous", "toutes", "réussissent", "vert","test", "tests", "suite", "unit", "playmode", "editmode", "green", "pass", "passes", "passing", "run", "runs", "unfiltered", "whole", "full", "entire", "all", "complete", "coverage", "cover", "clean", "every", "ran", "play", "mode", "edit", "the", "and", "for", "are", "our", "its", "case", "cases"].map(stemWord));

/**
 * ROOTS, not a phrase list (Codex 2026-09-17 round 9 #34).
 *
 * The suite rule demanded that every remaining word be a LISTED word, so
 * `Tüm testler başarılı olmalı`, `Tous les tests doivent réussir` and
 * `Todas las pruebas deben pasar` — ordinary formulations in languages the
 * rule claims to support — could not be closed by a green suite at all. These
 * are the roots of the two word families that say nothing about WHICH feature:
 * how much of the suite ("all", "whole") and how it came out ("pass",
 * "green", "succeed"), with the modal that carries them ("must", "should").
 * A word outside both families is a feature word and still blocks the close.
 */
const SUITE_PREDICATE_ROOTS: readonly string[] = [
  // quantity: English, Turkish, German, Spanish, French, Italian, Portuguese
  "all", "alle", "whol", "entir", "everi", "every", "complet", "ganz", "tüm", "bütün",
  "tod", "tous", "tout", "tutt", "sämtlich",
  // outcome: pass / succeed / green / ok
  "pass", "pasa", "pasar", "passa", "geç", "başar", "besteh", "bestand", "erfolg",
  "réuss", "reuss", "succ", "green", "grün", "verd", "vert", "yeşil",
  // the modal that carries the outcome
  "must", "shall", "should", "olmalı", "olmasi", "olması", "doiv", "deb", "muss", "müss", "soll",
  // the suite subject itself, in its inflected forms
  "test", "suite", "prueb", "testfäll", "testler", "playmod", "editmod",
];

/**
 * How far past a root an INFLECTION may go.
 *
 * A bare prefix test let a feature name pass as a suite predicate: "password"
 * starts with "pass" and "allocation" with "all", so `Test passwords` and
 * `All allocation tests pass` were closed by an unrelated green suite total
 * (Codex 2026-09-17 round 10 #17). An inflection is short — "ler", "ılı", "en",
 * "ir", "s" — so three letters is the whole allowance, and it must be letters.
 */
const MAX_INFLECTION_LENGTH = 3;

/** A word that reports on the suite rather than naming a feature. */
function isSuitePredicateWord(stem: string): boolean {
  if (SUITE_STEMS.has(stem)) return true;
  return SUITE_PREDICATE_ROOTS.some((root) => {
    if (!stem.startsWith(root)) return false;
    const inflection = stem.slice(root.length);
    return inflection.length <= MAX_INFLECTION_LENGTH && /^\p{L}*$/u.test(inflection);
  });
}

/** The stems of a text's words: Unicode letters, camelCase split BEFORE case folding, paths and dots as separators. */
function stemsOf(text: string): string[] {
  return text
    .replace(/(\p{Ll})(\p{Lu})/gu, "$1 $2")
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter((w) => w.length >= 3)
    .map(stemWord)
    .filter((w) => w.length >= 3);
}

/**
 * The stems of a text with a boundary inserted after every digit, so a version
 * glued to the next word is its own piece: "WebGL2Bootstrap" → web, gl2,
 * bootstrap. Used ONLY by the version check in `quoteIsAbout` (round 15 #17) —
 * splitting digits globally would drop "10ms" and "3d" from every comparison.
 */
function versionParts(text: string): Set<string> {
  return new Set(stemsOf(text.replace(/(\p{N})(\p{L})/gu, "$1 $2")));
}

/**
 * The words a requirement is ABOUT: its distinctive stems (three letters or
 * more after stemming, not a stopword), with its verdict suffix dropped.
 */
export function requirementTokens(requirement: string): string[] {
  const text = requirement.replace(/:\s*(?:absent|missing|no milestone implemented it).*$/i, "");
  return [...new Set(stemsOf(text).filter((w) => !REQUIREMENT_STOPWORDS.has(w) && !REQUIREMENT_STOPWORDS.has(w + "e") && !REQUIREMENT_STOPWORDS.has(w + "s") && !GENERIC_ACTION_STEMS.has(w)))];
}

/**
 * Is this measured line evidence ABOUT this requirement — not merely a
 * measured line (plan 0-B.3)? A suite line closes only a requirement about
 * the suite AS A WHOLE ("the full test suite runs green"), never one that
 * merely mentions a test ("Test saving progress", round 6 #1); every other
 * kind must share a stem with the requirement, whole stem to whole stem.
 */
export function quoteIsAbout(requirement: string, fact: string): boolean {
  const line = fact.trim();
  if (line.startsWith("suite:")) {
    // A SUITE-ONLY requirement: once the suite words are removed nothing
    // distinctive remains. "All unit tests cover saving" keeps "saving", so
    // a suite total does not close it (round 7 #3).
    const stems = stemsOf(requirement.replace(/:\s*(?:absent|missing|no milestone implemented it).*$/i, ""))
      .filter((w) => !REQUIREMENT_STOPWORDS.has(w) && !REQUIREMENT_STOPWORDS.has(w + "e") && !REQUIREMENT_STOPWORDS.has(w + "s"));
    // The SUBJECT must be the suite itself, in whatever language the
    // requirement names it (round 8 #15).
    const suiteWords = new Set(
      ["test", "tests", "suite", "playmode", "editmode", "testler", "testleri", "testlerin", "testfälle", "pruebas"].map(stemWord),
    );
    const mentionsSuite = stems.some((w) => suiteWords.has(w) || w.startsWith("test") || w.startsWith("prueb") || w.startsWith("suite"));
    return mentionsSuite && stems.every(isSuitePredicateWord);
  }
  const tokens = requirementTokens(requirement);
  if (tokens.length === 0) return false;
  const factStems = new Set(stemsOf(measuredContent(line)));
  // A VERSIONED NAME IS NOT ITS FRAGMENT. camelCase is split so that
  // `SaveSystem` meets `Save System`, which also hands this predicate the bare
  // prefix "web" out of "WebGL2" — and a commit naming WebGL1 then shared a stem
  // with a requirement about WebGL2 and closed it (Codex 2026-09-18 round 15
  // #17, the evidence half of the same family the content fingerprint had).
  // So when the requirement itself names a version, a tier or an index — a stem
  // carrying a digit — the evidence must name THAT one, not a sibling. A
  // requirement with no such stem is judged exactly as before, and the cost when
  // the evidence writes the version some other way ("WebGL 2.0") is a repair
  // round, never a missing feature.
  // The comparison is between VERSION-BEARING PIECES, on both sides, because the
  // evidence glues the next word on: "WebGL2Bootstrap.cs" has no lowercase →
  // uppercase boundary after the digit, so the ordinary stemmer reads it as one
  // word. `versionParts` splits digit → letter for this check ALONE, so the
  // whole-stem rule that keeps "saver" out of "save" (round 6 #1) is untouched.
  const required = new Set([...tokens].flatMap((t) => [...versionParts(t)]).filter((t) => /\d/u.test(t)));
  if (required.size > 0) {
    const named = versionParts(measuredContent(line));
    if (![...required].some((t) => named.has(t))) return false;
  }
  return tokens.some((t) => factStems.has(t));
}

/**
 * Does this line name any CONTENT — a path, a file, a type — as against a
 * count of files and a hash? A line that names none cannot be evidence that a
 * particular requirement was delivered (Codex 2026-09-13 AJ).
 */
export function namesContent(line: string): boolean {
  // A path segment ("Assets/Scripts/Journal.cs"), a file with an extension
  // ("Journal.cs"), or a dotted type name ("Game.Modules.Journal").
  return /[A-Za-z0-9_\-]+\/[A-Za-z0-9_\-.]+|\b[A-Za-z0-9_\-]+\.(?:cs|unity|asset|prefab|png|json|md|shader|mat|asmdef|cginc|hlsl|wav|mp3|ogg|ts)\b|\b[A-Z][A-Za-z0-9_]*(?:\.[A-Z][A-Za-z0-9_]*)+\b/.test(line);
}

/**
 * WHAT A MILESTONE MEASURED, for an auditing model to read: its status, the
 * suite it ran, what it committed, what the structural and numeric checks said
 * about the shipped tree — never its title or its plan (Codex 2026-09-12 R#15).
 */
function milestoneFacts(m: {
  status?: string; testVerdict?: string; testVerdictUnfiltered?: boolean; commitNote?: string;
  structureFindings?: readonly string[]; gddClaims?: readonly string[];
}): string[] {
  const facts: string[] = [];
  if (m.status) facts.push(`status: ${m.status}`);
  if (m.testVerdict) facts.push(`suite: ${m.testVerdict.slice(0, 160)}${m.testVerdictUnfiltered === true ? " (unfiltered)" : " (FILTERED or unknown scope)"}`);
  if (m.commitNote) facts.push(`landed: ${m.commitNote.slice(0, 400)}`);
  for (const line of (m.structureFindings ?? []).slice(0, 3)) facts.push(`shipped tree: ${line.slice(0, 160)}`);
  for (const line of (m.gddClaims ?? []).slice(0, 3)) facts.push(`document numbers: ${line.slice(0, 160)}`);
  return facts;
}

/**
 * The system's OWN negative measurements, as it writes them.
 *
 * A measured line that says a thing is NOT there is about that thing — it
 * names it, which is exactly what the typed predicate asks for — so an
 * element-schedule finding listing the elements with NO trace in code closed
 * the requirement of an element it listed, "0 world renderers in the shipped
 * scenes" closed the renderer requirement, and a frame-rate finding marked
 * NOT MET closed the frame-rate requirement. The finding read back as the
 * evidence against itself, the same shape as Codex 2026-09-12 AD#1 ("status: failed" closing anything), and the
 * requirement–evidence eval measures it: 7 of the 25 unproven rows were closed
 * this way — a 28% false-closed rate, 0% with this filter
 * (scripts/eval/requirement-evidence-eval.mjs).
 *
 * These are phrases THIS SYSTEM writes into its own measured lines, not a
 * general negation sniffer: a worker's commit note saying "do not spawn twice"
 * must still close what it implements, and a file called NotMetGate.cs is not
 * a negative measurement.
 */
const NEGATIVE_MEASUREMENT_RES: readonly RegExp[] = [
  /\bnot\s+met\b/i, // GDD <kind> ≥ N: NOT MET — …
  /\bnot\s+measured\b/i, // "NOT MEASURED: …", "NOT measured: …" (claims and structure)
  /\bno\s+trace\s+in\s+code\b/i, // GDD element schedule: … have NO trace in code: …
  /\b0\s+of\s+\d/, // … 0 of 9 scheduled element(s) …
  /\b0\s+(?:\S+\s+){1,3}in\s+the\s+shipped\s+scenes\b/i, // 0 world renderers in the shipped scenes
  /\brefusal\s+stands\b/i, // REFUSAL STANDS at delivery: …
  /\bnone\s+of\s+its\s+rows\s+could\s+be\s+read\b/i, // the schedule table was unreadable
  /\bstopped\s+part-way\b/i, // the reader stopped part-way through the table
  /\bcannot\s+be\s+run\b/i, // the built artifact cannot be run on this machine
  /\bnever\s+(?:played|reached|published|ran)\b/i, // never played to a verdict, never reached an outcome
];

/** Does this measured line report the ABSENCE of what it names? */
export function saysItIsNotThere(line: string): boolean {
  return NEGATIVE_MEASUREMENT_RES.some((re) => re.test(line));
}

/**
 * The facts a verdict may QUOTE to close a requirement — a subset of the
 * facts a milestone shows (Codex 2026-09-12 AD#1).
 */
function quotableFacts(m: {
  status?: string; testVerdict?: string; testVerdictUnfiltered?: boolean; commitNote?: string;
  structureFindings?: readonly string[]; gddClaims?: readonly string[];
}): string[] {
  return milestoneFacts(m).filter((fact) => {
    if (fact.startsWith("status: ")) return false;
    if (fact.startsWith("suite: ")) return fact.includes("(unfiltered)");
    // A MEASUREMENT OF ABSENCE IS NOT EVIDENCE OF PRESENCE. Still shown to the
    // auditing model — it is disclosure, and the most useful line in the
    // record — but it cannot be the quote that closes a requirement.
    if (saysItIsNotThere(fact)) return false;
    // A COMMIT NOTE THAT NAMES NO CONTENT CLOSES NOTHING. "Committed 1
    // file(s) as abcdef" is a measured line about a commit and says nothing
    // about WHICH requirement it implements, so quoting it closed any of them
    // (Codex 2026-09-13 AJ, the requirement trace). The line is still shown
    // to the auditing model — it is disclosure — but it cannot be the
    // evidence that closes a requirement.
    if (fact.startsWith("landed: ")) return namesContent(fact);
    return true;
  });
}

/**
 * How the audit stamps the requirements it names with their identities
 * (plan 6.2). OFF by default: the identity rides in the requirement STRING, and
 * every reader that renders a requirement for a person or a worker must go
 * through `requirementText` first, so the caller opts in once it does.
 */
export interface CoverageIdentityOptions {
  /** Stamp each named requirement with a stable id + its GDD revision. */
  readonly identity?: boolean;
  /** The approved document's sha256 (plan 1.9's `gddSha256`); defaults to a hash of the text audited. */
  readonly gddSha256?: string;
  /** That document's revision number (plan 1.9's `gddRevision`). */
  readonly gddRevision?: number;
  /**
   * THE PROJECT REVISION this audit is reading. A closure is only as good as
   * the tree it was read on, and the campaign's `coverageClosed` flag alone
   * does not say which tree that was: without this, a closure recorded before
   * the implementation was removed still handed its evidence to a cosmetically
   * reworded successor (Codex 2026-09-18 round 13 #31). Absent = nothing binds
   * a closure, so nothing carries evidence.
   */
  readonly treeRevision?: string;
}

/** What the closure resolver needs beyond the requirements themselves. */
export interface CoverageResolutionOptions {
  /**
   * The project revision the requirements are being judged against — the same
   * revision a closure would be stamped with. Carried evidence (plan 6.2) is
   * honoured only when it was measured on exactly this tree; absent, carriage
   * closes nothing (round 13 #31).
   */
  readonly revision?: string;
}

/**
 * Give the audit's list its identities, reconciled against what the campaign
 * already holds.
 *
 * The previous identities are read out of the milestones the campaign passes
 * in — a coverage sprint's `coverageGap` IS the persisted requirement — and
 * `coverageClosed` says which of them were proven, which is the only source
 * evidence is ever carried from.
 *
 * A CLOSURE IS PROOF ONLY ON ITS OWN TREE. `coverageClosed` is a flag;
 * `coverageClosedRevision` is what makes it a measurement. Reading the flag
 * alone let a closure recorded before the implementation was deleted hand its
 * evidence to the next wording of the requirement, which then closed on the
 * historical commit note (Codex 2026-09-18 round 13 #31). With no revision to
 * audit against, nothing is proven here and nothing carries.
 */
function identifyMissing(
  missing: readonly string[],
  gddText: string,
  milestones: ReadonlyArray<{ coverageGap?: string; coverageClosed?: boolean; coverageClosedRevision?: string }>,
  options?: CoverageIdentityOptions,
): string[] {
  if (options?.identity !== true) return [...missing];
  const previous: RequirementIdentity[] = decodeIdentities(
    milestones.map((m) => m.coverageGap).filter((g): g is string => typeof g === "string" && g.length > 0),
  );
  const treeRevision = options.treeRevision ?? "";
  const proven = new Set<string>();
  for (const m of milestones) {
    if (m.coverageClosed !== true || m.coverageGap === undefined) continue;
    if (treeRevision === "" || m.coverageClosedRevision !== treeRevision) continue;
    const identity = decodeRequirement(m.coverageGap).identity;
    if (identity !== undefined) proven.add(identity.id);
  }
  const sha256 = options.gddSha256 ?? createHash("sha256").update(gddText).digest("hex");
  const { encoded } = identifyRequirements({
    previous,
    texts: missing,
    gdd: { sha256, ...(options.gddRevision === undefined ? {} : { revision: options.gddRevision }) },
    proven,
    ...(treeRevision === "" ? {} : { provenAtRevision: treeRevision }),
  });
  return encoded;
}

/** One milestone's measured evidence, as the shape both the resolver and the eval need. */
export interface EvidenceBearingMilestone {
  status?: string;
  testVerdict?: string;
  testVerdictUnfiltered?: boolean;
  commitNote?: string;
  structureFindings?: readonly string[];
  gddClaims?: readonly string[];
}

/**
 * EVERY measured line a verdict may quote, across the ladder — the resolver's
 * own record, exported so the requirement–evidence eval (plan 6.2,
 * scripts/eval/requirement-evidence-eval.mjs) measures the production
 * predicate rather than a copy of it.
 */
export function quotableFactsOf(milestones: readonly EvidenceBearingMilestone[]): string[] {
  return milestones.flatMap((m) => quotableFacts(m));
}

/**
 * The measured line that CLOSES this requirement, or undefined when none of
 * them is about it. The typed predicate of plan 0-B.3, applied to a whole
 * evidence record: this is what the matcher's false-closed / false-open rates
 * are measured on.
 */
export function closingFact(requirement: string, facts: readonly string[]): string | undefined {
  const text = requirementText(requirement);
  return facts.find((fact) => quoteIsAbout(text, fact));
}

function milestoneEvidence(m: {
  status?: string; testVerdict?: string; testVerdictUnfiltered?: boolean; commitNote?: string;
  structureFindings?: readonly string[]; gddClaims?: readonly string[]; resultExcerpt?: string;
}): string {
  const facts = milestoneFacts(m);
  // The worker's own report travels for CONTEXT, and it is deliberately kept
  // out of the quotable record below: a failed sprint's sentence "the photo
  // mode is NOT delivered" was quoted back as the evidence that closed it
  // (Codex 2026-09-12 W#3).
  if (m.resultExcerpt) facts.push(`report: ${m.resultExcerpt.slice(0, 300)}`);
  return facts.length > 0 ? facts.map((f) => `\n   ${f}`).join("") : "\n   (no evidence recorded)";
}

const COVERAGE_SYSTEM = `You audit whether a game design document's scheduled content is IMPLEMENTED AND SHIPPED, judged by the evidence each milestone carries.
Be strict about content the document schedules for building (content lists, rules, screens, systems) and lenient about aspiration (business targets, plans for after release, promotion).
A milestone's TITLE or PLAN is not coverage. Its evidence is: what it committed, what the suite measured, what the shipped tree and the document's own numbers say. An item whose only trace is a title, a plan or a promise in prose is MISSING.
Respond ONLY with the requested JSON.`;

/**
 * The audit's full list. It was capped at thirty, so a document with more
 * open requirements lost the thirty-first before the queue that exists to
 * keep every one of them ever saw it (Codex 2026-09-12 W#10). Scheduling is
 * batched by the caller; the list is not.
 */
export const MAX_AUDIT_REQUIREMENTS = 200;

const coverageResultSchema = z.object({
  missing: z.array(z.string().min(1).max(300)).max(MAX_AUDIT_REQUIREMENTS),
});

/** One verdict per named requirement; anything unjudged stays missing. */
const coverageResolutionSchema = z.object({
  verdicts: z
    .array(
      z.object({
        id: z.number().int().min(1).max(30),
        delivered: z.boolean(),
        evidence: z.string().max(400).optional(),
      }),
    )
    .max(30),
});

/** Tolerant extraction: find the outermost balanced {...} in the reply. */
/**
 * Every TOP-LEVEL balanced `{…}` span in the text, in order of appearance.
 *
 * The single-object extractor takes the first "{" and whatever balances it,
 * so a reply that explains itself before answering — or that shows a brace in
 * prose — hid the object entirely (measured live 2026-09-12).
 */
/**
 * A demand for VISUAL PROOF, which is what the gate is about. Testing for the
 * substring "captur" armed the gate on "implement input capture" and left it
 * unarmed on an instruction that asked for a screenshot (Codex 2026-09-12 P#15).
 */
const VISUAL_PROOF_RE =
  /\b(?:captur(?:e|ed|ing)\s+(?:a\s+)?(?:frame|screenshot|image|still)|screenshot|captured\s+frame|prerender(?:ed)?\s+frame|unity_capture_frame|unity_prerender_frames)\b/i;

export function balancedJsonObjects(text: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let start = -1;
  let inString = false;
  let escape = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!;
    if (escape) { escape = false; continue; }
    if (ch === "\\") { escape = true; continue; }
    if (ch === '"') { inString = !inString; continue; }
    if (inString) continue;
    if (ch === "{") {
      if (depth === 0) start = i;
      depth += 1;
    } else if (ch === "}" && depth > 0) {
      depth -= 1;
      if (depth === 0 && start >= 0) {
        out.push(text.slice(start, i + 1));
        start = -1;
      }
    }
  }
  return out;
}

/**
 * The GDD's own shape as a ladder: consecutive headings in equal groups,
 * named by the first heading of each group.
 *
 * A ladder does not need a model to exist. When one cannot even group a list
 * of headings, this keeps the campaign moving and the model is asked only for
 * one sprint instruction at a time (measured live 2026-09-12).
 */
/** Is this reply the ladder JSON echoed back rather than an instruction? */
export function looksLikeJsonEcho(text: string): boolean {
  const trimmed = text.trim().replace(/^```(?:json)?\s*/i, "").replace(/```$/, "").trim();
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) return false;
  const objects = balancedJsonObjects(trimmed);
  if (objects.length === 0) return trimmed.startsWith("[");
  // A whole reply that IS one object, or that carries the ladder's own shape.
  return objects[0]!.length >= trimmed.length * 0.8 || /"milestones"\s*:/.test(trimmed);
}

export function groupHeadingsIntoMilestones(scope: GddScope): Array<{ title: string; coveredSections: string[] }> {
  const headings = scope.headings.filter((h) => h.trim().length > 0);
  if (headings.length === 0) return [];
  const target = Math.max(2, Math.min(scope.maxMilestones, Math.max(scope.minMilestones, Math.ceil(headings.length / 5))));
  const perGroup = Math.ceil(headings.length / target);
  const out: Array<{ title: string; coveredSections: string[] }> = [];
  for (let i = 0; i < headings.length; i += perGroup) {
    const group = headings.slice(i, i + perGroup);
    const first = group[0]!;
    out.push({
      // "24. Photo Mode" → "Photo Mode", with the number dropped: a
      // milestone title is a name, not a table-of-contents row.
      title: first.replace(/^\s*[\d.]+\s*/, "").slice(0, 200) || first.slice(0, 200),
      coveredSections: group.slice(0, 40),
    });
  }
  return out.slice(0, scope.maxMilestones);
}

function extractJsonObject(raw: string): string | undefined {
  // A leaked thinking block holds braces of its own; the audit used to
  // extract the first of them and report "malformed JSON" (2026-09-07).
  const text = stripLeakedReasoning(raw).text;
  const start = text.indexOf("{");
  if (start === -1) return undefined;
  let depth = 0;
  let inString = false;
  let escape = false;
  for (let i = start; i < text.length; i++) {
    const ch = text[i]!;
    if (escape) {
      escape = false;
      continue;
    }
    if (ch === "\\") {
      escape = true;
      continue;
    }
    if (ch === '"') inString = !inString;
    if (inString) continue;
    if (ch === "{") depth += 1;
    if (ch === "}") {
      depth -= 1;
      if (depth === 0) return text.slice(start, i + 1);
    }
  }
  return undefined;
}
