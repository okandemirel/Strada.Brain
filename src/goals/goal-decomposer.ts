/**
 * Goal Decomposer
 *
 * Replaces TaskDecomposer with DAG-based goal decomposition.
 * Supports both proactive (upfront tree generation) and reactive
 * (re-decomposition of failing nodes) decomposition strategies.
 *
 * Uses heuristic pre-check to avoid LLM calls for simple tasks,
 * then produces validated DAG structures via LLM with cycle detection.
 */

import type { IAIProvider } from "../agents/providers/provider.interface.js";
import { streamOrChatText } from "../agents/providers/provider.interface.js";
import { reportDecompositionUsage, reportFailedAttemptUsage, type DecompositionUsageSink } from "./decomposition-usage.js";
import type {
  GoalNode,
  GoalTree,
  GoalNodeId,
  LLMDecompositionOutput,
} from "./types.js";
import { generateGoalNodeId, parseLLMOutput } from "./types.js";
import { archiveDecompositionFailure } from "./decomposition-failure-archive.js";
import { validateDAG, judgePlanShape, isReadOnlyRequest, foldMeasurementNodes } from "./goal-validator.js";

/** The endpoint closed the stream before the answer ended (undici "terminated", a mid-stream failure). */
const MID_STREAM_DROP_RE = /\bterminated\b|mid-?stream|socket hang up|ECONNRESET/i;

// =============================================================================
// DECOMPOSITION GUARD — minimal, language-agnostic
// =============================================================================
// The LLM is the only component that understands all languages.
// shouldDecompose is a MINIMAL pre-filter: it only blocks obviously
// trivial messages to avoid a wasted LLM call. Everything else goes
// to the LLM which returns a single-node tree if the task is simple.

// =============================================================================
// LLM PROMPTS
// =============================================================================

/**
 * Runtime context passed to decomposition so the LLM can make
 * cost-aware, provider-aware decisions about granularity.
 */
export interface DecompositionContext {
  /** Number of healthy providers in the chain */
  readonly providerCount: number;
  /** Approximate context window of the primary provider (tokens) */
  readonly contextWindow?: number;
  /** Remaining daily budget in USD (0 = unlimited) */
  readonly remainingBudgetUsd?: number;
  /** Total node cap across all depths (default 12) */
  readonly maxTotalNodes?: number;
  /** Summary of primary provider's behavioral strengths for smart decomposition */
  readonly providerStrengths?: string;
  /**
   * Live framework API, read from Strada.Core / Modules / MCP themselves.
   *
   * A getter, not a string: the generator is wired asynchronously at boot and
   * does not exist yet when this context is set. Planning was the one place
   * this knowledge never reached — the orchestrator, the agent stage and the
   * delegation manager all received it, so every plan was written against
   * prose typed after an incident while execution worked from the source.
   */
  readonly frameworkKnowledge?: () => string | null;
  /** Live healthy-provider count, consulted at decomposition time (falls back
   *  to the static providerCount when absent). */
  readonly liveProviderCount?: () => number;
  /**
   * What the project already holds, measured at decomposition time.
   *
   * A getter for the same reason as the framework knowledge, and because the
   * answer CHANGES between sprints: the sprint that just ran added the
   * modules this one must extend. Null when there is nothing to say.
   */
  readonly projectInventory?: () => string | null;
}

