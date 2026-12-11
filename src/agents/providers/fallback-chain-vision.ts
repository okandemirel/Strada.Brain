/**
 * What a fallback chain does with a request that carries an image (task #125).
 *
 * Since free seats come first, a supervisor node only a paid seat can see for
 * runs on a chain whose head is a free text-only seat. The chain used to strip
 * the image and let that seat answer blind, with nothing in any log, while the
 * vision seat further down was never asked. The owner's decision: open the paid
 * vision seat only when the request really carries an image, and say so in one
 * line; and an image a member cannot see is never removed silently.
 */
import type { IAIProvider, ConversationMessage } from "./provider.interface.js";
import type { MessageContent } from "./provider-core.interface.js";
import { ProviderHealthRegistry } from "./provider-health.js";
import { isFreeSeat } from "../../common/cost-model.js";
import { getLogger } from "../../utils/logger.js";

/** Image blocks the user turns of a conversation carry. */
export function countImages(messages: readonly ConversationMessage[]): number {
  let images = 0;
  for (const msg of messages) {
    if (msg.role !== "user" || typeof msg.content === "string") continue;
    for (const block of msg.content as MessageContent[]) if (block.type === "image") images++;
  }
  return images;
}

/**
 * The order a chain asks its members in. A request that carries an image goes
 * to the members that can see it first, in chain order, and the blind ones stay
 * behind them as the last resort; any other request keeps chain order. One line
 * says so whenever this puts a live seeing member ahead of a blind one; a seeing
 * member in cooldown is not named, since the chain will not ask it.
 */
export function imageFirstOrder(
  members: readonly IAIProvider[],
  meta: readonly { readonly provider: string; readonly model: string }[],
  messages: readonly ConversationMessage[],
  label: string,
): number[] {
  const inChainOrder = members.map((_, i) => i);
  if (countImages(messages) === 0) return inChainOrder;
  const seeing = inChainOrder.filter((i) => members[i]!.capabilities.vision);
  const blind = inChainOrder.filter((i) => !members[i]!.capabilities.vision);
  if (seeing.length === 0 || blind.length === 0 || seeing[0]! < blind[0]!) return inChainOrder;
  const health = ProviderHealthRegistry.getInstance();
  const live = seeing.filter((i) => health.isAvailable(members[i]!.name));
  if (live.length > 0 && blind[0]! < live[0]!) {
    // Seat, model and whether a call on it is free (cost-model's isFreeSeat).
    const seatOf = (i: number): { provider: string; model?: string; paid: boolean } => {
      const provider = meta[i]?.provider ?? members[i]!.name;
      const model = meta[i]?.model || undefined;
      return { provider, model, paid: !isFreeSeat(provider, model) };
    };
    getLogger().info(`Request carries an image; vision-capable seats go ahead of the blind ones (${label})`, {
      seeing: live.map(seatOf),
      skipped: blind.filter((i) => i < live[0]!).map((i) => seatOf(i).provider),
    });
  }
  return [...seeing, ...blind];
}

/**
 * The messages as `provider` can take them: image blocks removed when it cannot
 * see, text kept as-is. Removing one writes a warning naming the member, its
 * model and the count, since the member then answers blind.
 */
export function stripImagesFor(
  messages: ConversationMessage[],
  provider: IAIProvider,
  model: string | undefined,
  label: string,
): ConversationMessage[] {
  if (provider.capabilities.vision) return messages;
  const imagesRemoved = countImages(messages);
  if (imagesRemoved === 0) return messages;
  getLogger().warn(`Image removed: the member answering cannot see it and runs without it (${label})`, {
    provider: provider.name,
    model: model || undefined,
    imagesRemoved,
  });
  return messages.map((msg) => {
    if (msg.role !== "user" || typeof msg.content === "string") return msg;
    const filtered = (msg.content as MessageContent[]).filter((block) => block.type !== "image");
    // If all blocks were images, replace with a placeholder so the message isn't empty
    if (filtered.length === 0) {
      return { ...msg, content: "[image removed — provider does not support vision]" };
    }
    // If only text remains, collapse to plain string for simplicity
    if (filtered.length === 1 && filtered[0]!.type === "text") {
      return { ...msg, content: filtered[0]!.text };
    }
    return { ...msg, content: filtered };
  }) as ConversationMessage[];
}
