import { vi } from "vitest";

vi.mock("../../../../src/agents/providers/deepseek.js", async (original) =>
  (await import("../../../../src/tests/helpers/golden-run-edges.js")).scriptedSeat(original, "DeepSeekProvider", "deepseek"));
vi.mock("../../../../src/agents/providers/kimi.js", async (original) =>
  (await import("../../../../src/tests/helpers/golden-run-edges.js")).scriptedSeat(original, "KimiProvider", "kimi"));
vi.mock("../../../../src/agents/providers/groq.js", async (original) =>
  (await import("../../../../src/tests/helpers/golden-run-edges.js")).scriptedSeat(original, "GroqProvider", "groq"));
vi.mock("../../../../src/core/bootstrap-channels.js", async (original) =>
  (await import("../../../../src/tests/helpers/golden-run-edges.js")).scriptedChannels(original));
vi.mock("../../../../src/vault/framework-vault-targets.js", async (original) =>
  (await import("../../../../src/tests/helpers/golden-run-edges.js")).noFrameworkVaultTargets(original));

import { heldout } from "./heldout-runs.js";

heldout(true);
