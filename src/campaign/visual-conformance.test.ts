import { describe, expect, it, vi, afterEach } from "vitest";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, utimesSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import {
  extractLookDescription,
  judgeVisualConformance,
  renderVisualConformance,
  selectGameplayFrame, artDirectionText, frameMediaType, MAX_VISION_FRAME_BYTES } from "./visual-conformance.js";
import { FILE_MTIME_TOLERANCE_MS } from "./file-freshness.js";

const dirs: string[] = [];
function tmp(): string { const d = mkdtempSync(join(tmpdir(), "vc-")); dirs.push(d); return d; }
afterEach(() => { for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true }); });

describe("look description", () => {
  it("a Markdown '## Art Direction' section is prose, not a contents listing (Codex 2026-09-11 B#23)", () => {
    const gdd = [
      "# Game", "## 1. Overview", "Some overview text.", "",
      "## Art Direction", "### Light", "One cold sun low on the left; every shadow is a flat band of grey-blue ink.",
      "### Lines", "No outlines anywhere: edges come only from the facets of the low-poly cliffs and climbers.",
      "### Accent", "Rust is the only accent colour, and only ropes and anchors carry it.",
    ].join("\n");
    const look = extractLookDescription(gdd);
    expect(look.found).toBe(true);
    expect(look.text).toContain("One cold sun");
    expect(look.text).not.toContain("### Light");
  });

  it("takes the art-direction PROSE, never the table of contents", () => {
    // A contents page lists the look heading before the section itself; both
    // lines match the same heading, and only the later one has prose under it.
    const gdd = [
      "Table of contents",
      "31. The climb",
      "32. Ropes and anchors",
      "33. Look and feel",
      "34. Weather",
      "35. Route editor",
      ...Array.from({ length: 40 }, (_, i) => `filler line ${i}`),
      "33. Look and feel",
      "Ink-wash woodblock print: matte low-poly cliffs lit by a single cold sun, ",
      "a grey-blue palette with one rust accent kept for ropes and anchors, and angular ",
      "low-poly climbers with no outlines, drawn as if cut into the same block as the rock.",
    ].join("\n");

    const look = extractLookDescription(gdd);
    expect(look.found).toBe(true);
    expect(look.text).toContain("matte low-poly cliffs");
    expect(look.text).not.toContain("Weather");
  });

  it("says what is missing rather than guessing", () => {
    expect(extractLookDescription("# GDD\nNo art section here.").found).toBe(false);
    expect(extractLookDescription("").reason).toContain("empty");
  });
});

describe("frame selection", () => {
  it("takes the newest frame from this sprint's own run, under Recordings only", () => {
    const root = tmp();
    mkdirSync(join(root, "Recordings"), { recursive: true });
    mkdirSync(join(root, "Assets", "Art", "Prerendered"), { recursive: true });
    const old = join(root, "Recordings", "old.png");
    const fresh = join(root, "Recordings", "fresh.png");
    const art = join(root, "Assets", "Art", "Prerendered", "hero.png");
    for (const f of [old, fresh, art]) writeFileSync(f, "x".repeat(2048));
    const sprintStart = Date.now() - 60_000;
    utimesSync(old, new Date(sprintStart - 600_000), new Date(sprintStart - 600_000));

    const picked = selectGameplayFrame(root, sprintStart);
    expect(picked.path).toBe(fresh);
    expect(picked.path).not.toContain("Prerendered");
  });

  it("a frame whose mtime reads one kernel tick before the sprint start is this sprint's (X-7)", () => {
    // Zero tolerance dropped a frame written right after the sprint began: its
    // coarse-clock mtime reads a few ms older than Date.now() on Linux.
    const root = tmp();
    mkdirSync(join(root, "Recordings"), { recursive: true });
    const frame = join(root, "Recordings", "frame.png");
    writeFileSync(frame, "x".repeat(2048));
    const sprintStart = Date.now();
    const oneTickEarlier = new Date(sprintStart - 10);
    utimesSync(frame, oneTickEarlier, oneTickEarlier);
    expect(selectGameplayFrame(root, sprintStart).path).toBe(frame);
    const earlier = new Date(sprintStart - FILE_MTIME_TOLERANCE_MS - 20);
    utimesSync(frame, earlier, earlier);
    expect(selectGameplayFrame(root, sprintStart).reason).toContain("captured during this sprint");
  });

  it("never picks a device screenshot: after a crash it shows the home screen", () => {
    const root = tmp();
    mkdirSync(join(root, "Recordings", "device-install", "android"), { recursive: true });
    mkdirSync(join(root, "Recordings", "playthrough"), { recursive: true });
    const frame = join(root, "Recordings", "playthrough", "frame.png");
    const device = join(root, "Recordings", "device-install", "android", "screen.png");
    writeFileSync(frame, "x".repeat(2048));
    writeFileSync(device, "x".repeat(2048));
    const sprintStart = Date.now() - 60_000;
    utimesSync(frame, new Date(sprintStart + 1_000), new Date(sprintStart + 1_000));
    expect(selectGameplayFrame(root, sprintStart).path).toBe(frame);
  });

  it("says so when this sprint captured nothing", () => {
    const root = tmp();
    mkdirSync(join(root, "Recordings"), { recursive: true });
    const stale = join(root, "Recordings", "stale.png");
    writeFileSync(stale, "x");
    utimesSync(stale, new Date(Date.now() - 86_400_000), new Date(Date.now() - 86_400_000));

    expect(selectGameplayFrame(root, Date.now() - 1000).reason).toContain("captured during this sprint");
  });
});

