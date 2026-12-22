// ---------------------------------------------------------------------------
// HubChannel — several channel adapters behind the daemon's single channel slot.
//
// Incoming messages from every member reach the one handler the daemon
// registers, unchanged (msg.channelType stays the member's own, so tasks and
// campaigns record where they really came from). Outgoing calls are routed to
// the member that owns the chat id: the member recorded for it (bound by a
// notification's owner row via bindOwner, or by the first inbound message with
// that id — a later inbound never overwrites an existing mapping, plan 2.9,
// audit 12F1/D58), else the member that claims the id's shape (Telegram ids are
// integers of at most 52 bits, Discord ids are longer snowflakes, web ids are
// UUIDs, the CLI is "cli-local", Slack ids are C…/D…/G…), else the first member
// — and that last fallback is logged once per id, because a reply that lands on
// the wrong channel is a bug worth seeing. A shape is a guess and is never
// recorded: the first inbound still binds the chat (audit channels#4).
//
// Ownership is persisted as {chatId → member name} through HubOwnerStore (one
// keyed SQLite row per chat) and restored at construction (plan 2.10, audit
// 12F2/D59), so a restart does not demote every known chat to shape-guessing.
// Only the binding that changed is ever written, so a second daemon over the
// same store cannot lose it (round 9 #31).
//
// Setters and broadcasts that carry no chat id fan out to every member that
// implements them. Per-chat capabilities a member lacks degrade explicitly:
// a typing indicator becomes a no-op, an attachment becomes a markdown line
// naming the file, a stream never starts (the caller then sends the final
// text whole). Nothing is silently dropped.
// ---------------------------------------------------------------------------
import type { IChannelAdapter, ResponseFeedbackPort, SendMarkdownOptions } from "../channel.interface.js";
import type { IncomingMessage, Attachment } from "../channel-messages.interface.js";
import type { ConfirmationRequest } from "../channel-core.interface.js";
import type { PostSetupBootstrapContext } from "../../common/setup-contract.js";
import { AppError } from "../../common/errors.js";
import { getLoggerSafe } from "../../utils/logger.js";
import { HubOwnerStore } from "./owner-store.js";

type Handler = (msg: IncomingMessage) => Promise<void>;

/**
 * Ownership rows are routing hints, not authority (CHN-19): a web chat id is a
 * new UUID per connection unless reclaimed, so keeping one row per id forever
 * grew without bound. A binding unused for OWNER_TTL_MS is forgotten (routing
 * falls back to the id's shape), and at most MAX_OWNERS are kept, least
 * recently used dropped first. A binding in use is re-persisted at most once
 * per OWNER_TOUCH_MS so its age on disk stays current.
 */
const OWNER_TTL_MS = 90 * 24 * 60 * 60 * 1000;
const MAX_OWNERS = 10_000;
const OWNER_TOUCH_MS = 24 * 60 * 60 * 1000;

interface OwnerEntry {
  member: string;
  touchedAt: number;
}

/** The optional surface members may expose; every call site below feature-checks. */
interface MemberExtras {
  claimsChatId?(chatId: string): boolean;
  sendMarkdownDelivered?(chatId: string, markdown: string): Promise<boolean>;
  sendSystemMessage?(chatId: string, text: string): Promise<void>;
  sendTypingIndicator?(chatId: string): Promise<void>;
  sendTypingStop?(chatId: string): void;
  sendAttachment?(chatId: string, attachment: Attachment): Promise<void>;
  requestConfirmation?(req: ConfirmationRequest): Promise<string>;
  startStreamingMessage?(chatId: string): Promise<string | undefined>;
  updateStreamingMessage?(chatId: string, streamId: string, accumulatedText: string): Promise<void>;
  finalizeStreamingMessage?(chatId: string, streamId: string, finalText: string): Promise<void>;
  editMessage?(chatId: string, messageId: string, newContent: string): Promise<void>;
  broadcastRaw?(message: string): void;
  broadcastBuildStatus?(): Promise<void>;
  setBuildStatusProvider?(provider: unknown): void;
}

type Member = IChannelAdapter & MemberExtras;

export interface HubChannelOptions {
  /**
   * Where {chatId → member name} is persisted. Defaults to
   * `<strada home>/hub-owners.db`; pass `null` for an in-memory hub.
   */
  ownerStore?: HubOwnerStore | null;
}