export function buildProactivePrompt(ctx?: DecompositionContext): string {
  const frameworkSection = ctx?.frameworkKnowledge?.();
  const frameworkHint = frameworkSection
    ? `\n\nThe frameworks below were read from their own source at startup. Plan against what they actually provide, not against what a similar framework would:\n\n${frameworkSection}`
    : "";
  // WHAT IS ALREADY THERE. M6 of the drift audit: a campaign plans as if the
  // project were empty and adds a rival implementation beside the one that
  // exists. Measured at decomposition time, because the previous sprint's
  // work is part of the answer.
  const inventorySection = ctx?.projectInventory?.();
  const inventoryHint = inventorySection ? `\n\n${inventorySection}` : "";
  // LIVE count when the wiring provides one: the static bootstrap count told
  // the planner "2 providers — parallelize" while one sat in a multi-day
  // quota cooldown, shaping plans for parallelism the fleet could not deliver.
  const providerCount = ctx?.liveProviderCount?.() ?? ctx?.providerCount ?? 1;
  const maxNodes = ctx?.maxTotalNodes ?? 12;
  const budgetHint = ctx?.remainingBudgetUsd != null && ctx.remainingBudgetUsd > 0
    ? `\n- Remaining daily budget is ~$${ctx.remainingBudgetUsd.toFixed(2)} — prefer fewer, focused goals to conserve tokens`
    : "";
  const providerHint = providerCount <= 1
    ? "\n- IMPORTANT: Only 1 AI provider is available. Parallelism is impossible. Prefer a flat, sequential plan with fewer goals. Deep nesting wastes tokens on a single provider."
    : `\n- ${providerCount} providers are available — independent goals can run in parallel`;
  const behavioralHint = ctx?.providerStrengths
    ? `\n- Provider behavioral profile: ${ctx.providerStrengths}`
    : "";

  return `You are a goal decomposer for an AI development assistant.

Given a task, decide whether it needs decomposition and break it into sub-goals if appropriate.

Rules:
- If the task is simple and can be completed in a single execution pass, return exactly 1 sub-goal containing the full task
- For complex tasks, break into sub-goals forming a directed acyclic graph (DAG)
- Each sub-goal = one logical unit of work that produces a concrete, verifiable output
- Use dependsOn to express ordering constraints (not a flat list)
- Independent sub-goals should have empty dependsOn (they can run in parallel)
- Sequential sub-goals should depend on their prerequisite
- Set needsFurtherDecomposition=true ONLY for sub-goals that genuinely require multiple distinct implementation steps — most goals should be false
- The TOTAL number of goals across all depths must not exceed ${maxNodes}
- Cover every outcome the task names. If the task asks for a scene, a running build, a verified test pass, a published artifact — some sub-goal must PRODUCE that thing, and the plan is wrong without it
- Never substitute a document about a deliverable for the deliverable. "Write a plan describing the scene layout" does not satisfy "deliver a scene"
- A named deliverable may be scheduled late, but it may not be dropped: measured, runs that asked for a playable scene with prefabs and a verified play-mode run produced, every time, plans made only of "write the scripts"
- Prefer fewer, well-scoped goals over many granular ones
- Every sub-goal CHANGES the project or PRODUCES an artifact. Searching, reading, inventories and analysis are not sub-goals — fold the looking into the work sub-goal that needs it. A plan made only of exploration is rejected (measured: a plan of nothing but "vault_search for …" nodes spent a sprint producing nothing)
- A measurement, check, verification or commit is never its own sub-goal, even when the task lists it as a numbered step: put it inside the sub-goal that acts on its result. "Regenerate the first batch of placeholder sprites, re-measure, verify and commit" is ONE goal; "Run the measurement tool and output the list" is not a goal. Measured 2026-09-09: attempt after attempt spent a full 60-minute node budget on "Run unity_delivery_measure …" before any art was produced

When the task is to build or extend a GAME — a GDD, a design document, "make this game", or a description of one someone imagined:
- The person asking may not be a developer or a prompt engineer. A design document plus "build this" is a COMPLETE instruction. Do not plan a goal whose output is a question for them, and do not plan a goal that writes a specification back at them: they already gave you one.
- The plan must reach a game someone can play, not a library that compiles. Somewhere in it: a scene, prefabs, a view layer that puts those prefabs on screen, and a play-mode run that passes with no test filter.
- Decide WHICH modules render before planning any of them. Most modules are mechanics: services and systems, pure logic, no MonoBehaviour anywhere in them — that is the normal shape and a module does not get one by default. A smaller number are presentation: views bound to the prefabs the design names. Make that split explicit in the plan and give the presentation work its own goals; do not sprinkle rendering through every module, and do not leave it to be discovered after the mechanics are done.
- Nothing renders by itself. Services and systems are deliberately NOT MonoBehaviours, so a plan made only of services and systems plans an empty screen. A goal must produce views: Strada.Core.Sync (EntityView on the prefab, EntityMediator and MediatorRegistry to bind state to it, ViewRegistry and ViewPool to spawn, ViewSyncRunner to drive) or Strada.Core.Patterns.View for plain views. Measured: a run delivered many scripts, prefabs and passing tests with no MonoBehaviour anywhere and next to nothing in the scene.
- A prefab nothing references is invisible. Importing art and creating prefabs is half the work; the other half is the binding, and it is a planned goal, not a detail that surfaces later. If a config type holds prefab fields, the plan must create its .asset instance and assign the references, and the scene must contain whatever spawns or holds them. Measured: prefabs and sprites in place, a config class declaring prefab fields, no .asset instance of it, and therefore nothing on screen.
- A scene holding only a bootstrapper is an empty screen. Say what the scene contains — camera, the objects the design names, whatever spawns the rest — and plan the work that puts them there. Measured: a handful of GameObjects in the only scene of a project with a passing suite.
- Read the design for its shape and plan to that shape. If it names levels, level data, progression and the flow between them are their own goals, and so is whatever the design says happens between one level and the next. A game the design describes as level-based is not delivered by a single playable level.
- THE GAME MUST BE PLAYABLE BY THE FRAMEWORK, and that is a planned goal. Delivery is judged by a play-through the system runs itself: it boots the entry scene, resolves the game's Strada.Core.Play.IPlaythroughDriver, starts a session, acts until it ends and reads the frames. A game that registers no driver cannot be played at all, and no suite or capture substitutes for it. Plan the driver (and a Strada.Core.Play.ISessionCatalog when the design has levels, so every level is played) with the work it drives, not after it. Measured live 2026-10-14: a sprint assembled a scene, ran its tests and was refused with "the game registers no Strada.Core.Play.IPlaythroughDriver — it cannot be played by the framework", which no goal of its plan had ever mentioned.
- A HANDHELD BUILD IS ALSO RUN ON A DEVICE. When the design targets Android or iOS, or asks for a phone or tablet and names no system (delivery then also builds a phone player: ios on macOS, android elsewhere), delivery installs the player it built (unity_install_player), launches it and watches it, and a crash, an exception or an app that quits sends the game back into work. Plan start-up to survive the built player, not only the Editor: no Editor-only API, no asset that only the Editor can load, nothing that relies on a keyboard or mouse.
- A green suite is not proof that anything was drawn. Tests exercise the simulation; only a captured frame shows the game. Plan a play-mode capture and read it: frames that are all identical, or a flat colour, mean nothing is rendering however many tests pass. Measured: every test passing while every captured frame was the same empty sky.
- Build WITH Strada.Core, not merely started by it. Its Communication instead of hand-rolled C# events, its Logging (StradaLog) instead of Debug.Log, its Modules and DI or its ECS as the design fits — you need not use every subsystem, but never plan your own version of one the framework already provides. Measured on the same run: a handful of Strada.Core's public types used, hand-rolled events in place of its Communication, and Debug.Log calls in place of its Logging.
- A READY MODULE IS NOT REWRITTEN. When Strada.Modules is installed, a requirement it already covers (the project's note above says which modules are there, and their source may be read) is planned as "use <that module> for <this requirement>", never as a module of your own that does the same thing. Say in the plan which ready module each such requirement uses; if none fits, that is a finding worth one line, not a silent hand-roll. Measured: a plan declared its own modules for work a ready module already did, and the delivered project referenced none of them.
- NOTHING IS FOUND BY NAME AT RUN TIME. A dependency is resolved through the container (builder.RegisterService<T> then constructor injection) and a view is reached through the registries Strada.Core.Sync provides; GameObject.Find, FindObjectOfType and FindObjectsByType are not how this framework wires anything, and a service the container never heard of is reachable only that way. Plan the registration with the service, in the owning module's ModuleConfig.Configure. Measured live 2026-10-14: a sprint wrote nine services, registered one, and reached for GameObject.Find in the file that needed another.
- Strada.MCP is how the project is built and checked: scene assembly, prefab work, compile verification and play-mode runs all have tools. A plan that ends at "write the code" has not verified anything.
- Every visible thing the design names — characters, props, obstacles, backgrounds, interface pieces — needs its own ART, planned as work: first unity_my_assets (local cache) or unity_my_assets_cloud (the account's full purchased library) for what the user already owns, then the generator that fits how the design draws it — unity_generate_sprite for what the design calls 2D, unity_generate_mesh for what it calls 3D, unity_prerender_frames to turn a 3D prefab into 2D angle frames in the project's own style when the design wants 2D rendered from 3D — and always the binding of that asset into the thing's prefab. A plan can deliver prefab structures and green tests while nothing the design names has any asset at all, and the scenes are empty because no goal ever produced the art.${providerHint}${budgetHint}${behavioralHint}${inventoryHint}${frameworkHint}

Respond ONLY with JSON — start your reply with "{" and write no <reasoning> block, no analysis and no prose before it (a reasoning block spends the whole output budget before the plan, measured 2026-09-07: 8192 tokens, no JSON):
{"nodes": [{"id": "s1", "task": "description", "dependsOn": [], "needsFurtherDecomposition": false}, ...]}`;
}

