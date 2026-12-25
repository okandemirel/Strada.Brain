import { live, Manager, trace, world } from "../../shared.js";

export const BridgeManager = {
  fromConfig(config) {
    trace("fromConfig", config);
    return world.noManager ? undefined : (live.manager = new Manager());
  },
};
