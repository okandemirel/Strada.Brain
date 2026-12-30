# Writes scenarios.json: invented finished campaigns for record-part4.ts.
# "@N" is N milliseconds after the recording's start, on both sides.
import base64, copy, hashlib, json, pathlib, struct, zlib

def png(size, rgb):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    row = b"\x00" + bytes(rgb) * size
    return base64.b64encode(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0))
                            + chunk(b"IDAT", zlib.compress(row * size, 9)) + chunk(b"IEND", b"")).decode()

GDD = """# Pebble Hop
Core Mechanic: hop between floating pebbles and land before they sink.
The game has 6 levels. Each level lasts at least 30 seconds.
It must hold 60 fps and boot in under 4 seconds. It ships on Android and iOS.
The game opens on the Main Menu screen.
Every hop plays a splash sound. Pebbles wobble with an animation.

| Unlock | Element |
|---|---|
| Level 1 | Mossy Pebble |
| Level 3 | Spinning Pebble |
"""

SCENE = "%YAML 1.1\n" + "".join(f"--- !u!1 &{i}\nGameObject:\n  m_Name: Obj{i}\n" for i in range(1, 9))
EMPTY = "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Probe\n"
BUILD = """%YAML 1.1
--- !u!1045 &1
EditorBuildSettings:
  m_Scenes:
  - enabled: 1
    path: Assets/Scenes/Main.unity
    guid: 0
  - enabled: 1
    path: Assets/Scenes/SmokeTest.unity
    guid: 0
  - enabled: 1
    path: Assets/Scenes/Credits.unity
    guid: 0
"""
TREE = {
    "docs/GDD.md": GDD,
    "ProjectSettings/EditorBuildSettings.asset": BUILD,
    "ProjectSettings/ProjectVersion.txt": "m_EditorVersion: 6000.0.30f1\n",
    "ProjectSettings/ProjectSettings.asset": "PlayerSettings:\n  companyName: DefaultCompany\n  productName: project\n  applicationIdentifier: {}\n  defaultScreenOrientation: 4\n",
    "Assets/Scenes/Main.unity": SCENE,
    "Assets/Scenes/SmokeTest.unity": EMPTY,
    "Assets/Scripts/Pebble.cs": "using UnityEngine;\npublic class MossyPebble : MonoBehaviour {}\n",
    "Recordings/a.png": {"fill": "a", "size": 2000, "at": -40000},
    "Recordings/b.png": {"fill": "b", "size": 2100, "at": -39000},
    "Recordings/device-install/c.png": {"fill": "c", "size": 2000, "at": -38000},
    "Recordings/tiny.jpg": {"fill": "t", "size": 10, "at": -38000},
}

def milestone(i, title, status="green", **more):
    m = {"id": f"m{i}", "title": title, "prompt": f"Build sprint {i}.", "status": status, "attempts": 1,
         "startedAtMs": "@-90000"}
    m.update(more)
    return m

def campaign(state="done", milestones=None, **more):
    c = {"id": "camp-pebble", "chatId": "c1", "channelType": "telegram", "userId": "u1", "projectRoot": "<root>",
         "state": state, "gddPath": "docs/GDD.md", "gddText": GDD, "draftAttempts": 0, "milestones": milestones or [],
         "currentMilestone": max(0, len(milestones or []) - 1), "createdAt": "@-600000", "updatedAt": "@-1000"}
    c.update(more)
    return c

PLAY = {"found": True, "ok": True, "scene": "Main", "session": 1, "outcome": "won", "autoStarted": False, "actions": 14,
        "frames": {"count": 120, "flat": 2, "maxMotionShare": 0.3149}, "sessionCount": 6,
        "sessions": [{"index": 1, "outcome": "won", "actions": 14, "identitySource": "active-session"},
                     {"index": 2, "outcome": "lost", "actions": 9, "identitySource": "start-acceptance"}],
        "perf": {"medium": "editor-playmode-batch", "bootSeconds": 2.25, "avgFps": 61.55, "playFrames": 600, "worstFrameMs": 33.5}}
FINAL_GOOD = dict(
    testVerdict="PlayMode 12/12 passed", testVerdictUnfiltered=True, commitNote="  committed 1 file",
    compileVerdict={"ok": True, "ran": True},
    buildVerdict={"ran": True, "ok": True, "target": "android", "requestedTarget": "android", "artifactPath": "<root>/Builds/pebble.apk", "sizeBytes": 23456789, "durationMs": 91500},
    playthroughVerdict=PLAY, playerPlaythrough=dict(PLAY, ok=False, reasons=["froze on the second pebble"]),
    gddClaims=["GDD fps ≥ 60: MET — 61.6 measured", "GDD level count = 6: NOT MET — 2 played"],
    visualEvidence="observed",
    structureFindings=["Project art: 4 sprites, 1 placeholder", "Project audio: 0 clips", "The entry scene has 8 objects"])