export class HubChannel implements IChannelAdapter {
  readonly name: string;
  readonly members: readonly Member[];
  /**
   * chatId → member name. Names (not instances) so the map survives a restart.
   * Map order is recency (least recently used first).
   */
  private readonly owners = new Map<string, OwnerEntry>();
  private readonly ownerStore: HubOwnerStore | null;
  /** True when the hub opened the default store itself, so the hub must close it. */
  private readonly ownsOwnerStore: boolean;
  private readonly unownedWarned = new Set<string>();
  private handler: Handler | undefined;

  constructor(members: readonly IChannelAdapter[], options: HubChannelOptions = {}) {
    if (members.length < 2) {
      throw new AppError("A channel hub needs at least two member channels", "HUB_TOO_FEW_MEMBERS");
    }
    this.members = members as readonly Member[];
    this.name = members.map((m) => m.name).join("+");
    this.ownsOwnerStore = options.ownerStore === undefined;
    this.ownerStore = options.ownerStore === undefined ? new HubOwnerStore(HubOwnerStore.defaultPath()) : options.ownerStore;
    if (this.ownerStore) {
      const now = Date.now();
      this.ownerStore.prune(now - OWNER_TTL_MS, MAX_OWNERS);
      for (const { chatId, channelType, updatedAt } of this.ownerStore.loadEntries()) {
        this.owners.set(chatId, { member: channelType, touchedAt: updatedAt });
      }
    }
  }

  // ---- lifecycle -----------------------------------------------------------

  async connect(): Promise<void> {
    const connected: Member[] = [];
    for (const member of this.members) {
      try {
        await member.connect();
        connected.push(member);
      } catch (err) {
        // One member failing must not leave the others half-alive.
        await Promise.allSettled(connected.map((m) => m.disconnect()));
        throw new AppError(
          `Channel "${member.name}" failed to connect: ${err instanceof Error ? err.message : String(err)}`,
          "HUB_MEMBER_CONNECT_FAILED",
        );
      }
    }
  }

  async disconnect(): Promise<void> {
    const results = await Promise.allSettled(this.members.map((m) => m.disconnect()));
    for (const [i, r] of results.entries()) {
      if (r.status === "rejected") {
        getLoggerSafe().warn("Hub member failed to disconnect", {
          member: this.members[i]?.name,
          error: r.reason instanceof Error ? r.reason.message : String(r.reason),
        });
      }
    }
    // The default store is the hub's own, and nothing else would ever close it:
    // on Windows its open database stays locked until the process exits. A
    // store the caller passed in is the caller's to close.
    if (this.ownsOwnerStore) this.ownerStore?.close();
  }

  isHealthy(): boolean {
    return this.members.every((m) => m.isHealthy());
  }

  /** Which members are healthy — for boot reports and /daemon status. */
  memberHealth(): ReadonlyArray<{ name: string; healthy: boolean }> {
    return this.members.map((m) => ({ name: m.name, healthy: m.isHealthy() }));
  }

  // ---- incoming ------------------------------------------------------------

  onMessage(handler: Handler): void {
    this.handler = handler;
    for (const member of this.members) {
      member.onMessage(async (msg) => {
        // First inbound binds; a later inbound never overwrites an owner that
        // still resolves to a live member (2.9). A stale persisted name whose
        // member is no longer configured is replaced, and so is an owner that
        // disowns the id's shape: only a shape guess an older hub persisted
        // could have bound it there, and nothing else would ever correct it.
        const owner = this.memberNamed(this.ownerName(msg.chatId));
        if (!owner || (owner !== member && owner.claimsChatId?.(msg.chatId) === false)) {
          this.record(msg.chatId, member.name);
        }
        await this.handler?.(msg);
      });
    }
  }

  // ---- routing -------------------------------------------------------------

  /**
   * Bind a chat id to the member named by a task/goal row's channelType (2.9).
   * Authoritative: the row recorded where the conversation really lives.
   * Returns false (and binds nothing) when no member has that name.
   */
  bindOwner(chatId: string, channelType: string): boolean {
    if (!this.memberNamed(channelType)) return false;
    if (this.ownerName(chatId) !== channelType) this.record(chatId, channelType);
    return true;
  }

