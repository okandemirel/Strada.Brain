/**
 * Command Detector Tests (Phase 16-01)
 *
 * Tests for /goal command detection:
 * - detectCommand("/goal build a REST API") returns goal command with args
 * - detectCommand("/hedef REST API olustur") returns goal command (Turkish)
 * - detectCommand("/goal list") returns goal command with "list" arg
 * - detectCommand("/goal cancel task_abc123") returns goal command with cancel args
 * - detectCommand("/goal") returns goal command with empty args
 * - detectCommand("build me a website") returns task_request (not intercepted)
 */

import { describe, it, expect } from "vitest";
import { detectCommand } from "./command-detector.js";

describe("detectCommand /goal", () => {
  it('"/goal build a REST API" returns goal command with args', () => {
    const result = detectCommand("/goal build a REST API");
    expect(result).toEqual({
      type: "command",
      command: "goal",
      args: ["build", "a", "REST", "API"],
    });
  });

  it('"/hedef REST API olustur" returns goal command (Turkish)', () => {
    const result = detectCommand("/hedef REST API olustur");
    expect(result).toEqual({
      type: "command",
      command: "goal",
      args: ["REST", "API", "olustur"],
    });
  });

  it('"/goal list" returns goal command with list arg', () => {
    const result = detectCommand("/goal list");
    expect(result).toEqual({
      type: "command",
      command: "goal",
      args: ["list"],
    });
  });

  it('"/goal cancel task_abc123" returns goal command with cancel args', () => {
    const result = detectCommand("/goal cancel task_abc123");
    expect(result).toEqual({
      type: "command",
      command: "goal",
      args: ["cancel", "task_abc123"],
    });
  });

  it('"/goal" returns goal command with empty args', () => {
    const result = detectCommand("/goal");
    expect(result).toEqual({
      type: "command",
      command: "goal",
      args: [],
    });
  });

  it('"build me a website" returns task_request (not intercepted as /goal)', () => {
    const result = detectCommand("build me a website");
    expect(result).toEqual({
      type: "task_request",
      prompt: "build me a website",
    });
  });
});

describe("detectCommand /autonomous", () => {
  it('"/autonomous on" returns autonomous command with on arg', () => {
    const result = detectCommand("/autonomous on");
    expect(result).toEqual({
      type: "command",
      command: "autonomous",
      args: ["on"],
    });
  });

  it('"/autonomous off" returns autonomous command with off arg', () => {
    const result = detectCommand("/autonomous off");
    expect(result).toEqual({
      type: "command",
      command: "autonomous",
      args: ["off"],
    });
  });

  it('"/autonomous" with no args returns autonomous command (status)', () => {
    const result = detectCommand("/autonomous");
    expect(result).toEqual({
      type: "command",
      command: "autonomous",
      args: [],
    });
  });

  it('"/autonomous on 48" returns autonomous command with on and duration args', () => {
    const result = detectCommand("/autonomous on 48");
    expect(result).toEqual({
      type: "command",
      command: "autonomous",
      args: ["on", "48"],
    });
  });

  it('"/otonom on" returns autonomous command (Turkish alias)', () => {
    const result = detectCommand("/otonom on");
    expect(result).toEqual({
      type: "command",
      command: "autonomous",
      args: ["on"],
    });
  });

  it('"/autonomy off" returns autonomous command (alias)', () => {
    const result = detectCommand("/autonomy off");
    expect(result).toEqual({
      type: "command",
      command: "autonomous",
      args: ["off"],
    });
  });

  it('"/otonomi" returns autonomous command (Turkish alias, no args)', () => {
    const result = detectCommand("/otonomi");
    expect(result).toEqual({
      type: "command",
      command: "autonomous",
      args: [],
    });
  });
});

describe("detectCommand existing commands still work", () => {
  it("/status returns status command", () => {
    const result = detectCommand("/status");
    expect(result).toEqual({
      type: "command",
      command: "status",
      args: [],
    });
  });

  it("/cancel returns cancel command", () => {
    const result = detectCommand("/cancel");
    expect(result).toEqual({
      type: "command",
      command: "cancel",
      args: [],
    });
  });

  it("/routing info returns routing command with info arg", () => {
    const result = detectCommand("/routing info");
    expect(result).toEqual({
      type: "command",
      command: "routing",
      args: ["info"],
    });
  });

  it("/yonlendirme info returns routing command with info arg", () => {
    const result = detectCommand("/yonlendirme info");
    expect(result).toEqual({
      type: "command",
      command: "routing",
      args: ["info"],
    });
  });
});

describe("detectCommand /vault", () => {
  it('"/vault init /tmp/project" returns vault command with args', () => {
    const result = detectCommand("/vault init /tmp/project");
    expect(result).toEqual({
      type: "command",
      command: "vault",
      args: ["init", "/tmp/project"],
    });
  });

  it('"/vault sync" returns vault command with no vaultId requirement', () => {
    const result = detectCommand("/vault sync");
    expect(result).toEqual({
      type: "command",
      command: "vault",
      args: ["sync"],
    });
  });
});

