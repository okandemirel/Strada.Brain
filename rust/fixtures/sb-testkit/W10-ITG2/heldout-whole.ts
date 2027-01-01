import { vi } from "vitest";

vi.mock("../../../../src/agents/providers/provider-registry.js", async (original) =>
  (await import("../../../../src/tests/helpers/golden-run-edges.js")).scriptedProviderRegistry(original));
vi.mock("../../../../src/core/bootstrap-channels.js", async (original) =>
  (await import("../../../../src/tests/helpers/golden-run-edges.js")).scriptedChannels(original));
vi.mock("../../../../src/vault/framework-vault-targets.js", async (original) =>
  (await import("../../../../src/tests/helpers/golden-run-edges.js")).noFrameworkVaultTargets(original));

import { heldout } from "./heldout-runs.js";

heldout(false);