  /** The persisted view of ownership — for tests and /daemon status. */
  ownerNames(): ReadonlyMap<string, string> {
    return new Map([...this.owners].map(([chatId, entry]) => [chatId, entry.member]));
  }

  /**
   * The member name bound to `chatId`, touching the binding (LRU order, and its
   * stored age once a day). A binding past its TTL is forgotten instead.
   */
  private ownerName(chatId: string): string | undefined {
    const entry = this.owners.get(chatId);
    if (!entry) return undefined;
    const now = Date.now();
    if (now - entry.touchedAt > OWNER_TTL_MS) {
      this.owners.delete(chatId);
      return undefined;
    }
    this.owners.delete(chatId);
    this.owners.set(chatId, entry);
    if (now - entry.touchedAt > OWNER_TOUCH_MS) {
      entry.touchedAt = now;
      this.ownerStore?.bind(chatId, entry.member);
    }
    return entry.member;
  }

  private memberNamed(name: string | undefined): Member | undefined {
    return name === undefined ? undefined : this.members.find((m) => m.name === name);
  }

  private record(chatId: string, memberName: string): void {
    this.owners.delete(chatId);
    this.owners.set(chatId, { member: memberName, touchedAt: Date.now() });
    while (this.owners.size > MAX_OWNERS) {
      const oldest = this.owners.keys().next().value;
      if (oldest === undefined) break;
      this.owners.delete(oldest);
    }
    this.ownerStore?.bind(chatId, memberName);
  }

  /** The member that owns a chat id (see the file header for the order of precedence). */
  ownerOf(chatId: string): Member {
    const known = this.memberNamed(this.ownerName(chatId));
    if (known) return known;
    // Not recorded: a recorded guess outranks the first inbound (which never
    // overwrites), so a Discord snowflake once guessed as Telegram stayed
    // Telegram's for good. The shape gives the same answer on the next call.
    const claimant = this.members.find((m) => m.claimsChatId?.(chatId) === true);
    if (claimant) return claimant;
    const primary = this.members[0]!;
    if (!this.unownedWarned.has(chatId)) {
      this.unownedWarned.add(chatId);
      getLoggerSafe().warn("Hub: no member owns this chat id — routing to the primary channel", {
        chatId,
        primary: primary.name,
        members: this.members.map((m) => m.name),
      });
    }
    return primary;
  }

  claimsChatId(chatId: string): boolean {
    return this.memberNamed(this.ownerName(chatId)) !== undefined || this.members.some((m) => m.claimsChatId?.(chatId) === true);
  }

  // ---- per-chat sending ----------------------------------------------------

  sendText(chatId: string, text: string): Promise<void> {
    return this.ownerOf(chatId).sendText(chatId, text);
  }

  sendMarkdown(chatId: string, markdown: string, options?: SendMarkdownOptions): Promise<void> {
    // The options carry a final response's attribution (LRN-20b): the member
    // that sends it is the one that learns the sent message's id.
    return options
      ? this.ownerOf(chatId).sendMarkdown(chatId, markdown, options)
      : this.ownerOf(chatId).sendMarkdown(chatId, markdown);
  }

  /**
   * Whether the markdown actually left or was only queued (AG#13). Without
   * this the campaign messenger fell back to sendMarkdown, which resolves for
   * a frame the web member merely buffered for an offline browser, and the
   * delivery report was recorded as reported (audit channels#3). A member that
   * cannot tell the difference is used exactly as the messenger used it before.
   */
  async sendMarkdownDelivered(chatId: string, markdown: string): Promise<boolean> {
    const owner = this.ownerOf(chatId);
    if (owner.sendMarkdownDelivered) return owner.sendMarkdownDelivered(chatId, markdown);
    await owner.sendMarkdown(chatId, markdown);
    return true;
  }

  async sendSystemMessage(chatId: string, text: string): Promise<void> {
    const owner = this.ownerOf(chatId);
    if (owner.sendSystemMessage) return owner.sendSystemMessage(chatId, text);
    return owner.sendText(chatId, text);
  }

  async sendTypingIndicator(chatId: string): Promise<void> {
    await this.ownerOf(chatId).sendTypingIndicator?.(chatId);
  }

