import { live, Router } from "../../shared.js";

export class UnityEditorRouter extends Router {
  constructor(options) {
    super(options);
    live.router = this;
  }
}