scenarios = []
def scenario(name, camp, steps, files=None, **more):
    tree = copy.deepcopy(TREE)
    for k, v in (files or {}).items():
        if v is None:
            tree.pop(k, None)
        else:
            tree[k] = v
    s = {"name": name, "campaign": camp, "steps": steps, "files": tree}
    s.update(more)
    scenarios.append(s)

# ── the report ──────────────────────────────────────────────────────────────
done = campaign(milestones=[
    milestone(1, "Pebbles float"),
    milestone(2, "Hop and sink", attempts=2, noWorkBounced=True, visualEvidenceBounced=True, timeBoxEscalations=1,
              playthroughVerdict=PLAY, commits=["0123456789abcdef0123456789abcdef01234567"], taskId="t2"),
    milestone(3, "Final delivery", **FINAL_GOOD)],
    independentReview={"ok": True, "model": "m-1", "text": "Solid. One weak check.", "ms": 4200,
                       "gate": {"mode": "on", "reopened": ["r1"], "added": [], "disclosed": ["one finding named no row"]}})
git = [{"at": -80000, "message": "add the pebble", "files": {"Assets/Scripts/Sink.cs": "class Sink {}\n"}},
       {"at": -50000, "message": "notes", "files": {"docs/notes.md": "notes\n"}}]
scenario("a finished campaign: report with controls, again with receipts, packages", done,
         [["compile", 2], ["report", True], ["report", False], ["packages", None, "c1"], ["packages", 1, "nobody"],
          ["readPackage"], ["readPackage", 1], ["readPackage", 9], ["receipts"], ["howTo"], ["entry"]],
         git=git, options={"compile": True, "history": True, "spend": {"totalUsd": 12.3456, "entries": 4}},
         assumptions=[{"milestoneId": "m3", "atMs": "@-5000", "kind": "identity", "what": "company name", "value": "DefaultCompany", "why": "the document names none", "source": "test"}])

failing = campaign("failed", lastError="the final sprint ran out of attempts " + "x" * 250, milestones=[
    milestone(1, "Pebbles float", deliveryVerificationBounced=True),
    milestone(2, "Sinking", "failed", attempts=2, coverageGap="splash sound on every hop", fromAudit=True),
    milestone(3, "Spinning pebble", "failed", coverageGap="Spinning Pebble", coverageClosed=True),
    milestone(4, "Ladder work", "failed"),
    milestone(5, "Final delivery", "failed", testVerdict="filtered run: 1/1 " + "é😀" * 50, testFailures=["A.fails", "B.fails"], testFailuresOmitted=3,
              compileVerdict={"ok": False, "ran": True, "errors": 2, "detail": "CS0103"},
              buildVerdict={"ran": True, "ok": False, "reasons": ["no SDK", "no keystore", "no icon", "fourth"]},
              deliveryProofsMissing=["no play-through", "no build artifact " + "y" * 300, "third"],
              visualEvidence="none-gate-spent", sceneHygieneUnresolved="no enabled scene renders", sceneHygieneBounces=2,
              assetSourcingBlind="unity token expired", commitNote="", playthroughVerdict={"found": False, "stale": True})])
failing["milestones"][4]["title"] = "Final " + "😀" * 60
scenario("a failed campaign with every caveat", failing,
         [["report", True], ["howTo"], ["packages"]], options={"installer": True})

scenario("not delivered, said by the campaign itself", campaign("failed", lastError="NOT DELIVERED — " + "😀" * 140,
         milestones=[milestone(1, "Only", "failed", visualEvidence="none-gate-not-demanded",
                               compileVerdict={"ok": False, "ran": False}, buildVerdict={"ran": False, "detail": "no builder configured"})]),
         [["report", False]], files={"docs/GDD.md": None})
scenario("a structure refusal heads the report", campaign("executing", milestones=[
    milestone(1, "Final", structureFindings=["The shipped scenes render NOTHING"], structureRefused=True,
              compileVerdict={"ok": False, "ran": True, "refused": "stale receipt"}, buildVerdict={"ran": True, "ok": False})]),
         [["report", True]], acceptance=[])
