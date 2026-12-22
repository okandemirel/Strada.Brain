// The original's side of the lock tests: saves `<prefix><n>=<n>` to one `.env`, `count` times,
// and prints what each save did. Run by `tests/interop.rs`.
import { ENV_SAVE_LOCK, persistSetup } from "../../../src/common/setup-env-persistence.js";

const [envPath, prefix, count, timeoutMs] = process.argv.slice(2);
ENV_SAVE_LOCK.timeoutMs = Number(timeoutMs);

process.stdout.write("ready\n");
// Waits for the word, so that both sides start together.
await new Promise((resolve) => process.stdin.once("data", resolve));
process.stdin.destroy();
for (let i = 0; i < Number(count); i += 1) {
  try {
    await persistSetup(envPath!, [`${prefix}${i}=${i}`], { ownedKeys: [] });
    process.stdout.write("saved\n");
  } catch (error) {
    process.stdout.write(`refused ${(error as Error).message}\n`);
  }
}
