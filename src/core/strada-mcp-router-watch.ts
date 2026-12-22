/**
 * Keeping the Unity editor router connected. The router connects when asked and
 * not otherwise, so an Editor opened after the start, or one that dropped, stayed
 * unseen until a restart. This looks on a slow clock and asks while nothing is
 * connected.
 */

import { getLogger } from "../utils/logger.js";

export interface WatchedEditorRouter {
  initialize(): Promise<unknown>;
  retarget?(request: { projectPath: string }): Promise<unknown>;
  destroy(): void;
}

export class EditorRouterWatch {
  private timer: ReturnType<typeof setInterval> | undefined;
  private checking: Promise<void> | undefined;
  private stopped = false;

  constructor(
    private readonly router: WatchedEditorRouter,
    private readonly projectPath: string,
    /** Reads the router's status into the runtime and says whether it is connected. */
    private readonly isConnected: () => boolean,
  ) {}

  start(intervalMs: number): void {
    this.timer = setInterval(() => void this.check(), intervalMs);
    this.timer.unref?.();
  }

  /** One look, and one attempt if nothing is connected. Callers at the same time share it. */
  check(): Promise<void> {
    this.checking ??= this.attempt().finally(() => {
      this.checking = undefined;
    });
    return this.checking;
  }

  stop(): void {
    this.stopped = true;
    clearInterval(this.timer);
  }

  private async attempt(): Promise<void> {
    if (this.stopped || this.isConnected()) return;
    try {
      // retarget says nothing when no Editor answers; initialize warns every time.
      await (this.router.retarget
        ? this.router.retarget({ projectPath: this.projectPath })
        : this.router.initialize());
    } catch (error) {
      getLogger().debug("Unity editor router: still not connected", {
        error: error instanceof Error ? error.message : String(error),
      });
    }
    // A connection that landed after shutdown would outlive it.
    if (this.stopped) this.router.destroy();
    else this.isConnected();
  }
}
