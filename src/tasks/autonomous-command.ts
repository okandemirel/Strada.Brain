/**
 * `/autonomous`: autonomous mode on, off and status, and the trust the chat
 * confirmation has earned (ADR-017). Which of these a caller may run is decided
 * by the command's privilege rule (channels/web/instance-access.ts).
 */

import type { IChannelSender } from "../channels/channel-core.interface.js";
import { resolveAutonomousModeWithDefault, type UserProfileStore } from "../memory/unified/user-profile-store.js";
import type { DMPolicy } from "../security/dm-policy.js";
import { TRUST_LARGE_AFTER, TRUST_SIZES, TRUST_SMALL_AFTER, type TrustKind } from "../agents/write-judge.js";
import { chatWorkStore } from "./chat-work-store.js";
import type { HeartbeatLoopRef } from "./command-handler.js";

export interface AutonomousCommandDeps {
  readonly channel: IChannelSender;
  readonly dmPolicy: DMPolicy | undefined;
  readonly userProfileStore: UserProfileStore | undefined;
  readonly identityKey: string;
  readonly defaultEnabled: boolean;
  readonly defaultHours: number;
  readonly heartbeatLoop: HeartbeatLoopRef | undefined;
}

const TRUST_LABELS: Record<TrustKind, string> = {
  "unkept-delete": "deleting files nothing keeps a copy of",
  "unkept-overwrite": "overwriting files nothing keeps a copy of",
  "large-change": "large changes",
};

/** `person` is the sender's platform id, as the confirmation records it. */
function trustReply(subcommand: string | undefined, person: string): string {
  if (subcommand === "reset") {
    chatWorkStore().resetTrust(person);
    return "Trust reset: you will be asked again.";
  }
  if (subcommand !== undefined) return "Usage: /autonomous trust [reset]";
  const rows = chatWorkStore().trustOf(person);
  const lines = rows.map(({ project, kind, streak }) => {
    const size = streak >= TRUST_LARGE_AFTER ? TRUST_SIZES[kind].large : TRUST_SIZES[kind].small;
    const covers = streak < TRUST_SMALL_AFTER
      ? `asked until ${TRUST_SMALL_AFTER} yes answers in a row`
      : kind === "large-change"
        ? `approved up to ${size.files} changed and ${size.deleted} deleted files a task`
        : `approved up to ${size.files} files a task`;
    return `- ${TRUST_LABELS[kind]} in ${project}: ${streak} yes in a row, ${covers}`;
  });
  return lines.length > 0 ? ["Earned from your yes answers:", ...lines].join("\n") : "No trust earned yet.";
}

export async function runAutonomousCommand(
  deps: AutonomousCommandDeps,
  chatId: string,
  args: string[],
  userId?: string,
): Promise<void> {
  // Trust is the confirmation's memory, not the profile's (chat-work-store.ts).
  if (args[0]?.toLowerCase() === "trust") {
    await deps.channel.sendText(chatId, trustReply(args[1]?.toLowerCase(), userId ?? chatId));
    return;
  }

  const { dmPolicy, userProfileStore, identityKey } = deps;
  if (!dmPolicy || !userProfileStore) {
    await deps.channel.sendText(chatId, "Autonomous mode requires profile store.");
    return;
  }

  const subcommand = args[0]?.toLowerCase();

  // status / no args → show current state
  if (!subcommand || subcommand === "status") {
    const result = await resolveAutonomousModeWithDefault(
      userProfileStore,
      identityKey,
      {
        enabled: deps.defaultEnabled,
        hours: deps.defaultHours,
      },
    );
    if (!result.enabled) {
      dmPolicy.initFromProfile(chatId, { autonomousMode: false }, identityKey);
      await deps.channel.sendText(chatId, "Autonomous mode is currently disabled.");
      return;
    }

    dmPolicy.initFromProfile(chatId, {
      autonomousMode: true,
      autonomousExpiresAt: result.expiresAt,
    }, identityKey);

    if (result.remainingMs !== undefined && result.remainingMs > 0) {
      const hours = Math.round(result.remainingMs / 3600_000 * 10) / 10;
      await deps.channel.sendText(chatId, `Autonomous mode is enabled. ${hours}h remaining.`);
    } else if (result.expiresAt !== undefined) {
      await deps.channel.sendText(chatId, "Autonomous mode is enabled (expired, pending refresh).");
    } else {
      await deps.channel.sendText(chatId, "Autonomous mode is enabled.");
    }
    return;
  }

  // on [hours]
  if (subcommand === "on") {
    const MIN_HOURS = 1;
    const MAX_HOURS = 168;

    let hours = deps.defaultHours;
    const hoursArg = args[1];
    if (hoursArg) {
      const parsed = Number(hoursArg);
      if (isNaN(parsed) || parsed < MIN_HOURS || parsed > MAX_HOURS) {
        await deps.channel.sendText(
          chatId,
          `Invalid hours. Must be between ${MIN_HOURS} and ${MAX_HOURS}.`,
        );
        return;
      }
      hours = parsed;
    }

    const expiresAt = Date.now() + hours * 3600_000;
    await userProfileStore.setAutonomousMode(identityKey, true, expiresAt);
    dmPolicy.initFromProfile(chatId, { autonomousMode: true, autonomousExpiresAt: expiresAt }, identityKey);
    // Propagate autonomous mode to daemon security policy (with expiry for auto-revocation)
    deps.heartbeatLoop?.getSecurityPolicy?.()?.setAutonomousOverride(true, expiresAt);

    await deps.channel.sendText(
      chatId,
      `Autonomous mode enabled for ${hours} hours. I'll execute tasks without asking for approval.`,
    );
    return;
  }

  // off
  if (subcommand === "off") {
    await userProfileStore.setAutonomousMode(identityKey, false);
    dmPolicy.initFromProfile(chatId, { autonomousMode: false }, identityKey);
    // Propagate autonomous mode off to daemon security policy
    deps.heartbeatLoop?.getSecurityPolicy?.()?.setAutonomousOverride(false);

    await deps.channel.sendText(
      chatId,
      "Autonomous mode disabled. I'll ask for approval before sensitive operations.",
    );
    return;
  }

  await deps.channel.sendText(chatId, "Usage: /autonomous on [hours] | off | status | trust [reset]");
}
