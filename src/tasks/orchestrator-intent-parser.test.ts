import { describe, it, expect } from "vitest";
import { parseRecoveryIntent } from "./orchestrator-intent-parser.js";

describe("parseRecoveryIntent", () => {
  it("detects direct Turkish retry phrase", () => {
    const r = parseRecoveryIntent({
      message: "Tekrar dene",
      hasPendingCheckpoint: true,
    });
    expect(r.kind).toBe("retry");
    expect(r.confidence).toBe(0.9);
  });

  it("detects direct English resume phrase", () => {
    const r = parseRecoveryIntent({
      message: "Please continue where you left off",
      hasPendingCheckpoint: true,
    });
    expect(r.kind).toBe("resume");
    expect(r.confidence).toBe(0.9);
  });

  it("detects Turkish budget update with token count", () => {
    const r = parseRecoveryIntent({
      message: "Bütçeyi 500k arttırdım, devam et",
      hasPendingCheckpoint: true,
      lastCheckpointStage: "budget_exceeded",
    });
    expect(r.kind).toBe("update_budget");
    if (r.kind === "update_budget") {
      expect(r.tokenK).toBe(500);
      expect(r.confidence).toBeGreaterThanOrEqual(0.8);
    }
  });

  it("extracts budget from 'budget 500k' keyword+number", () => {
    const r = parseRecoveryIntent({
      message: "budget 500k",
      hasPendingCheckpoint: false,
    });
    expect(r.kind).toBe("update_budget");
    if (r.kind === "update_budget") {
      expect(r.tokenK).toBe(500);
    }
  });

  it("returns none for unrelated chit-chat", () => {
    const r = parseRecoveryIntent({
      message: "How's the weather today?",
      hasPendingCheckpoint: true,
    });
    expect(r.kind).toBe("none");
    expect(r.confidence).toBe(0);
  });

  it("requires pending checkpoint for weak Turkish 'devam'", () => {
    const withCp = parseRecoveryIntent({
      message: "şimdi devam konusu",
      hasPendingCheckpoint: true,
    });
    const withoutCp = parseRecoveryIntent({
      message: "şimdi devam konusu",
      hasPendingCheckpoint: false,
    });
    expect(withCp.kind).toBe("resume");
    expect(withCp.confidence).toBe(0.5);
    expect(withoutCp.kind).toBe("none");
  });

  it("treats contextual budget keyword + budget_exceeded checkpoint as weak budget intent", () => {
    const r = parseRecoveryIntent({
      message: "token limit yeterli",
      hasPendingCheckpoint: true,
      lastCheckpointStage: "budget_exceeded",
    });
    expect(r.kind).toBe("update_budget");
    expect(r.confidence).toBe(0.5);
  });

  it("budget-update outranks retry when both appear", () => {
    const r = parseRecoveryIntent({
      message: "I raised the budget, try again",
      hasPendingCheckpoint: true,
      lastCheckpointStage: "budget_exceeded",
    });
    expect(r.kind).toBe("update_budget");
  });

  it("diacritic-stripped match: 'butceyi arttirdim'", () => {
    const r = parseRecoveryIntent({
      message: "butceyi arttirdim",
      hasPendingCheckpoint: true,
    });
    expect(r.kind).toBe("update_budget");
    expect(r.confidence).toBeGreaterThanOrEqual(0.8);
  });

  it("empty string returns none", () => {
    const r = parseRecoveryIntent({
      message: "   ",
      hasPendingCheckpoint: true,
    });
    expect(r.kind).toBe("none");
  });
});

// A recovery word inside a new request resumed an old checkpoint and dropped the request.
describe("a message that says more than 'go on' is not a recovery request", () => {
  const actsOn = (message: string): boolean => {
    const intent = parseRecoveryIntent({ message, hasPendingCheckpoint: true, lastCheckpointStage: "budget_exceeded" });
    return intent.kind !== "none" && intent.confidence >= 0.8;
  };

  it.each([
    "Add a Continue button to the invoice page",
    "Add a Try Again button to the error screen",
    "The export dialog needs a resume option",
    "Do not continue",
    "devam etme",
    "don't retry it, start something else",
    "Rerun the import whenever the file changes",
    "Fiyat tablosuna 'devam et' düğmesi ekle",
    "Add a limit of 5k rows to the export",
    "Show the raised budget in the report header",
  ])("leaves %j alone", (message) => {
    expect(actsOn(message)).toBe(false);
  });

  it.each([
    "continue",
    "Please continue.",
    "resume the task",
    "try again please",
    "tekrar dene",
    "Devam et lütfen!",
    "kaldığın yerden devam et",
    "DEVAM EDELİM",
    "I've raised the budget, keep going",
    "limiti yükselttim, devam et",
    "budget 500k",
  ])("still acts on %j", (message) => {
    expect(actsOn(message)).toBe(true);
  });
});