describe("detectCommand /run", () => {
  it('"/run dotnet build" returns run command with the command as args', () => {
    const result = detectCommand("/run dotnet build");
    expect(result).toEqual({
      type: "command",
      command: "run",
      args: ["dotnet", "build"],
    });
  });

  it('"/calistir git status" returns run command (Turkish alias)', () => {
    const result = detectCommand("/calistir git status");
    expect(result).toEqual({
      type: "command",
      command: "run",
      args: ["git", "status"],
    });
  });

  it('"/run" with no args returns run command with empty args', () => {
    const result = detectCommand("/run");
    expect(result).toEqual({
      type: "command",
      command: "run",
      args: [],
    });
  });
});

describe("detectCommand build commands (2026-09-09)", () => {
  it.each([
    ["/campaign", "campaign", []],
    ["/kampanya", "campaign", []],
    ["/campaign revive", "campaign", ["revive"]],
    ["/inşa", "campaign", []],
    ["/measure", "measure", []],
    ["/ölç", "measure", []],
    ["/olc", "measure", []],
    ["/guardian", "guardian", []],
    ["/bekçi", "guardian", []],
  ])("%s → %s", (text, command, args) => {
    expect(detectCommand(text)).toEqual({ type: "command", command, args });
  });
});

// "cancel it…" or "devam et…" at the start of a sentence is not the command.
describe("an action phrase is a command only when it is the whole message", () => {
  it.each([
    "iptal etme",
    "cancel items that are older than a week",
    "cancel it only if the build fails",
    "duraklatma menüsü ekle",
    "pause items in the queue should be grey",
    "devam etme",
    "devam et, sonra menüye bir düğme ekle",
    "resume tasks page needs a filter",
  ])("treats %j as a request", (text) => {
    expect(detectCommand(text).type).toBe("task_request");
  });

  it.each([
    ["iptal et", "cancel", []],
    ["İptal et lütfen.", "cancel", []],
    ["cancel it", "cancel", []],
    ["cancel task_1a2b3c4d", "cancel", ["task_1a2b3c4d"]],
    ["pause task", "pause", []],
    ["duraklat", "pause", []],
    ["devam et", "resume", []],
    ["devam et.", "resume", []],
    ["devam et task_1a2b3c4d", "resume", ["task_1a2b3c4d"]],
    ["resume task task_1a2b3c4d", "resume", ["task_1a2b3c4d"]],
  ])("still reads %j as a command", (text, command, args) => {
    expect(detectCommand(text)).toEqual({ type: "command", command, args });
  });
});

// A stop that carries "now" or a polite "please" is still a stop, not new work.
describe("an action phrase may carry urgency or politeness", () => {
  it.each([
    ["cancel it now", "cancel"],
    ["cancel it, please", "cancel"],
    ["cancel task right now!", "cancel"],
    ["iptal et hemen", "cancel"],
    ["iptal et, lütfen", "cancel"],
    ["pause it now please", "pause"],
    ["duraklat şimdi", "pause"],
    ["devam et hemen", "resume"],
  ])("reads %j as the command", (text, command) => {
    expect(detectCommand(text)).toEqual({ type: "command", command, args: [] });
  });
});

// A stop that names the task, or thanks, is still a stop: queued as new work it
// leaves the running task running and says nothing.
describe("a stop may name the task it stops", () => {
  it.each([
    "iptal et görevi", "iptal et bunu", "iptal et artık", "iptal et şu görevi", "iptal et bu işi", "iptal et onu lütfen",
    "iptal et gorevi", "iptal et, teşekkürler", "iptal et şimdilik",
    "cancel it thanks", "cancel it, thank you", "cancel this", "cancel that task", "cancel the task, please",
    "cancel the current task for now", "cancel it for now, thanks",
    "cancel it. thanks", "iptal et. teşekkürler", "cancel it! thank you",
  ])("reads %j as cancel", (text) => {
    expect(detectCommand(text)).toEqual({ type: "command", command: "cancel", args: [] });
  });

  it.each(["duraklat bunu", "duraklat şu görevi", "pause it for now", "pause this task", "pause that, thanks"])(
    "reads %j as pause",
    (text) => {
      expect(detectCommand(text)).toEqual({ type: "command", command: "pause", args: [] });
    },
  );

  it("keeps the task id named after those words", () => {
    expect(detectCommand("iptal et görevi task_1a2b3c4d")).toEqual({ type: "command", command: "cancel", args: ["task_1a2b3c4d"] });
  });

  it.each([
    "iptal et butonu ekle", "iptal et bunu ve yenisini yaz", "iptal et görevi listesinden sil",
    "cancel the task list feature", "cancel this order when the cart is empty", "cancel that subscription",
    "pause this menu while the dialog is open", "cancel it. add a logout button", "iptal et. sonra menüyü yaz", "thanks, cancel button is broken", "cancel task_1a2b3c4d task_5e6f7a8b",
  ])("but treats %j as a request", (text) => {
    expect(detectCommand(text).type).toBe("task_request");
  });
});