scenario("a record with no sprint", campaign("done", milestones=[], gddPath=None, gddText=None,
         coverageAuditNote="coverage audit could not run (no provider)"),
         [["report", True], ["howTo"], ["packages", None, "c1"], ["receipts"]], files={"ProjectSettings/EditorBuildSettings.asset": None})
scenario("cancelled, and stores that cannot be opened", campaign("cancelled", milestones=[milestone(1, "Half", "running")]),
         [["report", False], ["packages"], ["readPackage"]],
         files={".strada/delivery-packages.db/blocker": "x", ".strada/campaign-evidence.db/blocker": "x"})
scenario("how to run when the files cannot be read or written", campaign(milestones=[milestone(1, "Final", testVerdict="EditMode 3/3 passed")], gddPath="docs/missing.md", gddText=None),
         [["howTo"], ["remove", "HOW_TO_RUN.md"], ["file", "HOW_TO_RUN.md/blocker", "x"], ["howTo"]], files={"ProjectSettings/ProjectVersion.txt": None})

scenario("history of a settled ladder", campaign("failed", lastError="boom " + "z" * 600, gddRevision=3, milestones=[
    milestone(1, "Green one", taskId="t1", testVerdict="ok", commitNote="c", commits=["a" * 40, "b" * 40]),
    milestone(2, "Failed one", "failed", attempts=2), milestone(3, "Waiting", "pending")]),
         [["history"], ["history"]], options={"history": True})

# ── the gates ───────────────────────────────────────────────────────────────
stale_prompt = ("Deliver the game.\n\nDELIVERY REFUSED — THE GAME IS NOT BUILT AS THE GDD SPECIFIES: old reason $1\nmore\n\n"
                "ALSO, ALREADY MEASURED: old sentence\nstill old\n\n<<MEASURED NOW — what the shipped scenes render>>\n- old\n<</MEASURED NOW>>")
final = campaign("executing", milestones=[milestone(1, "Final", "running", prompt=stale_prompt)])
scenario("the structure measurement in the prompt", final, [["structure"], ["attach", 0], ["attach", 0], ["persist"]])
scenario("no document to name", campaign("executing", milestones=[milestone(1, "Final", "running")], gddPath=None, gddText=None),
         [["structure"], ["attach", 0]], files={"docs/GDD.md": None})

art_files = {f"Assets/Art/s{i}.png": {"b64": png(32, (i * 20, 90, 200))} for i in range(12)}
art = campaign("executing", milestones=[
    milestone(1, "Plain sprint"),
    milestone(2, "Art repair", "running", id="mcov1-1", coverageGap="sprite art for the pebbles", placeholderArtAtStart={"sprites": 12, "placeholders": 12}),
    milestone(3, "Sound repair", "running", id="mcov1-2", coverageGap="splash sound", placeholderArtAtStart={"sprites": 12, "placeholders": 12})])
scenario("the placeholder-art gate", art, [["placeholder"], ["artGate", 0], ["artGate", 1], ["artGate", 2]], files=art_files)

caps = campaign("executing", milestones=[milestone(1, "Sprint", "running", startedAtMs="@-45000"), milestone(2, "Late", startedAtMs="@-1000"), milestone(3, "Never", startedAtMs=None)])
scenario("fresh capture frames", caps, [["capture", 0], ["capture", 1], ["count"],
         ["file", "Recordings/b.png", {"fill": "a", "size": 2000, "at": -10}], ["capture", 0],
         ["file", "Recordings/b.png", {"fill": "a", "size": 2000, "at": -100}], ["remove", "Recordings/a.png"], ["capture", 0],
         ["file", "Recordings/device-install.png/x.txt", "x"], ["count"]])
scenario("a sprint that changed only prose", campaign("executing", milestones=[
    milestone(1, "A", startedAtMs="@-60000"), milestone(2, "B", startedAtMs="@-200000"), milestone(3, "C", startedAtMs="@-10"), milestone(4, "D", startedAtMs=None)]),
         [["prose", 0], ["prose", 1], ["prose", 2], ["prose", 3]], git=git)

GREEN = {"total": 3, "passed": 3, "failed": 0, "unfiltered": True, "result": "Passed", "exitCode": 0}
suite = campaign("executing", milestones=[milestone(1, "Final", "running")])
scenario("the campaign's own run of the suite", suite, [["suite", 0]] * 7,
         options={"suite": True}, answers={"suite": [
             {"record": GREEN, "detail": "ran"}, {"record": dict(GREEN, passed=2, failed=1, result="Failed", failedNames=["Hop.sinks"])},
             {}, {"detail": "editor was busy " + "q" * 300}, {"throw": "editor crashed " + "😀" * 300},
             {"record": dict(GREEN, runId="someone-else")}, {"record": "not json"}]})