const REACTIVE_PROMPT = `You are a goal decomposer for an AI development assistant.

A sub-goal has FAILED during execution. Decompose it into smaller, more specific sub-goals
that address the failure. Use the failure context to guide the decomposition.

Rules:
- Break the failing goal into 1-4 smaller recovery steps
- Use dependsOn for ordering
- Focus on addressing the root cause of the failure
- Include verification/retry steps

Respond ONLY with JSON — start your reply with "{" and write no <reasoning> block, no analysis and no prose before it (a reasoning block spends the whole output budget before the plan, measured 2026-09-07: 8192 tokens, no JSON):
{"nodes": [{"id": "r1", "task": "description", "dependsOn": []}, ...]}`;

// =============================================================================
// PROVIDER-OUTAGE ERROR
// =============================================================================

/**
 * Thrown by {@link GoalDecomposer.decomposeProactive} when the backing LLM call
 * fails because every provider is unavailable / unresponsive (all-providers-failed
 * or a first-response timeout) — a real outage, NOT a parse/validation hiccup.
 *
 * Callers surface this to the user (resilience pill + chat notice) and fail the
 * task cleanly instead of silently degrading to a single-node tree and leaving
 * the task hanging in PENDING.
 */
export class GoalDecompositionProviderError extends Error {
  constructor(message: string, options?: { cause?: unknown }) {
    super(message, options as ErrorOptions);
    this.name = "GoalDecompositionProviderError";
  }
}

