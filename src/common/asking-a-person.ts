/**
 * A time budget that stands still while a person is being asked (ADR-017). A
 * question is bounded by the channel's own wait, not by what is left of the
 * budget of the work that asks it. Budgets nest (a sub-agent inside a
 * supervisor node), and a question holds every one around it.
 */

import { AsyncLocalStorage } from "node:async_hooks";

interface Budget {
  hold(): void;
  release(): void;
}

const around = new AsyncLocalStorage<readonly Budget[]>();

export interface Deadline {
  /** Runs work whose questions hold this deadline. */
  run<T>(work: () => T): T;
  clear(): void;
}

/** As setTimeout: `expire` runs once, after `ms` of time nobody was being asked. */
export function startDeadline(ms: number, expire: () => void): Deadline {
  let left = ms;
  let since = Date.now();
  let holds = 0;
  let over = false;
  const fire = (): void => {
    over = true;
    expire();
  };
  let timer = setTimeout(fire, ms);
  const budget: Budget = {
    hold() {
      if (holds++ > 0 || over) return;
      clearTimeout(timer);
      left -= Date.now() - since;
    },
    release() {
      if (--holds > 0 || over) return;
      since = Date.now();
      timer = setTimeout(fire, Math.max(0, left));
    },
  };
  return {
    run: (work) => around.run([...(around.getStore() ?? []), budget], work),
    clear() {
      over = true;
      clearTimeout(timer);
    },
  };
}

export async function whileAskingAPerson<T>(ask: () => Promise<T>): Promise<T> {
  const held = around.getStore() ?? [];
  for (const budget of held) budget.hold();
  try {
    return await ask();
  } finally {
    for (const budget of held) budget.release();
  }
}