describe("the politeness around 'go on' does not make it a new request", () => {
  const confidence = (message: string): number =>
    parseRecoveryIntent({ message, hasPendingCheckpoint: true, lastCheckpointStage: "budget_exceeded" }).confidence;

  it.each([
    "can you continue?",
    "could you try again?",
    "would you resume the task, thanks",
    "just continue",
    "continue right now",
    "go ahead and continue",
    "hemen devam et",
    "tekrar deneyin",
    "devam edin lütfen",
  ])("acts on %j", (message) => {
    expect(confidence(message)).toBeGreaterThanOrEqual(0.8);
  });

  it.each(["you can't retry it", "can you add a continue button", "just don't continue"])(
    "still leaves %j alone",
    (message) => {
      expect(confidence(message)).toBeLessThan(0.8);
    },
  );
});

// Ordinary ways of saying "go on" beside a pending checkpoint. A phrase that
// falls below the action threshold is submitted as a new task of that sentence.
describe("ways of saying go on", () => {
  const goesOn = (message: string, stage = "provider_failed"): boolean => {
    const r = parseRecoveryIntent({ message, hasPendingCheckpoint: true, lastCheckpointStage: stage });
    if (r.confidence < 0.8) return false;
    return r.kind === "retry" || r.kind === "resume" || (r.kind === "update_budget" && (r.andContinue === true || r.tokenK !== undefined));
  };
  const inEitherStage = (message: string) => [goesOn(message), goesOn(message, "budget_exceeded")];

  it.each([
    "I added credits, try again", "I fixed the API key, try again", "I topped up the balance, continue",
    "I've renewed the subscription, retry it", "fixed the connection, try again", "we added more credits, keep going",
    "I sorted out the quota, resume", "I increased the limit, continue", "I raised the budget, try again",
    "anahtarı düzelttim tekrar dene", "krediyi yükledim devam et", "kotayı yeniledim tekrar dene",
    "interneti düzelttim, kaldığın yerden devam et", "API anahtarını değiştirdim devam et",
  ])("after saying what was repaired: %j", (message) => {
    expect(inEitherStage(message)).toEqual([true, true]);
  });

  it.each([
    "bütçeyi artırdım devam et", "bütçeyi arttırdım devam et", "limiti artırdım tekrar dene", "limiti arttırdım, devam edelim",
    "butceyi artirdim, devam",
  ])("after a budget report with no figure, in either spelling: %j", (message) => {
    expect(inEitherStage(message)).toEqual([true, true]);
  });

  it.each([
    "continue with the task", "continue working", "continue the work", "please continue working on it",
    "continue from where you stopped", "resume where you stopped", "continue with that", "carry on with the work",
    "continue the job", "resume from where it stopped", "continue the previous task",
    "göreve devam et", "işe devam et", "çalışmaya devam et", "durduğun yerden devam et",
  ])("naming the work already under way: %j", (message) => {
    expect(inEitherStage(message)).toEqual([true, true]);
  });

  it.each([
    "sure, continue", "great, continue", "alright, keep going", "perfect, carry on", "yeah try again", "cool, resume",
    "nice, continue please", "go on, continue", "let's continue", "you can continue now",
    "peki devam et", "harika devam et", "süper, devam edelim", "güzel, tekrar dene", "olur devam et", "devam et bakalım",
  ])("after an acknowledgement: %j", (message) => {
    expect(inEitherStage(message)).toEqual([true, true]);
  });

  it.each([
    "I didn't fix the key, do not retry", "I changed the key colour, continue the footer",
    "I added a token counter, continue the sidebar", "I fixed the login bug, try the signup flow again",
    "continue working on the export feature", "continue with the settings page", "great, now add dark mode",
    "sure, but first add a logout button", "increase the limit and continue the report page",
    "göreve yeni bir buton ekle", "bütçe sayfasına devam et butonu ekle", "I added a credits screen, make it scroll",
  ])("but a request of its own stays one: %j", (message) => {
    expect(inEitherStage(message)).toEqual([false, false]);
  });

  it("a budget report that does not ask to go on resumes nothing", () => {
    expect(inEitherStage("bütçeyi artırdım")).toEqual([false, false]);
  });
});
