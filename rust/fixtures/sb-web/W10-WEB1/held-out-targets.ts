// The one scenario of held-out.ts whose answer is the system's own: `GET /..\x` leaves the static
// folder on Windows and is a file name elsewhere.
import { scenarios as all } from "./held-out.ts";

export const scenarios = all.filter((scenario) => scenario.name === "h targets");