describe("the judgement", () => {
  const look = { found: true, text: "ink-wash cliffs in grey-blue and angular low-poly climbers on a rust rope" };

  it("asks the provider and reports its one-line answer", async () => {
    const root = tmp();
    const frame = join(root, "f.png");
    writeFileSync(frame, "x".repeat(64));
    const chat = vi.fn(async () => ({ text: "No — the frame shows an empty sky with one debug label and no cliffs." }));

    const result = await judgeVisualConformance({
      look, frame: { path: frame },
      visionProvider: { provider: { chat, capabilities: { vision: true } } as never, name: "claude" },
    });

    expect(result.status).toBe("checked");
    expect(result.detail).toContain("empty sky");
    expect(renderVisualConformance(result, { path: frame })).toContain("claude");
  });

  it("declares a JPEG frame as image/jpeg, by its bytes (CMP-18)", async () => {
    const root = tmp();
    const frame = join(root, "f.jpg");
    writeFileSync(frame, Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46]));
    const chat = vi.fn(async (_system: string, _messages: unknown) => ({ text: "Cliffs, as described.\nMATCH: yes" }));
    await judgeVisualConformance({
      look, frame: { path: frame },
      visionProvider: { provider: { chat, capabilities: { vision: true } } as never, name: "claude" },
    });
    const sent = JSON.stringify(chat.mock.calls[0]![1]);
    expect(sent).toContain('"media_type":"image/jpeg"');
    // The bytes decide over a misleading name; the name decides when there are no bytes.
    expect(frameMediaType("frame.png", Buffer.from([0xff, 0xd8, 0xff]))).toBe("image/jpeg");
    expect(frameMediaType("frame.jpeg")).toBe("image/jpeg");
    expect(frameMediaType("frame.png", Buffer.from([0x89, 0x50, 0x4e, 0x47]))).toBe("image/png");
  });

  it("a frame over the provider's image limit is not sent, and says so by its size (CMP-18)", async () => {
    const root = tmp();
    const frame = join(root, "huge.png");
    const limit = 5 * 1024 * 1024; // Anthropic's per-image limit
    const bytes = Buffer.alloc(limit + 1);
    bytes.set([0x89, 0x50, 0x4e, 0x47]);
    writeFileSync(frame, bytes);
    const chat = vi.fn(async () => ({ text: "Cliffs.\nMATCH: yes" }));
    const result = await judgeVisualConformance({
      look, frame: { path: frame },
      visionProvider: { provider: { chat, capabilities: { vision: true } } as never, name: "claude" },
    });
    expect(chat).not.toHaveBeenCalled();
    expect(result.status).toBe("not-checked");
    expect(result.reason).toBe("frame-too-large");
    expect(result.detail).toContain("MB");
    expect(MAX_VISION_FRAME_BYTES).toBe(limit);
    // Guard: a frame at the limit is still asked about.
    writeFileSync(frame, bytes.subarray(0, limit));
    expect((await judgeVisualConformance({
      look, frame: { path: frame },
      visionProvider: { provider: { chat, capabilities: { vision: true } } as never, name: "claude" },
    })).status).toBe("checked");
  });

  it("reads the MATCH line as the verdict and renders it; no line, no verdict (2026-09-10)", async () => {
    const root = tmp();
    const frame = join(root, "f.png");
    writeFileSync(frame, "x".repeat(64));
    const no = await judgeVisualConformance({
      look, frame: { path: frame },
      visionProvider: { provider: { chat: vi.fn(async () => ({ text: "The frame shows an empty sky, no climbers.\nMATCH: no" })), capabilities: { vision: true } } as never, name: "claude" },
    });
    expect(no).toMatchObject({ status: "checked", matches: false, detail: "The frame shows an empty sky, no climbers." });
    expect(renderVisualConformance(no, { path: frame })).toContain("NO MATCH — The frame shows an empty sky");
    const yes = await judgeVisualConformance({
      look, frame: { path: frame },
      visionProvider: { provider: { chat: vi.fn(async () => ({ text: "MATCH: yes\nLow-poly climbers on a grey-blue cliff, as described." })), capabilities: { vision: true } } as never, name: "claude" },
    });
    expect(yes).toMatchObject({ status: "checked", matches: true, detail: "Low-poly climbers on a grey-blue cliff, as described." });
    const none = await judgeVisualConformance({
      look, frame: { path: frame },
      visionProvider: { provider: { chat: vi.fn(async () => ({ text: "Looks about right." })), capabilities: { vision: true } } as never, name: "claude" },
    });
    expect(none.matches).toBeUndefined();
  });

  it("NEVER passes silently when there is no vision provider", async () => {
    const root = tmp();
    const frame = join(root, "f.png");
    writeFileSync(frame, "x");
    const result = await judgeVisualConformance({ look, frame: { path: frame }, visionProvider: null });
    expect(result.status).toBe("not-checked");
    expect(result.detail).toContain("no configured provider reports vision");
    expect(renderVisualConformance(result, {})).toContain("⚠️");
  });

  it("reports a provider failure as not-checked, not as a pass", async () => {
    const root = tmp();
    const frame = join(root, "f.png");
    writeFileSync(frame, "x");
    const chat = vi.fn(async () => { throw new Error("429 rate limited"); });
    const result = await judgeVisualConformance({
      look, frame: { path: frame },
      visionProvider: { provider: { chat, capabilities: { vision: true } } as never, name: "openai" },
    });
    expect(result.status).toBe("not-checked");
    expect(result.detail).toContain("429");
  });
});

