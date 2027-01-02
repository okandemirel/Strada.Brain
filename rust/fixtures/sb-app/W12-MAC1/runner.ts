// The recorded process: what `src/index.ts` does with the wizard, the launcher's menu and the
// terminal channel, as `SB_MODE` says. Nothing is awaited at the top, as there.
import { existsSync } from "node:fs";
import { pathToFileURL } from "node:url";

const load = (path: string) =>
  import(pathToFileURL(`${process.env.STRADA_INSTALL_ROOT}/src/${path}`).href);

async function setup(mode: string | undefined): Promise<void> {
  const { runTerminalWizard } = await load("core/terminal-wizard.ts");
  const wizard = await runTerminalWizard({ mode });
  if (wizard) {
    console.log("<a web wizard came back>");
    await wizard.shutdown();
  }
}

async function chat(): Promise<void> {
  const { CLIChannel } = await load("channels/cli/repl.ts");
  const channel = new CLIChannel();
  setInterval(() => {}, 1000);
  process.on("SIGINT", async () => {
    console.log("<SIGINT>");
    await channel.disconnect();
    process.exit(0);
  });
  channel.onMessage(async ({ text }: { text: string }) => {
    if (text === "later") {
      while (!existsSync(`${process.env.HOME}/go`)) await new Promise((go) => setTimeout(go, 5));
    }
    if (text === "ask") {
      const options = ["red", "green"];
      text = await channel.requestConfirmation({ chatId: "cli-local", question: "Which?", options });
    }
    await channel.sendText("cli-local", `heard ${text}`);
  });
  await channel.connect();
}

async function menu(): Promise<void> {
  const { promptLauncherAction } = await load("core/launcher.ts");
  const action = await promptLauncherAction({ defaultChannel: "web", webPort: 3000, dashboardPort: 3100 });
  console.log(`<${action.kind} ${action.channelType ?? ""}>`);
  if (action.channelType === "cli") await chat();
}

const mode = process.env.SB_MODE;
const run = mode === "chat" ? chat() : mode === "menu" ? menu() : setup(mode || undefined);
run.catch((error: Error) => {
  console.error(`<threw> ${error.message}`);
  process.exitCode = 2;
});
