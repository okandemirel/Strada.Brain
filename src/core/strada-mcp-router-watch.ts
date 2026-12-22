/**
 * Keeping the Unity editor router connected. The router connects when asked and
 * not otherwise, so an Editor opened after the start, or one that dropped, stayed
 * unseen until a restart. This looks on a slow clock and asks while nothing is
 * connected, except after a disconnect someone asked for. On its own it connects
 * only to an Editor that says it has this project open: Strada.MCP's router takes
 * the only Editor it finds, or whatever answers the configured port, and writes
 * would follow it into another project.
 */

import { getLogger } from "../utils/logger.js";
import { pathKey } from "./strada-mcp-project-boundary.js";

export interface WatchedEditorRouter {
  initialize(): Promise<unknown>;
  retarget?(request: { projectPath: string; instanceId?: string }): Promise<unknown>;
  listEditors?(): ReadonlyArray<{ readonly instanceId?: string; readonly projectPath: string }>;
  disconnect?(): unknown;
  destroy(): void;
}

export class EditorRouterWatch {
  private timer: ReturnType<typeof setInterval> | undefined;
  private checking: Promise<void> | undefined;
  private stopped = false;
  /** A requested disconnect holds until a connection is asked for. */
  private detached = false;
  /** The router's retarget as it was: the watch's own attempts are not requests. */
  private readonly retarget: WatchedEditorRouter["retarget"];

  constructor(
    private readonly router: WatchedEditorRouter,
    private readonly projectPath: string,
    /** Reads the router's status into the runtime and says whether it is connected. */
    private readonly isConnected: () => boolean,
  ) {
    this.retarget = router.retarget?.bind(router);
    this.followRequests();
  }

  start(intervalMs: number): void {
    this.timer = setInterval(() => void this.check(), intervalMs);
    this.timer.unref?.();
  }

  /**
   * One look, and one attempt if nothing is connected. Callers at the same time
   * share it. `asked` says a person asked for the connection.
   */
  check(asked = false): Promise<void> {
    if (asked) this.detached = false;
    this.checking ??= this.attempt(asked).finally(() => {
      this.checking = undefined;
    });
    return this.checking;
  }

  stop(): void {
    this.stopped = true;
    clearInterval(this.timer);
  }

  /**
   * The router keeps no record of why it is disconnected, so the requests are
   * read where they arrive: `unity_editor_route` makes them on this object.
   */
  private followRequests(): void {
    const router = this.router;
    const disconnect = router.disconnect?.bind(router);
    if (disconnect) {
      router.disconnect = () => {
        this.detached = true;
        return disconnect();
      };
    }
    const retarget = this.retarget;
    if (retarget) {
      router.retarget = (request) => {
        this.detached = false;
        return retarget(request);
      };
    }
  }

  /**
   * The open Editor that has this project: null when none says so, undefined
   * when the router has no list of them.
   */
  private ownEditor(): { readonly instanceId?: string } | null | undefined {
    if (!this.router.listEditors || !this.projectPath) return undefined;
    const own = pathKey(this.projectPath);
    return this.router.listEditors().find((editor) => pathKey(editor.projectPath) === own) ?? null;
  }

  private async attempt(asked: boolean): Promise<void> {
    if (this.stopped || this.detached || this.isConnected()) return;
    try {
      const editor = this.ownEditor();
      // A person who asks for a connection gets the router's own choice.
      if (editor === null && !asked) return;
      // Named by instance: the router compares paths its own way.
      const instanceId = editor?.instanceId;
      // retarget says nothing when no Editor answers; initialize warns every time.
      await (this.retarget
        ? this.retarget({ projectPath: this.projectPath, ...(instanceId ? { instanceId } : {}) })
        : this.router.initialize());
    } catch (error) {
      getLogger().debug("Unity editor router: still not connected", {
        error: error instanceof Error ? error.message : String(error),
      });
    }
    // A connection that landed after shutdown would outlive it, and one that
    // landed after a disconnect would undo it.
    if (this.stopped) this.router.destroy();
    else {
      if (this.detached) this.router.disconnect?.();
      this.isConnected();
    }
  }
}
