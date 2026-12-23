/**
 * A model that keeps answering nothing is demoted from the brain-wide global
 * default, so new chats stop hanging on it. Beside provider-manager.ts, which
 * may not grow.
 */

import { getLogger } from "../../../utils/logger.js";
import type { ProviderPreferenceStore } from "../provider-preferences.js";
import { canonicalizeProviderName, toBareModelId } from "../provider-identity.js";

/** First-response timeouts for one (provider, model) before it is auto-demoted
 *  from the brain-wide global default. Small so a dead model self-heals quickly,
 *  but >1 so a single transient blip doesn't demote a good model. */
const MODEL_UNRESPONSIVE_DEMOTE_THRESHOLD = 2;

export class UnresponsiveModels {
  /** Consecutive first-response timeout strikes per `provider::model`. */
  private readonly strikes = new Map<string, number>();

  constructor(
    private readonly preferences: ProviderPreferenceStore,
    private readonly globalKey: string,
  ) {}

  /**
   * Record that a (provider, model) attempt timed out with no first response. After
   * MODEL_UNRESPONSIVE_DEMOTE_THRESHOLD strikes, if that model is the brain-wide global
   * default AND was auto-selected (strada-preference-bias, not a deliberate hard pin),
   * demote it: clear the global default so new chats fall back to the provider's own
   * default model. A dead model thus self-heals instead of hanging every new chat.
   */
  unresponsive(providerName: string, model: string): void {
    if (!model) return;
    const canonical = canonicalizeProviderName(providerName) ?? providerName.trim().toLowerCase();
    const key = `${canonical}::${model}`;
    const strikes = (this.strikes.get(key) ?? 0) + 1;
    this.strikes.set(key, strikes);
    if (strikes < MODEL_UNRESPONSIVE_DEMOTE_THRESHOLD) return;

    const globalPref = this.preferences.get(this.globalKey);
    const matchesGlobalDefault = globalPref
      && globalPref.selectionMode === "strada-preference-bias"
      && (canonicalizeProviderName(globalPref.providerName) ?? globalPref.providerName) === canonical
      // Model match, OR a provider-only default (no explicit model): in that
      // case the chain only ever runs the provider's DEFAULT model, so the model that
      // just timed out IS that default — demote the provider-only default too.
      // Compare BARE-vs-BARE: the chain reports bare runtime ids (e.g. OpenCode's
      // `qwen3.6-plus`) while the preference stores the namespaced form
      // (`opencode/qwen3.6-plus`); strict equality would silently never fire.
      && (toBareModelId(globalPref.model) === toBareModelId(model) || !globalPref.model);
    if (matchesGlobalDefault) {
      this.preferences.delete(this.globalKey);
      this.strikes.delete(key);
      getLogger().warn("Auto-demoted an unresponsive model from the global default", {
        providerName: canonical,
        model,
        strikes,
        hint: "New chats fall back to the provider's default model; set a different model to re-pin.",
      });
    }
  }

  /** Clear a model's unresponsive streak after a successful attempt. */
  responsive(providerName: string, model: string): void {
    if (!model) return;
    const canonical = canonicalizeProviderName(providerName) ?? providerName.trim().toLowerCase();
    this.strikes.delete(`${canonical}::${model}`);
  }
}