scenario("no suite runner, and a record that cannot be removed", suite, [["suite", 0]], options={})
scenario("a record path that is a folder", suite, [["suite", 0]], options={"suite": True},
         files={"Recordings/tests/playmode-last.json/x": "x"})
scenario("does it compile", suite, [["compile", 0]] * 4 + [["compileAlone"]], options={"compile": True}, answers={"compile": [
    {"ok": True, "ran": True}, {"ok": False, "ran": True, "errors": 3, "detail": "CS1002"}, {"throw": "the evidence ledger is read only"}, {"throw": "no editor"}]})
scenario("a compile proof that is refused", suite, [["compile", 0], ["compile", 0]], options={"compile": True, "parts": {"refuses": True}},
         answers={"compile": [{"ok": True, "ran": True, "detail": "built"}, {"ok": True, "ran": True, "receipt": "nonsense"}]})
scenario("compiling a dirty tree", suite, [["compile", 0]], options={"compile": True, "parts": {"dirty": True}},
         answers={"compile": [{"ok": False, "ran": True, "errors": 1, "detail": "dirty"}]})
scenario("no compile verifier", suite, [["compile", 0]])

claims = campaign("executing", milestones=[milestone(1, "Final", "running", **FINAL_GOOD)])
scenario("the document's numbers", claims, [["claims", 0]])
scenario("no document to hold the numbers against", campaign("executing", milestones=[milestone(1, "Final")], gddText="   ", gddPath=None), [["claims", 0]])
scenario("the document read from disk for its numbers", campaign("executing", milestones=[milestone(1, "Final")], gddText=""), [["claims", 0]])

# ── finding the document ────────────────────────────────────────────────────
docs = {"docs/design/Ashen_GDD.md": {"text": "# Ashen\n", "at": -200}, "docs/Old_GDD.md": {"text": "# Old\n", "at": -500000},
        "docs/notes/readme.md": "x", "docs/a/b/c/d/Deep_GDD.md": {"text": "deep", "at": -1}, "docs/.hidden/H_GDD.md": "h",
        "Design/Pebble.txt": "Pebble rules", "outside.md": "o"}
scenario("finding and naming the document", campaign("planning"), [
    ["newest", None], ["newest", "@-1000"], ["newest", "@0"], ["drafted", None, "I wrote docs/design/Ashen_GDD.md for you."],
    ["drafted", "t9", "see `docs/Old_GDD.md`"], ["named", "docs/GDD.md"], ["named", "<root>/docs/design/Ashen_GDD.md"], ["named", "Ashen_GDD.md"],
    ["named", "Pebble"], ["named", "../escape.md"], ["named", "docs/nothing.md"], ["named", "docs"], ["named", ""], ["named", "Design/Pebble.txt"],
    ["supplied", "# Given\ntext", "My Design (final).docx", None], ["supplied", "# Given\ntext", "My Design (final).docx", None],
    ["supplied", "# Other\n", "My Design (final).docx", True], ["supplied", "body", "___.pdf", False], ["supplied", "body", "GDD.md", True],
    ["file", "docs/blocked", "x"]], files=docs, tasks={"t9": {"createdAt": "@-600"}})
scenario("amending the approved document", campaign("executing", gddSha256="0" * 64, milestones=[milestone(1, "A", "running")]), [
    ["designDoc"], ["drift"], ["amend"], ["drift"], ["amend"], ["file", "docs/GDD.md", GDD + "\nA ferry appears on level 4.\n"],
    ["drift"], ["amend"], ["designDoc"], ["designDoc", "nobody"], ["remove", "docs/GDD.md"], ["amend"], ["drift"], ["designDoc"]])

# ── coverage ────────────────────────────────────────────────────────────────
def repair(i, gap, **more):
    return milestone(i, f"Repair {i}", "failed", id=f"mcov1-{i}", coverageGap=gap, prompt=f"Close: {gap}", attempts=2, **more)

ladder = [milestone(1, "Core"), milestone(2, "Final")]
cov = campaign("executing", milestones=copy.deepcopy(ladder))
scenario("an audit names gaps: sprints before the final one", cov,
         [["remediate"], ["persist"], ["remediate"], ["open"], ["next", 2]],
         answers={"audit": [["splash sound on every hop", "Spinning Pebble (level 3)", "a results screen", "the pebble art", "a fifth gap " + "w" * 200, "a sixth"], ["a seventh"]]})
