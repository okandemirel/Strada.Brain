/**
 * Agent Core v2 — engine review/verify cluster (relocation Step 5b; blueprint:
 * project_v2_engine_relocation).
 *
 * The supervisor visibility + completion review and the /run shell-review, moved VERBATIM from
 * orchestrator.ts (mechanical this.X -> deps.X / imported-helper / accounting-fn). These run inside
 * the intervention pipeline (the shell's intervention-deps bundle delegates to the engine) and the
 * self-managed-write-review path. The routing wrappers collapse to direct *Helper calls over the
 * injected getSupervisorRoutingContext; recording flows through the accounting cluster fns
 * (ReviewDeps extends AccountingDeps); the review sub-helpers move together.
 *
 * Import rule (cycle safety): orchestrator-FREE leaves only — see engine-deps.ts.
 */

import type { ConversationMessage, MessageContent } from "../../agents/providers/provider-core.interface.js";
import type { ToolCall, ProviderResponse } from "../../agents/providers/provider.interface.js";
import type { UserProfileStore } from "../../memory/unified/user-profile-store.js";
import type { TaskClassification } from "../routing/routing-types.js";
import type { TaskClassifier } from "../routing/task-classifier.js";
import type { TaskUsageEvent } from "../../tasks/types.js";
import type { ToolExecutionMode } from "./engine-deps.js";
import { resolveIdentityKey } from "../../agents/orchestrator-text-utils.js";
import type {
  SupervisorAssignment,
  SupervisorExecutionStrategy,
} from "../../agents/orchestrator-supervisor-routing.js";
import {
  activeSeatName,
  resolveSupervisorAssignment as resolveSupervisorAssignmentHelper,
  buildStaticSupervisorAssignment as buildStaticSupervisorAssignmentHelper,
  buildSupervisorRolePrompt as buildSupervisorRolePromptHelper,
  resolveProviderModelId as resolveProviderModelIdHelper,
} from "../../agents/orchestrator-supervisor-routing.js";
import {
  buildPhaseOutcomeTelemetry as buildPhaseOutcomeTelemetryModel,
  resolveServedIdentity,
} from "../../agents/orchestrator-phase-telemetry.js";
import { streamOrChatText } from "../../agents/providers/provider.interface.js";
import {
  VISIBILITY_REVIEW_SYSTEM_PROMPT,
  buildVisibilityReviewRequest,
  parseVisibilityReviewDecision,
  sanitizeVisibilityReviewDecision,
  planVerifierPipeline,
} from "../../agents/autonomy/index.js";
import { isVerificationToolName } from "../../agents/autonomy/constants.js";
import { matchProjectScopedAllowlist } from "../../agents/autonomy/project-shell-allowlist.js";
import {
  SHELL_REVIEW_SYSTEM_PROMPT,
  parseShellReviewDecision,
  isSafeShellFallback,
  normalizeInteractiveText as normalizePolicyText,
} from "../../agents/orchestrator-interaction-policy.js";
import {
  recordAuxiliaryUsage,
  recordExecutionTrace,
  recordPhaseOutcome,
  type AccountingDeps,
} from "./accounting.js";
import type { SynthesisDeps } from "./synthesis.js";
import { pickedProvider } from "../../agents/providers/selection/model-selector.js";

/** The dependency slice the review/verify cluster reads (grows only with this module). */
export interface ReviewDeps extends AccountingDeps, SynthesisDeps {
  /** LAZY getter — the base system prompt (the shell rebuilds it; read at call time). */
  readonly systemPrompt: () => string;
  /** The engine's one classifier: the shell review reads classify, the tool turn's consensus classifyToolCall. */
  readonly taskClassifier: Pick<TaskClassifier, "classify" | "classifyToolCall">;
  readonly userProfileStore?: UserProfileStore;
  readonly onUsage?: (usage: import("../../tasks/types.js").TaskUsageEvent) => void;
  readonly defaultLanguage: string;
  /** STREAMING_ENABLED: false = review calls use chat(), never chatStream(). Default true. */
  readonly streamingEnabled?: boolean;
}

/** The subset of the shell's ToolExecutionOptions the shell-review reads (decoupled from Step 8). */
export interface ReviewShellOptions {
  userId?: string;
  taskPrompt?: string;
  sessionMessages?: ConversationMessage[];
  onUsage?: (usage: TaskUsageEvent) => void;
  /** The project the command runs against — enables the deterministic project-scoped allowlist. */
  projectPath?: string;
  /** The project a workspace lease was cut from: shell_exec points the command's mentions of it at projectPath. */
  sourceProjectPath?: string;
}

export interface SelfManagedWriteReview {
  approved: boolean;
  reason?: string;
}

export function extractConversationText(content: string | MessageContent[]): string {
  if (typeof content === "string") {
    return content;
  }

  return content
    .map((block) => {
      switch (block.type) {
        case "text":
          return block.text;
        case "tool_result":
          return block.content;
        case "tool_use":
          return `${block.name}(${JSON.stringify(block.input)})`;
        default:
          return "";
      }
    })
    .filter((part) => part.length > 0)
    .join(" ");
}

