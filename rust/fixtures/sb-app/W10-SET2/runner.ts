// The recorded process: what `src/index.ts` does with the wizard, up to starting the app.
import { pathToFileURL } from "node:url";

const { runTerminalWizard } = await import(
  pathToFileURL(`${process.env.STRADA_INSTALL_ROOT}/src/core/terminal-wizard.ts`).href
);
const mode = process.env.SB_MODE || undefined;
try {
  const wizard = await runTerminalWizard({ mode });
  if (wizard) {
    console.log("<a web wizard came back>");
    await wizard.shutdown();
  }
} catch (error) {
  console.error(`<threw> ${(error as Error).message}`);
  process.exitCode = 2;
}