  sendTypingStop(chatId: string): void {
    this.ownerOf(chatId).sendTypingStop?.(chatId);
  }

  async sendAttachment(chatId: string, attachment: Attachment): Promise<void> {
    const owner = this.ownerOf(chatId);
    if (owner.sendAttachment) return owner.sendAttachment(chatId, attachment);
    const where = attachment.url ? ` — ${attachment.url}` : attachment.size !== undefined ? ` (${attachment.size} bytes, not deliverable on ${owner.name})` : ` (not deliverable on ${owner.name})`;
    await owner.sendMarkdown(chatId, `📎 ${attachment.type}: ${attachment.name}${where}`);
  }

  /** Whether the member that owns this chat can put a question to it. */
  canRequestConfirmation(chatId: string): boolean {
    return this.ownerOf(chatId).requestConfirmation !== undefined;
  }

  requestConfirmation(req: ConfirmationRequest): Promise<string> {
    const owner = this.ownerOf(req.chatId);
    if (!owner.requestConfirmation) {
      return Promise.reject(new AppError(`Channel "${owner.name}" cannot ask for confirmation`, "HUB_MEMBER_NOT_INTERACTIVE"));
    }
    return owner.requestConfirmation(req);
  }

  async startStreamingMessage(chatId: string): Promise<string | undefined> {
    const owner = this.ownerOf(chatId);
    return owner.startStreamingMessage ? owner.startStreamingMessage(chatId) : undefined;
  }

  async updateStreamingMessage(chatId: string, streamId: string, accumulatedText: string): Promise<void> {
    await this.ownerOf(chatId).updateStreamingMessage?.(chatId, streamId, accumulatedText);
  }

  async finalizeStreamingMessage(chatId: string, streamId: string, finalText: string): Promise<void> {
    const owner = this.ownerOf(chatId);
    if (owner.finalizeStreamingMessage) return owner.finalizeStreamingMessage(chatId, streamId, finalText);
    // A stream that was never started on this member has nothing to finalize;
    // the text still has to reach the chat.
    await owner.sendMarkdown(chatId, finalText);
  }

  editMessage(chatId: string, messageId: string, newContent: string): Promise<void> {
    const owner = this.ownerOf(chatId);
    if (!owner.editMessage) {
      return Promise.reject(new AppError(`Channel "${owner.name}" cannot edit messages`, "HUB_MEMBER_NO_EDIT"));
    }
    return owner.editMessage(chatId, messageId, newContent);
  }

  // ---- fan-out (no chat id) ------------------------------------------------

  setPostSetupBootstrapHandler(handler: ((context: PostSetupBootstrapContext) => Promise<void> | void) | null): void {
    for (const m of this.members) m.setPostSetupBootstrapHandler?.(handler);
  }

  setTaskOwnerResolver(resolver: (taskId: string) => string | null | undefined | Promise<string | null | undefined>): void {
    for (const m of this.members) m.setTaskOwnerResolver?.(resolver);
  }

  setWorkspaceBusEmitter(emitter: ((event: string, payload: unknown) => boolean | void) | null): void {
    for (const m of this.members) m.setWorkspaceBusEmitter?.(emitter);
  }

  setFeedbackHandler(port: ResponseFeedbackPort | null): void {
    for (const m of this.members) m.setFeedbackHandler?.(port);
  }

  /** The member that issued the caller's identity answers for it (a web caller behind a hub is still the portal's). */
  instanceStandingOf(
    caller: Parameters<NonNullable<IChannelAdapter["instanceStandingOf"]>>[0],
  ): ReturnType<NonNullable<IChannelAdapter["instanceStandingOf"]>> {
    for (const m of this.members) {
      const standing = m.instanceStandingOf?.(caller);
      if (standing) return standing;
    }
    return undefined;
  }

  setBuildStatusProvider(provider: unknown): void {
    for (const m of this.members) m.setBuildStatusProvider?.(provider);
  }

  async broadcastBuildStatus(): Promise<void> {
    await Promise.allSettled(this.members.map((m) => m.broadcastBuildStatus?.()));
  }

  broadcastRaw(message: string): void {
    for (const m of this.members) m.broadcastRaw?.(message);
  }
}