scenario("an audit that holds, fails, then an empty list", cov, [["remediate"], ["remediate"], ["remediate"]],
         answers={"audit": [[], {"throw": "provider down"}, []]})
big = campaign("executing", milestones=copy.deepcopy(ladder), gddText="<big>", gddPath=None)
scenario("a clean audit of a windowed document", big, [["remediate"]], files={"docs/GDD.md": None}, answers={"audit": [[]]})
scenario("no document: nothing to audit", campaign("executing", milestones=copy.deepcopy(ladder), gddText=None, gddPath=None), [["remediate"], ["open"]], files={"docs/GDD.md": None})
spent = campaign("executing", milestones=copy.deepcopy(ladder) + [
    repair(1, "splash sound"), dict(repair(2, "splash sound"), id="mcov2-1")], pendingCoverageGaps=["wobble animation"])
scenario("repair rounds spent", spent, [["open"], ["remediate"], ["next", 2]],
         answers={"resolve": [{"closed": [], "open": ["splash sound"]}]})
failed = campaign("executing", milestones=copy.deepcopy(ladder) + [
    repair(1, "splash sound on every hop"), repair(2, "Spinning Pebble", coverageJudgedAtMs="@-5000"), repair(3, "results screen", coverageClosed=True, coverageClosedRevision="abc123"),
    repair(4, "wobble animation")], pendingCoverageGaps=["a ferry", "splash sound on every hop"])
scenario("failed repairs asked again", failed, [["open"], ["open"], ["remediate"], ["open"]], answers={"resolve": [
    {"closed": ["splash sound on every hop"], "open": ["Spinning Pebble"], "unasked": ["wobble animation"]},
    {"closed": ["Spinning Pebble", "wobble animation"], "open": []}], "audit": [["a ferry", "new gap"], []]})
scenario("the resolver fails", failed, [["open"], ["remediate"]], answers={"resolve": [{"throw": "no model"}, {"throw": "no model"}], "audit": [{"throw": "no audit"}]})
scenario("a tree that moved under the judge", failed, [["open"], ["open"]], answers={"revision": ["r1", "r2", "r3", "r3"], "resolve": [
    {"closed": ["splash sound on every hop"], "open": []}, {"closed": ["splash sound on every hop"], "open": []}]})
scenario("a dirty tree takes no closure", failed, [["open"]], options={"parts": {"dirty": True}}, answers={"resolve": [{"closed": ["Spinning Pebble"], "open": []}]})
scenario("a project with no history", failed, [["open"]], options={"parts": {"repo": "none"}}, answers={"resolve": [{"closed": ["Spinning Pebble"], "open": []}]})
many = campaign("executing", milestones=copy.deepcopy(ladder) + [repair(i, f"requirement number {i}") for i in range(1, 36)])
scenario("more repairs than one window", many, [["open"]], answers={"resolve": [{"closed": ["requirement number 1"], "open": []}, {"closed": [], "open": ["requirement number 31"]}]})

# ── review ──────────────────────────────────────────────────────────────────
ledger = json.loads((pathlib.Path(__file__).parent.parent / "W9-CAM2" / "ledger.json").read_text())
def find(v):
    if isinstance(v, dict):
        if "rows" in v and "gddRevision" in v:
            return v
        return next((f for f in map(find, v.values()) if f), None)
    if isinstance(v, list):
        return next((f for f in map(find, v) if f), None)
    if isinstance(v, str) and '"rows"' in v:
        return find(json.loads(v))
    return None
LEDGER = find(ledger)
assert LEDGER, "no ledger in W9-CAM2/ledger.json"
LEDGER["gddSha256"] = hashlib.sha256(GDD.encode()).hexdigest()
LEDGER["rows"][0].update(status="passing", checks=[{"kind": "test", "testName": "Acceptance.Hop", "path": "Assets/StradaAcceptance/Hop.cs", "bodySha": "ab" * 32}],
                         last={"status": "passing", "atMs": "@-70000", "revision": "abc123"})
reviewed = campaign("executing", milestones=[milestone(1, "Final", structureFindings=["Project audio: 0 clips"])], requirements=LEDGER,
                    gddText=GDD, gddSha256=LEDGER["gddSha256"])
