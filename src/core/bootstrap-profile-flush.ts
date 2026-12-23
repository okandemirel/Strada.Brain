/**
 * Keeps the learned per-model profiles on disk. Moved out of bootstrap.ts
 * (file-size contract).
 */

import type { BootstrapDisposables } from "./bootstrap-wiring.js";

interface Profiles {
  flush(): unknown;
}

/** Returns the timer so the clean-shutdown handler can clear it too. */
export function keepProfilesFlushed(
  profiles: Profiles,
  persistence: { close(): void } | undefined,
  disposables: Pick<BootstrapDisposables, "push">,
): ReturnType<typeof setInterval> {
  // Periodically persist the telemetry-blended profiles so learned per-model
  // scores survive a restart. Unref'd so it never holds the process open.
  const interval = setInterval(() => { void profiles.flush(); }, 60_000);
  interval.unref?.();
  disposables.push("dynamicProfilesFlush", () => clearInterval(interval));
  disposables.push("dynamicProfiles", async () => {
    await profiles.flush();
    persistence?.close();
  });
  return interval;
}