export function summarizeMessagesForShellReview(messages?: ConversationMessage[]): string {
  if (!messages || messages.length === 0) {
    return "";
  }

  return messages
    .slice(-4)
    .map((message) => {
      const text = extractConversationText(message.content).replace(/\s+/g, " ").trim();
      if (!text) {
        return "";
      }
      return `${message.role}: ${text.slice(0, 220)}`;
    })
    .filter((line) => line.length > 0)
    .join("\n");
}

export function isVerificationProgressTool(toolCall: ToolCall): boolean {
  if (isVerificationToolName(toolCall.name)) {
    return true;
  }
  if (toolCall.name !== "shell_exec") {
    return false;
  }
  const command =
    typeof toolCall.input["command"] === "string" ? toolCall.input["command"].trim() : "";
  return /\b(?:test|build|check|lint|typecheck|verify|compile|playmode|editmode|smoke)\b/iu.test(command);
}



export async function runVisibilityReview(
  deps: ReviewDeps,params: {
  chatId: string;
  identityKey: string;
  prompt: string;
  draft: string;
  evidence: ReturnType<typeof planVerifierPipeline>["evidence"];
  task: TaskClassification;
  strategy: SupervisorExecutionStrategy;
  canInspectLocally: boolean;
  usageHandler?: (usage: TaskUsageEvent) => void;
}): Promise<{
  decision: ReturnType<typeof sanitizeVisibilityReviewDecision>;
  usage?: ProviderResponse["usage"];
}> {
  const reviewer = resolveSupervisorAssignmentHelper(deps.getSupervisorRoutingContext(), 
    "reviewer",
    { ...params.strategy.task, type: "analysis" },
    "visibility-review",
    params.identityKey,
    params.strategy.reviewer.providerName,
    params.strategy.reviewer.provider,
    `${params.prompt}\n\nVisibility review.`,
  );

  const response = await streamOrChatText(
    reviewer.provider,
    `${deps.systemPrompt()}\n\n${VISIBILITY_REVIEW_SYSTEM_PROMPT}${buildSupervisorRolePromptHelper(deps.getSupervisorRoutingContext(), params.strategy, reviewer)}`,
    buildVisibilityReviewRequest({
      prompt: params.prompt,
      draft: params.draft,
      evidence: params.evidence,
      task: params.task,
      canInspectLocally: params.canInspectLocally,
    }),
    undefined,
    { streaming: deps.streamingEnabled },
  );
  recordExecutionTrace(deps, {
    chatId: params.chatId,
    identityKey: params.identityKey,
    assignment: reviewer,
    phase: "visibility-review",
    source: "visibility-review",
    task: params.task,
  });
  const billed = resolveServedIdentity(reviewer, response.servedBy);
  recordAuxiliaryUsage(deps, billed.provider, response.usage, params.usageHandler, billed.model);
  const decision = sanitizeVisibilityReviewDecision(
    parseVisibilityReviewDecision(response.text),
  );
  recordPhaseOutcome(deps, {
    chatId: params.chatId,
    identityKey: params.identityKey,
    assignment: reviewer,
    phase: "visibility-review",
    source: "visibility-review",
    status: decision?.decision === "internal_continue" ? "continued" : "approved",
    task: params.task,
    reason: decision?.reason ?? "Visibility review completed.",
    telemetry: buildPhaseOutcomeTelemetryModel({
      usage: response.usage,
    }),
  });
  return { decision, usage: response.usage };
}