quote = "Every hop plays a splash sound."
tail = json.dumps({"weakChecks": [{"rid": LEDGER["rows"][0]["rid"], "why": "asserts a literal"}, {"rid": "nope", "why": "?"}],
                   "missing": [{"gddQuote": quote, "why": "no row states it"}, {"gddQuote": "not in the document", "why": "x"}, 7]})
answers = {"review": [{"ok": True, "model": "m-1", "text": "Weak.\n" + tail, "ms": 900}, {"ok": False, "model": "m-1", "text": "", "ms": 5, "error": "timed out"}, {"throw": "spawn failed"}]}
for mode in ["on", "shadow", "off"]:
    scenario(f"the independent review, gate {mode}", reviewed, [["review"], ["review"], ["review"], ["report", False]],
             options={"reviewer": True, "scopeGate": mode}, answers=copy.deepcopy(answers),
             acceptance=[{"milestoneId": "m1", "path": "Assets/StradaAcceptance/Hop.cs", "sha256": "0aef3e3f731cd8fb8cf3831d89bbc455d56309d0d6d0e03b0b0d71649b492d96", "source": "// the hop check\n", "writer": "system", "revisions": 1, "tests": []}])
scenario("no reviewer", reviewed, [["review"], ["report", False]], options={"scopeGate": "on"})
scenario("revived while the review ran", reviewed, [["review"]], options={"reviewer": True, "scopeGate": "on",
         "duringReview": ["UPDATE campaigns SET stop_generation = 5"]}, answers=copy.deepcopy(answers))
scenario("the ledger unreadable when the review answered", reviewed, [["review"]], options={"reviewer": True, "scopeGate": "on",
         "duringReview": ["UPDATE campaigns SET requirements_json = '{'"]}, answers=copy.deepcopy(answers))

# A reason cut at its limit through a surrogate pair, stored and read back.
for lead in ["x", "xy"]:
    cut = json.dumps({"weakChecks": [{"rid": LEDGER["rows"][0]["rid"], "why": lead + "\U0001F600" * 120}],
                      "missing": [{"gddQuote": quote, "why": lead + "\U0001F600" * 120}]})
    scenario(f"a review reason cut near a surrogate pair, after {len(lead)}", reviewed, [["review"], ["report", False]],
             options={"reviewer": True, "scopeGate": "on"},
             answers={"review": [{"ok": True, "model": "m-1", "text": cut, "ms": 7}]},
             acceptance=[{"milestoneId": "m1", "path": "Assets/StradaAcceptance/Hop.cs", "sha256": "0aef3e3f731cd8fb8cf3831d89bbc455d56309d0d6d0e03b0b0d71649b492d96", "source": "// the hop check\n", "writer": "system", "revisions": 1, "tests": []}])

scenario("a stored compile verdict keeps its receipt", campaign("executing", milestones=[
    milestone(1, "Core", compileVerdict={"ok": False, "ran": True, "errors": 2, "detail": "CS0103", "receipt": "{\"runId\":\"run-9\"}"}),
    milestone(2, "Final", compileVerdict={"ok": False, "ran": True, "detail": "stale", "receipt": "r-2", "refused": "the compile proof was refused"})]),
    [["persist"], ["report", True], ["compileStore", 1], ["report", True]],
    options={"compile": True}, answers={"compile": [{"ok": False, "ran": True, "errors": 1, "detail": "CS0246", "receipt": "{\"runId\":\"run-1\"}"}]})

# What a player run that failed still said for itself.
scenario("the receipt of a failed player run", campaign("executing", milestones=[milestone(1, "Final", "running")]),
         [["ticket", "{\"runId\":\"run-1\",\"completed\":false,\"timedOut\":true}"], ["ticket", "not a receipt"], ["ticket", "   "], ["ticket", None]])

# Part 3 answering for itself: the probes, the tree, the digest and the sessions, over a
# repository that is clean, has uncommitted work, or does not exist.
real = [["compile", 2], ["report", True], ["packages", None, "c1"], ["open"], ["remediate"], ["claims", 2]]
for label, more in [("untracked files", {"git": git}), ("no repository", {})]:
    scenario(f"part 3 answers for itself: {label}", done, real,
             options={"compile": True, "history": True, "realParts": True}, **more)
clean = git + [{"at": -40000, "message": "everything", "files": copy.deepcopy(TREE)}]
scenario("part 3 answers for itself: a clean tree", done, real, options={"compile": True, "history": True, "realParts": True}, git=clean)

pathlib.Path(__file__).with_name("scenarios.json").write_text(json.dumps(scenarios, ensure_ascii=False, indent=1) + "\n")
print(len(scenarios), "scenarios")