describe("the art direction a gate judges against (Codex 2026-09-11 F#3, H#13)", () => {
  it("extracts a SHORT explicit brief instead of falling back to the whole document", () => {
    const gdd = "## Art Direction\nMinimalist flat geometric art: use solid colored squares.\n";
    const look = extractLookDescription(gdd);
    // 57 characters, and it says everything the gate needs.
    expect(look.found).toBe(true);
    expect(look.text).toContain("solid colored squares");
    expect(artDirectionText(look, gdd)).toBe(look.text);
    // A section long enough for the ordinary floor still wins too.
    const long = `## Art Direction\n${"Hand-painted watercolour backdrops with visible brush texture, warm ochre and teal, soft edges everywhere and no hard outlines. ".repeat(3)}\n`;
    const found = extractLookDescription(long);
    expect(found.found).toBe(true);
    expect(artDirectionText(found, long)).toBe(found.text);
    expect(artDirectionText(undefined, undefined)).toBeUndefined();
  });

  it("stops at the next heading, keeps a one-word brief, and ignores generic verbs (Codex 2026-09-11 I#10)", () => {
    // The art section came FIRST and its body ran past "## Gameplay".
    const artFirst = [
      "## Art Direction",
      "Rich hand-painted watercolor environments and detailed painted characters.",
      "## Gameplay",
      "Solve geometric puzzles.",
    ].join("\n");
    const look = extractLookDescription(artFirst);
    expect(look.found).toBe(true);
    expect(look.text).not.toContain("geometric puzzles");

    // An EMPTY art section does not swallow the next heading's content
    // (Codex 2026-09-11 J#22).
    const empty = ["## Art Direction", "## Gameplay", "Solve geometric puzzles."].join("\n");
    const emptyLook = extractLookDescription(empty);
    expect(emptyLook.text ?? "").not.toContain("geometric puzzles");
    expect(artDirectionText(emptyLook, empty)).toBeUndefined();

    // A PARENT heading ends the section too, not only a sibling.
    const parent = "## Art Direction\n### Palette\nWarm ochre everywhere.\n# Part Two\nSolve geometric puzzles.";
    const parentLook = extractLookDescription(parent);
    expect(parentLook.text ?? "").toContain("Warm ochre");
    expect(parentLook.text ?? "").not.toContain("geometric puzzles");

    // "## Art Direction / Monochrome." is a complete brief.
    const oneWord = "## Art Direction\nMonochrome.\n";
    const mono = extractLookDescription(oneWord);
    expect(mono.found).toBe(true);
    expect(mono.text).toContain("Monochrome");

    // "look" is a gameplay verb, not evidence of art direction.
    const gameplayLook = "Players look for geometric clues. Levels are timed.";
    expect(artDirectionText(extractLookDescription(gameplayLook), gameplayLook)).toBeUndefined();
    const both = "Players look for geometric clues. Use richly painted watercolor environments.";
    const text = artDirectionText(extractLookDescription(both), both)!;
    expect(text).toContain("watercolor");
    expect(text).not.toContain("geometric clues");
  });

  it("a numbered heading, a subheading-only body and an inline brief (Codex 2026-09-11 K#11)", () => {
    // A NUMBERED heading ends the section too, empty body or not.
    const numbered = "1. ART DIRECTION\n2. GAMEPLAY\nSolve geometric puzzles.\nReach the exit.";
    const numberedLook = extractLookDescription(numbered);
    expect(numberedLook.text ?? "").not.toContain("geometric puzzles");
    expect(artDirectionText(numberedLook, numbered)).toBeUndefined();

    // A body of SUBHEADINGS is not a brief.
    const headingsOnly = "## Art Direction\n### Palette and references\n## Gameplay";
    const headingsLook = extractLookDescription(headingsOnly);
    expect(headingsLook.found).toBe(false);

    // …and a brief written INTO the heading is the brief.
    const inline = "## Art Direction: Richly painted watercolor environments.\n## Gameplay";
    const inlineLook = extractLookDescription(inline);
    expect(inlineLook.found).toBe(true);
    expect(inlineLook.text).toContain("watercolor");
  });

  it("never hands GAMEPLAY vocabulary to the style check (Codex 2026-09-11 H#13)", () => {
    // "Solve geometric puzzles." made asksForFlatArt true and waived the
    // placeholder-art refusal for a document asking for watercolour.
    const gdd = [
      "## Gameplay",
      "Solve geometric puzzles.",
      "## Art Direction",
      "Rich hand-painted watercolor environments and detailed painted characters.",
    ].join("\n");
    const look = extractLookDescription(gdd);
    expect(look.found).toBe(true);
    const text = artDirectionText(look, gdd)!;
    expect(text).toContain("watercolor");
    expect(text).not.toContain("geometric puzzles");

    // With NO art section at all, only the sentences about the LOOK speak.
    const noSection = "Solve geometric puzzles. Levels are procedurally generated.";
    expect(artDirectionText(extractLookDescription(noSection), noSection)).toBeUndefined();
    const inline = "Solve geometric puzzles. The art style is flat, minimal, solid colours only.";
    const inlineText = artDirectionText(extractLookDescription(inline), inline)!;
    expect(inlineText).toContain("flat, minimal");
    expect(inlineText).not.toContain("geometric puzzles");
  });
});