export async function reviewShellCommandWithProvider(
  deps: ReviewDeps,
  chatId: string,
  command: string,
  mode: ToolExecutionMode,
  options: ReviewShellOptions,
  input: Record<string, unknown>,
): Promise<SelfManagedWriteReview> {
  const identityKey = resolveIdentityKey(chatId, options.userId, undefined, deps.userProfileStore);
  let provider = deps.providerManager.getProvider(identityKey);
  const taskPrompt = normalizePolicyText(options.taskPrompt);
  const recentContext = summarizeMessagesForShellReview(options.sessionMessages);
  const workingDirectory = normalizePolicyText(input["working_directory"]) || ".";
  const timeoutMs = Number(input["timeout_ms"] ?? 30000);
  // `provider` is usually a fallback chain: the records name the active seat, and
  // the member that answered once there is a response.
  const routing = deps.getSupervisorRoutingContext();
  const seat = activeSeatName(routing, identityKey, provider);
  let reviewAssignment: SupervisorAssignment = buildStaticSupervisorAssignmentHelper(
    "reviewer",
    seat,
    resolveProviderModelIdHelper(routing, seat, identityKey),
    provider,
    "reviewed whether a write-capable shell command should run autonomously",
  );
  const reviewTask = deps.taskClassifier.classify(taskPrompt || command);
  // A call of its own, and a role nothing measures: only a long, strong record replaces the seat.
  const chosen = pickedProvider(deps.providerManager, { kind: "review", role: "unmeasured", seat, model: reviewAssignment.modelId, identityKey, held: false, task: reviewTask });
  if (chosen) {
    provider = chosen.provider;
    reviewAssignment = buildStaticSupervisorAssignmentHelper("reviewer", chosen.pick.seat, chosen.pick.model, provider, reviewAssignment.reason);
  }

  // Deterministic pre-approval for canonical project-scoped build/test/run
  // commands (Unity batchmode, dotnet build/test inside this project) may
  // OVERRIDE a reviewer rejection below. Measured 2026-08-23: the reviewer
  // rejected the exact Unity -runTests invocation the GAME NEVER RUN gate
  // demanded ("looks destructive"), deadlocking delivery. The review still
  // runs — its evidence stays in the trace — but an allowlisted command cannot
  // end in "rejected"/"inconclusive".
  // It reads working_directory as shell_exec does: the line runs there, and a
  // relative path or `git checkout <name>` names a file from there.
  const allowlisted = matchProjectScopedAllowlist(
    command,
    options.projectPath,
    options.sourceProjectPath,
    String(input["working_directory"] ?? ""),
  );

  try {
    const response = await streamOrChatText(
      provider,
      SHELL_REVIEW_SYSTEM_PROMPT,
      `Mode: ${mode}\n` +
        `Task: ${taskPrompt || "(not provided)"}\n` +
        `Working directory: ${workingDirectory}\n` +
        `Timeout ms: ${Number.isFinite(timeoutMs) ? timeoutMs : 30000}\n` +
        `Recent context:\n${recentContext || "(none)"}\n\n` +
        `Command:\n${command}`,
      undefined,
      { streaming: deps.streamingEnabled },
    );
    reviewAssignment = { ...reviewAssignment, servedBy: response.servedBy };
    recordExecutionTrace(deps, {
      chatId,
      identityKey,
      assignment: reviewAssignment,
      phase: "shell-review",
      source: "shell-review",
      task: reviewTask,
    });

    const billed = resolveServedIdentity(reviewAssignment, response.servedBy);
    recordAuxiliaryUsage(deps, billed.provider, response.usage, options.onUsage ?? deps.onUsage, billed.model);
    const decision = parseShellReviewDecision(response.text);

    if (
      decision?.decision === "approve" &&
      decision.taskAligned !== false &&
      decision.bounded !== false
    ) {
      recordPhaseOutcome(deps, {
        chatId,
        identityKey,
        assignment: reviewAssignment,
        phase: "shell-review",
        source: "shell-review",
        status: "approved",
        task: reviewTask,
        reason: decision.reason || "Shell review approved the autonomous command.",
        telemetry: buildPhaseOutcomeTelemetryModel({
          usage: response.usage,
        }),
      });
      return { approved: true, reason: decision.reason };
    }

    if (
      decision?.decision === "reject" ||
      decision?.taskAligned === false ||
      decision?.bounded === false
    ) {
      recordPhaseOutcome(deps, {
        chatId,
        identityKey,
        assignment: reviewAssignment,
        phase: "shell-review",
        source: "shell-review",
        status: "blocked",
        task: reviewTask,
        reason: decision.reason || "Shell review rejected the autonomous command.",
        telemetry: buildPhaseOutcomeTelemetryModel({
          usage: response.usage,
          failureReason: command,
        }),
      });
      if (allowlisted) {
        // The allowlist is the authority on what bounded project development
        // looks like; a reviewer misread must not deadlock a delivery gate
        // that is demanding this exact command.
        recordPhaseOutcome(deps, {
          chatId,
          identityKey,
          assignment: reviewAssignment,
          phase: "shell-review",
          source: "shell-review",
          status: "approved",
          task: reviewTask,
          reason: `Deterministic allowlist override of reviewer rejection: ${allowlisted.rule}`,
        });
        return {
          approved: true,
          reason: `deterministic allowlist overrode reviewer rejection (${allowlisted.rule})`,
        };
      }
      return { approved: false, reason: decision.reason || "shell review rejected the command" };
    }
  } catch {
    recordPhaseOutcome(deps, {
      chatId,
      identityKey,
      assignment: reviewAssignment,
      phase: "shell-review",
      source: "shell-review",
      status: "failed",
      task: reviewTask,
      reason: "Shell review provider failed; falling back to bounded local heuristics.",
      telemetry: buildPhaseOutcomeTelemetryModel({
        failureReason: command,
      }),
    });
    // Fall back to local bounded-command heuristics below.
  }

  if (isSafeShellFallback(command)) {
    return {
      approved: true,
      reason: "shell review fallback approved a bounded development command",
    };
  }

  if (allowlisted) {
    return {
      approved: true,
      reason: `deterministic allowlist resolved an inconclusive review (${allowlisted.rule})`,
    };
  }

  return { approved: false, reason: "shell review was inconclusive for this command" };
}