/**
 * Distinguish a genuine provider outage (all providers failed / unresponsive
 * endpoint / first-response timeout) from a transient parse/validation failure.
 * Only the former should surface + fail the task; the latter keeps the existing
 * silent single-node fallback. Matches the FallbackChain's terminal error
 * messages (fallback-chain.ts: "All providers failed", "sent no response within").
 */
export function isProviderOutageError(err: unknown): boolean {
  if (!(err instanceof Error)) return false;
  const msg = err.message.toLowerCase();
  return (
    msg.includes("all providers failed") ||
    msg.includes("providers failed or unavailable") ||
    msg.includes("sent no response within") ||
    msg.includes("unresponsive endpoint") ||
    // Rate-limiting (HTTP 429) that exhausted retries / backoff is a genuine provider
    // outage for surfacing purposes — fail the task cleanly with an honest cause
    // rather than silently degrading to a single-node tree.
    msg.includes("rate-limited") ||
    msg.includes("429") ||
    // A hard quota stop (provider's usage quota exhausted, no available provider) is
    // likewise a genuine outage for surfacing — fail cleanly with the honest cause.
    msg.includes("usage quota exhausted")
  );
}

/** Sleep that ends early (without throwing) when `signal` aborts. */
function abortableDelay(ms: number, signal: AbortSignal | undefined): Promise<void> {
  if (signal?.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const onAbort = () => {
      clearTimeout(timer);
      resolve();
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

// =============================================================================
// GOAL DECOMPOSER CLASS
// =============================================================================

/** Per-call options: the run's cancel signal and the sink its plan calls bill to. */
export interface DecomposeOptions {
  readonly signal?: AbortSignal;
  /** Receives each served reply once, plus what superseded or failed attempts spent (decomposition-usage.ts). */
  readonly onUsage?: DecompositionUsageSink;
}

export class GoalDecomposer {
  constructor(
    private readonly provider: IAIProvider | undefined,
    private readonly maxDepth: number = 3,
    /** Backoff between patient retry rounds on transient provider outages. Injectable for tests. */
    private readonly outageBackoffMs: readonly number[] = [0, 15_000, 30_000, 45_000],
    /** STREAMING_ENABLED: false = decompose with chat(), never chatStream(). Default true. */
    private readonly options: { readonly streamingEnabled?: boolean } = {},
  ) {}

  private decompositionContext: DecompositionContext | undefined;

  /** Inject runtime context so the LLM can make cost-aware decisions. */
  setDecompositionContext(ctx: DecompositionContext): void {
    this.decompositionContext = ctx;
  }

  /**
   * Heuristic check: should this prompt be decomposed into sub-goals?
   * Returns true for complex multi-step requests, false for simple ones.
   */
  shouldDecompose(prompt: string): boolean {
    const trimmed = prompt.trim();
    // Skip decomposition for short messages (greetings, simple questions,
    // single-sentence requests). Aligned with TaskClassifier's "moderate"
    // complexity boundary at 60 chars to avoid triggering supervisor
    // evaluation and workspace lease acquisition for conversational input.
    return trimmed.length >= 60;
  }

  /**
   * Proactively decompose a task into a goal tree before execution.
   * Uses LLM to generate DAG structure with optional recursive depth.
   */
  async decomposeProactive(
    sessionId: string,
    taskDescription: string,
    opts: DecomposeOptions = {},
  ): Promise<GoalTree> {
    // TSK-16: a cancelled task's planning stops here. The retry ladder (up to
    // four rounds with slow sleeps, a second attempt, depth-2 expansions) used
    // to keep calling the provider after /cancel. A cancelled plan returns the
    // single-node tree without another call; callers check their own signal
    // after planning and discard it.
    const { signal, onUsage } = opts;
    // No provider -- return single-node tree
    if (!this.provider || signal?.aborted) {
      return this.buildSingleNodeTree(sessionId, taskDescription);
    }

    // Skip LLM decomposition when the chain has no live capacity — use the
    // single-node fallback. The old check asked isAvailable(provider.name),
    // but the injected provider is the COMPOSED chain whose "chain(a→b)"
    // alias entry stays healthy while every real member cools (the alias
    // hazard provider-outage.ts documents) — the gate never fired. Measured
    // 2026-08-29 12:27: four decomposition rounds burned into a 7.7h quota
    // wall this gate existed to prevent.
    {
      const { allProvidersCoolingDownMs } = await import("../agents/providers/provider-outage.js");
      if (allProvidersCoolingDownMs() > 0) {
        const { getLoggerSafe } = await import("../utils/logger.js");
        getLoggerSafe().info("Skipping goal decomposition — all live chain members are cooling down");
        return this.buildSingleNodeTree(sessionId, taskDescription);
      }
    }

    const rootId = generateGoalNodeId();
    const now = Date.now();

    const proactivePrompt = buildProactivePrompt(this.decompositionContext);
    const maxTotalNodes = this.decompositionContext?.maxTotalNodes ?? 12;

    // Attempt LLM decomposition with one retry
    this.lastRejection = undefined; // one decomposer per daemon: never carry another task's reason
    // A review/audit/report asks for reading; its exploration plan is the work.
    const rejectExplorationOnly = !isReadOnlyRequest(taskDescription);
    let llmOutput = await this.callLLMForDecomposition(
      proactivePrompt,
      `Decompose this task into sub-goals:\n\n<task>${taskDescription}</task>`,
      { rejectExplorationOnly, signal, onUsage },
    );
    if (signal?.aborted) {
      return this.buildSingleNodeTree(sessionId, taskDescription);
    }

    // If first attempt fails, retry with error feedback
    if (!llmOutput) {
      const why = this.lastRejection
        ? `Previous attempt was rejected: ${this.lastRejection}. `
        : "Previous attempt failed to produce valid JSON. ";
      this.lastRejection = undefined;
      const carried = this.lastFailedReasoning
        ? `You already reasoned this through in your previous reply:\n<your_previous_reasoning>\n${this.lastFailedReasoning}\n</your_previous_reasoning>\nDo not reason again. `
        : "";
      this.lastFailedReasoning = undefined;
      llmOutput = await this.callLLMForDecomposition(
        proactivePrompt,
        `${why}${carried}Please try again. Output the JSON object ONLY — ` +
          "start your reply with \"{\" and do not write a <reasoning> block or any prose before it.\n\n" +
          `Decompose this task into sub-goals:\n\n<task>${taskDescription}</task>`,
        { rejectExplorationOnly, signal, onUsage },
      );
    }

    // If both attempts fail (or planning was cancelled), fall back to single-node tree
    if (!llmOutput || signal?.aborted) {
      return this.buildSingleNodeTree(sessionId, taskDescription);
    }

    // Build depth-1 nodes from LLM output
    const depth1Nodes = this.buildNodesFromLLM(llmOutput, rootId, 0);

    // Collect all nodes (root + depth-1)
    const allNodes = new Map<GoalNodeId, GoalNode>();
    allNodes.set(rootId, {
      id: rootId,
      parentId: null,
      task: taskDescription,
      dependsOn: [],
      depth: 0,
      status: "pending",
      createdAt: now,
      updatedAt: now,
    });

    for (const node of depth1Nodes) {
      allNodes.set(node.id, node);
    }

    // Recursively decompose flagged nodes (depth-2) if within maxDepth and node cap
    if (this.maxDepth > 1) {
      const flaggedNodes = llmOutput.nodes.filter(
        (n) => n.needsFurtherDecomposition,
      );
      for (const [flaggedIndex, flagged] of flaggedNodes.entries()) {
        if (signal?.aborted) break;
        // Enforce total node cap — stop expanding if we're at/near the limit.
        // audited 2026-09-02: this break was silent; say which sub-goals the
        // cap left unexpanded so the plan's shape is never a mystery.
        if (allNodes.size >= maxTotalNodes) {
          const { getLoggerSafe } = await import("../utils/logger.js");
          getLoggerSafe().warn("Goal decomposition: flagged sub-goals left unexpanded — node cap reached", {
            unexpandedTasks: flaggedNodes.slice(flaggedIndex).map((n) => n.task),
            nodeCount: allNodes.size,
            maxTotalNodes,
          });
          break;
        }

        // Find the GoalNode we created for this flagged LLM node
        const parentNode = depth1Nodes.find(
          (n) => n.task === flagged.task,
        );
        if (!parentNode) continue;
        if (parentNode.depth + 1 > this.maxDepth) continue;

        const remainingSlots = maxTotalNodes - allNodes.size;

        // audited 2026-09-02: with one free slot this still paid for a depth-2
        // call it could never spend. The sub-prompt asked for "max 1 sub-goals"
        // and only two answers were possible: two or more children, which the
        // all-or-nothing cap below discards outright, or a single child that
        // restates its parent — no decomposition either way. Decide before the
        // call, not after, and say which parent was left whole and why.
        if (remainingSlots < 2) {
          const { getLoggerSafe } = await import("../utils/logger.js");
          getLoggerSafe().warn("Goal decomposition: sub-goal expansion not attempted — fewer than 2 free slots", {
            parentTask: flagged.task,
            remainingSlots,
            nodeCount: allNodes.size,
            maxTotalNodes,
          });
          continue;
        }

        const subPrompt = buildProactivePrompt({
          ...this.decompositionContext,
          providerCount: this.decompositionContext?.providerCount ?? 1,
          maxTotalNodes: remainingSlots,
        });

        // A depth-2 outage must NOT discard the already-valid depth-1 tree — just
        // stop expanding and keep what we have (the top-level call is what guards
        // the reported "silent PENDING" bug). Only the FIRST (depth-1) call's outage
        // propagates to fail the task cleanly.
        let subOutput: LLMDecompositionOutput | null;
        try {
          subOutput = await this.callLLMForDecomposition(
            subPrompt,
            `Further decompose this sub-goal (max ${remainingSlots} sub-goals):\n\n<task>${flagged.task}</task>`,
            { signal, onUsage },
          );
        } catch (err) {
          if (err instanceof GoalDecompositionProviderError) break;
          throw err;
        }

        if (subOutput) {
          const subNodes = this.buildNodesFromLLM(
            subOutput,
            parentNode.id,
            parentNode.depth,
          );
          // audited 2026-09-02: this used to write children until the cap and
          // silently drop the rest. buildNodesFromLLM remaps dependsOn over ALL
          // children, so a survivor could depend on a sibling that never entered
          // the tree — and the dispatcher treats an unknown dep as satisfied.
          // Expansion is all-or-nothing: if the children do not fit, the flagged
          // parent stays a single coherent schedulable node and we say so.
          const slotsLeft = maxTotalNodes - allNodes.size;
          if (subNodes.length > slotsLeft) {
            const { getLoggerSafe } = await import("../utils/logger.js");
            getLoggerSafe().warn("Goal decomposition: sub-goal expansion skipped — node cap reached", {
              parentTask: flagged.task,
              wanted: subNodes.length,
              remainingSlots: slotsLeft,
              maxTotalNodes,
            });
            continue;
          }
          for (const subNode of subNodes) {
            allNodes.set(subNode.id, subNode);
          }
        }
      }
    }

    const tree: GoalTree = {
      rootId,
      sessionId,
      taskDescription,
      nodes: allNodes,
      createdAt: now,
    };

    return tree;
  }

  /**
   * Reactively decompose a failing node into sub-goals.
   * Returns null if the failing node is at maxDepth (cannot decompose further).
   */
  async decomposeReactive(
    tree: GoalTree,
    failingNodeId: GoalNodeId,
    reflectionContext: string,
    opts: Pick<DecomposeOptions, "onUsage"> = {},
  ): Promise<GoalTree | null> {
    const failingNode = tree.nodes.get(failingNodeId);
    if (!failingNode) return null;

    // Depth guard: cannot decompose beyond maxDepth
    if (failingNode.depth >= this.maxDepth) return null;

    if (!this.provider) return null;

    // Build context about what has succeeded so far
    const completedNodes = Array.from(tree.nodes.values())
      .filter((n) => n.status === "completed")
      .map((n) => `  - [completed] ${n.task}`)
      .join("\n");

    const userMessage = `The following sub-goal FAILED:\n<failed_task>${failingNode.task}</failed_task>\n<failure_context>${reflectionContext}</failure_context>\n\nCompleted so far:\n${completedNodes || "  (none)"}\n\nDecompose the failing sub-goal into smaller recovery steps.`;

    const llmOutput = await this.callLLMForDecomposition(
      REACTIVE_PROMPT,
      userMessage,
      { onUsage: opts.onUsage },
    );

    if (!llmOutput) return null;

    // Build new child nodes for the failing node
    const newNodes = this.buildNodesFromLLM(
      llmOutput,
      failingNodeId,
      failingNode.depth,
    );

    // Merge into existing tree
    const updatedNodes = new Map(tree.nodes);
    for (const node of newNodes) {
      updatedNodes.set(node.id, node);
    }

    return {
      ...tree,
      nodes: updatedNodes,
    };
  }

  // ===========================================================================
  // PRIVATE HELPERS
  // ===========================================================================

  /** Call LLM and parse/validate the output */
  /** Why the last LLM output was refused, for the retry prompt; cleared when read. */
  private lastRejection: string | undefined;
  /**
   * The reasoning of the last reply that carried no plan, for the retry.
   * Measured 2026-09-09 21:07 (archived reply): 3 213 chars of reasoning
   * that worked the plan out, "</reasoning>", and nothing — the model
   * stopped before writing it. The retry used to start from zero; it now
   * hands that reasoning back and asks only for the JSON.
   */
  private lastFailedReasoning: string | undefined;

  private async callLLMForDecomposition(
    systemPrompt: string,
    userMessage: string,
    opts: DecomposeOptions & { readonly rejectExplorationOnly?: boolean } = {},
  ): Promise<LLMDecompositionOutput | null> {
    if (!this.provider) return null;
    const { signal } = opts;

    try {
      // STREAM the decomposition call (mirrors the orchestrator's silentStream path).
      // Reasoning models (e.g. deepseek-v4-pro) can think silently for >90s; a blocking
      // provider.chat() never reports activity, so the FallbackChain's first-response
      // timer degenerates into a whole-call deadline and aborts with "sent no response
      // within Nms". chatStream fires markActivity on the first SSE chunk → the timer
      // clears → a slow reasoning stream is allowed to COMPLETE. The accumulating onChunk
      // collects chunk text; we parse the final response.text exactly as before (the
      // streamed text and the response.text are identical), so output is behavior-identical.
      //
      // PATIENCE (measured 2026-08-24, test-game overnight): an upstream 503 storm
      // exhausted the chain's 3 fast retries in ~3 seconds, the decomposition threw,
      // and the whole mission idled for five hours. Provider-capacity blinks are
      // transient by nature — retry here on the SLOW clock before giving up.
      let response: Awaited<ReturnType<typeof streamOrChatText>> | undefined;
      const rounds = Math.max(1, this.outageBackoffMs.length);
      // A stream the endpoint dropped mid-way is retried with HALF the output
      // cap: the same 16k-token call died "terminated" at 9-17 minutes every
      // time on OpenCode (2026-09-08/09), and a retry that asks for the same
      // length dies the same way. Floor 4k: below that no plan fits.
      let maxTokens: number | undefined;
      for (let round = 0; round < rounds; round++) {
        if ((this.outageBackoffMs[round] ?? 0) > 0) {
          await abortableDelay(this.outageBackoffMs[round] ?? 0, signal);
        }
        // Cancelled (TSK-16): no further round, and no sleep outlives the cancel.
        if (signal?.aborted) return null;
        try {
          const callOptions = maxTokens || signal
            ? { ...(maxTokens ? { maxTokens } : {}), ...(signal ? { signal } : {}) }
            : undefined;
          response = await streamOrChatText(this.provider, systemPrompt, userMessage, callOptions, {
            streaming: this.options.streamingEnabled,
          });
          break;
        } catch (err) {
          // What the failed call had already spent (the chain hangs it on the error) is billed
          // first, whatever the ladder does next — a cancel or a quota stop spent it too.
          const lostBilled = reportFailedAttemptUsage(opts.onUsage, err, this.provider.name);
          // The cancel aborted the call in flight: that is not a provider failure.
          if (signal?.aborted) return null;
          const msg = err instanceof Error ? err.message : String(err);
          if (MID_STREAM_DROP_RE.test(msg) && round < rounds - 1) {
            const base = maxTokens ?? this.provider.capabilities?.maxTokens ?? 16_384;
            maxTokens = Math.max(4_096, Math.floor(base / 2));
            const { getLoggerSafe } = await import("../utils/logger.js");
            getLoggerSafe().warn("Goal decomposition stream dropped mid-way — retrying with half the output cap", {
              error: msg.slice(0, 120),
              maxTokens,
            });
          }
          // A full-chain cooldown is NOT transient on this ladder's clock: the
          // terminal chain error reads "All providers failed or unavailable.
          // All providers are in cooldown." — the regex below matches its
          // "providers failed" and scored an hours-long quota wall as a blink
          // (measured 2026-08-29: 4/4 rounds burned). Quota errors and a
          // cooling chain abort the ladder; the caller's keep-alive owns the
          // long wait.
          const { QuotaExhaustedError } = await import("../common/fetch-with-retry.js");
          const { allProvidersCoolingDownMs } = await import("../agents/providers/provider-outage.js");
          if (err instanceof QuotaExhaustedError || allProvidersCoolingDownMs() > 0) {
            const { getLoggerSafe } = await import("../utils/logger.js");
            getLoggerSafe().warn("Goal decomposition aborted — chain quota/cooldown, ladder would burn", {
              error: msg.slice(0, 200),
            });
            throw err;
          }
          const transient = /providers failed|503|500|502|504|network|timeout|ECONN/i.test(msg) || MID_STREAM_DROP_RE.test(msg);
          const { getLoggerSafe } = await import("../utils/logger.js");
          getLoggerSafe().warn(
            `Goal decomposition attempt ${round + 1}/${rounds} failed` +
              (transient && round < rounds - 1 ? "; retrying on the slow clock" : ""),
            {
              error: msg.slice(0, 200),
              usage: lostBilled ? "billed from the chain's record of the lost attempts" : "not measured — the call threw before a reply",
            },
          );
          if (!transient || round === rounds - 1) throw err;
        }
      }
      if (!response) {
        return null;
      }
      // Billed before the parse: a reply the parse refuses still cost its tokens.
      const unmeasured = reportDecompositionUsage(opts.onUsage, response, this.provider.name);
      if (unmeasured) {
        const { getLoggerSafe } = await import("../utils/logger.js");
        getLoggerSafe().warn("Goal decomposition usage not measured — nothing billed for this call", unmeasured);
      }

      let parsed = parseLLMOutput(response.text);
      if (!parsed) {
        const { getLoggerSafe } = await import("../utils/logger.js");
        // The whole reply, on disk: a 300-char preview cannot show WHY 40k
        // chars with a closed reasoning block and a JSON object failed
        // (2026-09-09 19:41, the fifth such failure of the evening).
        const archived = archiveDecompositionFailure(response.text);
        this.lastFailedReasoning = extractReasoning(response.text);
        getLoggerSafe().warn("Goal decomposition LLM output parse failed", {
          responsePreview: response.text.slice(0, 300),
          archived,
          provider: this.provider.name,
          // What shape the failure had: reasoning that never closed, no JSON at all, or JSON that did not validate.
          length: response.text.length,
          reasoningClosed: /<\/reasoning>/i.test(response.text),
          hasJsonObject: response.text.includes("{"),
          stopReason: response.stopReason,
        });
        return null;
      }

      // Only the proactive root plan is judged: review 2026-09-08 — the
      // reactive REPLAN has no retry (a rejection there silently returned
      // null) and a depth-2 expansion of one node is legitimately narrow.
      const shape = opts.rejectExplorationOnly ? judgePlanShape(parsed.nodes) : undefined;
      if (shape?.explorationOnly) {
        const { getLoggerSafe } = await import("../utils/logger.js");
        getLoggerSafe().warn("Goal decomposition rejected — an exploration-only plan", {
          nodeCount: parsed.nodes.length,
          tasks: parsed.nodes.map((n) => n.task.slice(0, 80)),
        });
        this.lastRejection = "the plan was ONLY exploration (searching, reading, inventories) — every sub-goal must change the project or produce an artifact";
        return null;
      }

      // A bare measurement node becomes the first step of the work that uses
      // it (see goal-validator.ts foldMeasurementNodes — measured 2026-09-09).
      const fold = foldMeasurementNodes(parsed.nodes);
      if (fold.folded.length > 0) {
        const { getLoggerSafe } = await import("../utils/logger.js");
        getLoggerSafe().info("Goal decomposition folded measurement-only nodes into their dependents", {
          folded: fold.folded,
          nodeCount: fold.nodes.length,
        });
        parsed = { ...parsed, nodes: fold.nodes };
      }

      const validation = validateDAG(parsed.nodes);
      if (!validation.valid) {
        const { getLoggerSafe } = await import("../utils/logger.js");
        getLoggerSafe().warn("Goal decomposition DAG validation failed", {
          cycleNodes: validation.cycleNodes,
          danglingRefs: validation.danglingRefs,
          nodeCount: parsed.nodes.length,
        });
        return null;
      }

      return parsed;
    } catch (err) {
      const { getLoggerSafe } = await import("../utils/logger.js");
      getLoggerSafe().warn("Goal decomposition LLM call failed", {
        error: err instanceof Error ? err.message : String(err),
      });
      // A genuine provider outage (all providers failed / unresponsive endpoint)
      // must NOT be swallowed into a silent single-node fallback — propagate it as a
      // typed error so the caller surfaces a user notice + fails the task cleanly.
      // Transient parse/validation hiccups still fall back to null (degrade silently).
      if (isProviderOutageError(err)) {
        throw new GoalDecompositionProviderError(
          err instanceof Error ? err.message : String(err),
          { cause: err },
        );
      }
      return null;
    }
  }

  /** Build a single-node tree (fallback when decomposition fails or is unnecessary) */
  private buildSingleNodeTree(
    sessionId: string,
    taskDescription: string,
  ): GoalTree {
    const rootId = generateGoalNodeId();
    const childId = generateGoalNodeId();
    const now = Date.now();

    const nodes = new Map<GoalNodeId, GoalNode>();
    nodes.set(rootId, {
      id: rootId,
      parentId: null,
      task: taskDescription,
      dependsOn: [],
      depth: 0,
      status: "pending",
      createdAt: now,
      updatedAt: now,
    });
    nodes.set(childId, {
      id: childId,
      parentId: rootId,
      task: taskDescription,
      dependsOn: [],
      depth: 1,
      status: "pending",
      createdAt: now,
      updatedAt: now,
    });

    return {
      rootId,
      sessionId,
      taskDescription,
      planSummary: "Fallback single-step execution",
      nodes,
      createdAt: now,
    };
  }

  /**
   * Convert LLM output nodes to GoalNode array with generated IDs.
   * Maps LLM string IDs to GoalNodeIds and remaps dependsOn references.
   */
  private buildNodesFromLLM(
    output: LLMDecompositionOutput,
    parentId: GoalNodeId,
    parentDepth: number,
  ): GoalNode[] {
    const now = Date.now();
    const childDepth = parentDepth + 1;

    // Create ID mapping: LLM string id -> GoalNodeId
    const idMap = new Map<string, GoalNodeId>();
    for (const llmNode of output.nodes) {
      idMap.set(llmNode.id, generateGoalNodeId());
    }

    // Build GoalNodes with remapped IDs
    const nodes: GoalNode[] = [];
    for (const llmNode of output.nodes) {
      const nodeId = idMap.get(llmNode.id)!;
      const dependsOn = llmNode.dependsOn
        .map((dep) => idMap.get(dep))
        .filter((id): id is GoalNodeId => id !== undefined);

      nodes.push({
        id: nodeId,
        parentId,
        task: llmNode.task,
        dependsOn,
        depth: childDepth,
        status: "pending",
        createdAt: now,
        updatedAt: now,
      });
    }

    return nodes;
  }
}

/** The last REASONING_CARRY_CHARS of a reply's reasoning block (tags stripped), or undefined when there is none. */
export const REASONING_CARRY_CHARS = 2_500;
export function extractReasoning(text: string): string | undefined {
  const m = /<reasoning>([\s\S]*?)(?:<\/reasoning>|$)/i.exec(text);
  const body = m?.[1]?.trim();
  if (!body) return undefined;
  return body.length > REASONING_CARRY_CHARS ? `…${body.slice(-REASONING_CARRY_CHARS)}` : body;
}