describe("what a brief is, and what a heading is (Codex 2026-09-11 L#15, L#16)", () => {
  it("a MIXED-CASE numbered heading ends the section too", () => {
    // "2. Gameplay" was not ALL CAPS, so the art section swallowed the
    // gameplay text and "geometric puzzles" became a request for flat art.
    const look = extractLookDescription("1. Art Direction\n2. Gameplay\nSolve geometric puzzles.\nReach the exit.");
    expect(look.found).toBe(false);
  });

  it("a numbered heading that opens with a non-ASCII capital ends the section too", () => {
    const look = extractLookDescription(
      "1. Art Direction\nHand-painted watercolour landscapes in soft pastel tones.\n2. Écrans\nLe menu principal affiche un bouton Jouer.",
    );
    expect(look.found).toBe(true);
    expect(look.text).toBe("Hand-painted watercolour landscapes in soft pastel tones.");
  });

  it("a horizontal rule is not substantive prose", () => {
    // "---" under "### Palette and references" counted as a body, so the
    // subheading was promoted into a brief nobody wrote.
    const look = extractLookDescription("## Art Direction\n### Palette and references\n---\n## Gameplay\nJump.");
    expect(look.found).toBe(false);
  });

  it("an ALL-CAPS instruction is an instruction, not a heading", () => {
    // The whole art direction was thrown away because it had no lower-case
    // letter in it.
    const text = artDirectionText(undefined, "MINIMALIST FLAT GEOMETRIC ART: USE SOLID COLORED SQUARES.");
    expect(text).toBeDefined();
    expect(text).toContain("SOLID COLORED SQUARES");
    // …while a numbered title with no sentence in it is still a heading.
    expect(artDirectionText(undefined, "1. ART DIRECTION")).toBeUndefined();
  });

  it("a brief written into the heading is kept BESIDE the body", () => {
    // "## Art Direction: Monochrome." was discarded the moment a body line
    // existed, so the requested style disappeared.
    const look = extractLookDescription("## Art Direction: Monochrome.\nUse circles and squares.\n## Gameplay\nJump.");
    expect(look.found).toBe(true);
    expect(look.text).toContain("Monochrome");
    expect(look.text).toContain("circles and squares");
  });
});
