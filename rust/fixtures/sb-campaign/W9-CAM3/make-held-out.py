#!/usr/bin/env python3
"""Writes held-out-scenarios.json: ways through the settle that settle-scenarios.json never takes."""
import base64, json, pathlib, struct, zlib

GDD = "# Lighthouse — Game Design Document\n\n## Loop\nThe keeper lights the lamp before the ships arrive, every night, and trims the wick.\n\n## Controls\nMouse and keyboard. Click to light, hold to trim. Escape opens the pause menu.\n\n## Win\nThree nights without a wreck.\n"
LOOK = GDD + "\n## Art Style\nHand painted storm clouds over a warm lamp glow, thick brush strokes and deep blue shadows across the rocks.\n"
IDEA = "Build this game from scratch: a roguelike deck-builder about time-traveling chefs, with daily runs and a lighthouse."
BUDGET = "Task blocked: the daily budget is spent (the budget window re-opens on its own)"
HOUR = 3_600_000


def ladder(*prompts):
    return ["set", "ladder", {"milestones": [
        {"title": f"Sprint {i + 1}", "prompt": p, "coveredSections": ["Loop"], "deliverables": ["a scene"]}
        for i, p in enumerate(prompts)],
        "excluded": [], "uncoveredSections": [], "totalSections": 3, "minMilestones": 1, "maxMilestones": 4}]


TWO = ladder("Build the loop.", "Build the ending.")
ONE = ladder("Build the whole game.")
THREE = ladder("Build the loop.", "Close the first gap.", "Close the second gap.")
say = lambda text: ["msg", "c1", "u1", text]
sql = lambda text: ["sql", text]
column = lambda text, n=1: sql(f"UPDATE campaigns SET {text} WHERE id='{{id{n}}}'")
settings = lambda *pairs: column("milestones_json=json_set(milestones_json," + ",".join(f"'$[{i}].{key}',{value}" for i, key, value in pairs) + ")")
wait = lambda ms: ["advance", ms]
put = lambda key, value: ["set", key, value]
start = lambda l=TWO, gdd=GDD: [["attach"], l, ["file", "docs/GDD.md", gdd], say("Build the game from the GDD at docs/GDD.md")]


def end(task, status, output="done", **more):
    """The task takes a status, the event is heard and the settle delay passes."""
    return [["task", task, {"status": status, **more}], ["emit", f"task:{status}", task, output], wait(6_000 if status == "completed" else 100_000)]


def done(task, output="Sprint finished.", **more):
    return end(task, "completed", output, **more)


scenarios = []


def scenario(name, steps, **options):
    scenarios.append({"name": name, "options": {key: value for key, value in options.items() if value}, "steps": steps})


# ── Budget waits ────────────────────────────────────────────────────────────────
scenario("budget wait of a sprint, re-checked and submitted again", start() + end("t1", "blocked", BUDGET) + end("t1", "blocked", BUDGET) + [wait(5 * HOUR)])
scenario("budget wait of a sprint whose task is gone", start() + [["emit", "task:blocked", "t1", BUDGET], settings((0, "taskId", "'gone'")), wait(100_000)])
scenario("budget wait read while the task store is down", start() + [["task", "t1", {"status": "blocked"}], ["emit", "task:blocked", "t1", BUDGET], wait(20_000), put("throws", ["findLatestLineageTask"]), wait(200_000), put("throws", []), wait(HOUR)])
for nth in range(1, 6):
    down = put("throws", [f"findLatestLineageTask#{nth}"])
    scenario(f"budget wait of a sprint, lineage read {nth} fails", start() + [down] + end("t1", "blocked", BUDGET) + [wait(3 * HOUR)])
    scenario(f"budget wait of a draft, lineage read {nth} fails", [["attach"], TWO, say(IDEA), down] + end("t1", "blocked", BUDGET) + [wait(3 * HOUR)])
    scenario(f"a green sprint, lineage read {nth} fails", start() + [down] + end("t1", "completed", "Sprint finished.") + [wait(HOUR)])
    scenario(f"a failed sprint, lineage read {nth} fails", start() + [down] + end("t1", "failed", "broke") + [wait(HOUR)])
scenario("budget wait of a draft, retried", [["attach"], TWO, say(IDEA), put("retry", "r1")] + end("t1", "blocked", BUDGET) + [wait(5 * HOUR)])
scenario("budget wait of a draft, drafted again", [["attach"], TWO, say(IDEA)] + end("t1", "failed", BUDGET) + [wait(5 * HOUR)])
scenario("budget wait counted off the time box", start() + [wait(5 * HOUR)] + end("t1", "blocked", BUDGET) + [wait(40 * 60_000)] + end("t1", "blocked", BUDGET) + [wait(40 * 60_000)] + end("t1", "failed", "broke"))

# ── Submitting a sprint ─────────────────────────────────────────────────────────
scenario("a stop recorded before the next submit", start() + [["onTell", "green", "UPDATE campaigns SET stop_requested_at={@1000} WHERE id='{id1}'"]] + done("t1") + [wait(100_000)])
scenario("a newer generation before the next submit", start() + [["onTell", "green", "UPDATE campaigns SET stop_generation=3 WHERE id='{id1}'"]] + done("t1") + [wait(100_000)])
scenario("the ladder ends before the sprint it is on", start() + [["onTell", "green", "UPDATE campaigns SET current_milestone=7 WHERE id='{id1}'"]] + done("t1") + [wait(100_000)])
scenario("a retry carries its lineage and the work before it", start() + [put("progress", "\n\nPrior progress: the lamp model exists.")] + end("t1", "failed", "broke") + end("t2", "cancelled", "") + done("t3") + done("t4"), lineage=True)
scenario("a retry after a stop starts a new lineage", start() + end("t1", "failed", "broke") + [["task", "t2", {"status": "cancelled", "cancelReason": "user", "deliberate": True}], ["emit", "task:cancelled", "t2", ""], wait(100_000), ["reviveCmd", "c1", "u1"], wait(100_000)], lineage=True)
scenario("the task store refuses the cancel before a resubmit", start() + [put("throws", ["cancel"])] + end("t1", "failed", "broke"))
scenario("the task store refuses the submit", start() + [put("throws", ["submit"])] + end("t1", "failed", "broke") + [put("throws", []), wait(HOUR)])
scenario("the task store cannot tell the prior progress", start() + [put("throws", ["priorProgressSummary"])] + end("t1", "failed", "broke"))
for method in ["findLineageRootId", "getStatus", "lineageHasDeliberateStop", "isInLineage", "findLatestLineageTask"]:
    scenario(f"a green sprint while {method} is down", start() + [put("throws", [method])] + done("t1", verification={"testsGreen": True, "detail": "9 of 9 passed", "unfiltered": True}) + [put("throws", []), wait(HOUR)])
    scenario(f"a failed sprint while {method} is down", start() + [["task", "t1", {"status": "failed"}], ["emit", "task:failed", "t1", "broke"], wait(1_000), put("throws", [method]), wait(HOUR), put("throws", []), wait(HOUR)])
    scenario(f"a stopped sprint while {method} is down", start() + [["task", "t1", {"status": "cancelled", "cancelReason": "user"}], put("throws", [method]), ["emit", "task:cancelled", "t1", ""], wait(HOUR), put("throws", []), wait(HOUR)])

# ── A person's stop ─────────────────────────────────────────────────────────────
stop = lambda task, **more: [["task", task, {"status": "cancelled", "cancelReason": "user", **more}], ["emit", "task:cancelled", task, ""], wait(100_000)]
scenario("a stop of the retry of the sprint's task", start() + [["task", "r1", {"parentId": "t1", "status": "executing"}]] + stop("r1"))
scenario("a stop of a sibling of the sprint's task", start() + [["task", "root", {"status": "failed"}], ["task", "t1", {"parentId": "root"}], ["task", "s1", {"parentId": "root", "status": "executing"}]] + stop("s1"))
scenario("a stop of the root of the sprint's task", start() + [["task", "root", {"status": "executing"}], ["task", "t1", {"parentId": "root"}]] + stop("root"))
scenario("a stop of an earlier sprint's work", start() + done("t1") + stop("t1") + done("t2"))
scenario("a stop of an earlier attempt", start() + end("t1", "failed", "broke") + stop("t1"))
scenario("a queued stop of an earlier generation", start() + [["onTell", "never", "x"], ["task", "t1", {"status": "cancelled", "cancelReason": "user"}], ["emit", "task:failed", "t1", "broke"], ["emit", "task:cancelled", "t1", ""], column("stop_generation=4"), wait(100_000)])
scenario("a stop heard only when the outcome is read", start() + [["task", "t1", {"status": "failed"}], ["emit", "task:failed", "t1", "broke"], ["task", "t1", {"status": "cancelled", "cancelReason": "user"}], wait(100_000)])
scenario("a stop on a newer tip", start() + [["task", "t1", {"status": "failed"}], ["emit", "task:failed", "t1", "broke"], ["task", "r1", {"parentId": "t1", "status": "cancelled", "cancelReason": "user", "result": "EVIDENCE UNAVAILABLE — no tool for it in this run: a device farm\nrest"}], wait(100_000)])
scenario("a stop in the lineage", start() + [["task", "t1", {"status": "failed"}], ["emit", "task:failed", "t1", "broke"], ["task", "t1", {"deliberate": True}], wait(100_000)])

# ── Reconciling a lineage ───────────────────────────────────────────────────────
later = lambda task, **more: [["task", "t1", {"status": "failed"}], ["emit", "task:failed", "t1", "broke"], ["task", task, {"parentId": "t1", **more}], wait(100_000)]
for who, begin in [("sprint", start()), ("draft", [["attach"], TWO, say(IDEA)])]:
    scenario(f"{who}: a newer live task is adopted", begin + later("r1", status="executing") + end("r1", "failed", "again"))
    scenario(f"{who}: a newer live task past the time box", begin + [wait(7 * HOUR)] + later("r1", status="executing") + end("r1", "failed", "again"))
    scenario(f"{who}: a newer paused task is resumed", begin + later("r1", status="paused"))
    scenario(f"{who}: a newer paused task that will not resume", begin + [put("refuseResume", True)] + later("r1", status="paused", result="half done"))
    scenario(f"{who}: a newer task failed with its own error", begin + later("r1", status="failed", error="the shader broke\nEVIDENCE UNAVAILABLE — no tool for it in this run: a shader debugger", result="unused"))
    scenario(f"{who}: a newer task blocked with only a result", begin + later("r1", status="blocked", result="which shader?"))
    scenario(f"{who}: a newer task without a word", begin + later("r1", status="failed"))
    scenario(f"{who}: a newer task completed", begin + [["file", "docs/Other_GDD.md", GDD]] + later("r1", status="completed", result="I wrote docs/Other_GDD.md."))
    scenario(f"{who}: a stop in the lineage", begin + [["task", "t1", {"status": "failed"}], ["emit", "task:failed", "t1", "broke"], ["task", "t1", {"deliberate": True}], wait(100_000)])
    scenario(f"{who}: providers cooling down promise a retry", begin + [["quota", "claude"]] + end("t1", "failed", "All providers are in cooldown") + [wait(3 * HOUR)])
    scenario(f"{who}: a promised retry that never lets go", begin + sum([[["task", "t1", {"status": "failed"}], *([["emit", "task:failed", "t1", "Reaped: no progress. Auto-retry 1/3 in ~40000s"]] if i == 0 else []), wait(6 * HOUR)] for i in range(8)], []))
    scenario(f"{who}: failed until nothing is left", begin + sum([end(f"t{i}", "failed", "broke") for i in range(1, 7)], []), implementationReviveDelayMs=50_000)
    scenario(f"{who}: providers down with every attempt spent", begin + end("t1", "failed", "broke") + end("t2", "failed", "broke") + [["quota", "claude"]] + end("t3", "failed", "rate limit on every provider") + [wait(3 * HOUR)], maxMilestoneAttempts=5)
scenario("a capability gap in a sprint's words", start() + done("t1", "Built it.\nEVIDENCE UNAVAILABLE — no tool for it in this run: a spectrum analyser for the horn") + end("t2", "failed", "EVIDENCE UNAVAILABLE — no tool for it in this run: a real phone") + done("t3"))
scenario("another sprint is current when the settle arrives", start() + [["task", "t1", {"status": "failed"}], ["emit", "task:failed", "t1", "broke"], wait(1_000), column("current_milestone=1"), wait(100_000)])
scenario("the ladder is empty when the settle arrives", start() + [["task", "t1", {"status": "failed"}], ["emit", "task:failed", "t1", "broke"], wait(1_000), column("milestones_json='[]'"), wait(100_000)])
scenario("the campaign is gone when the settle arrives", start() + [["task", "t1", {"status": "completed"}], ["emit", "task:completed", "t1", "done"], column("state='done'"), wait(100_000)])

# ── The time box ────────────────────────────────────────────────────────────────
box = lambda n: settings((0, "timeBoxEscalations", n), (0, "startedAtMs", 1))
scenario("time box: the attempt settles during the warning", start() + [wait(7 * HOUR), ["task", "r1", {"parentId": "t1", "status": "executing"}], ["onTell", "narrowing", "UPDATE campaigns SET last_error='x'"], *later("r1", status="executing")])
scenario("time box: the third overrun is charged, then ends it", start() + [settings((0, "timeBoxEscalations", 2)), wait(7 * HOUR)] + end("t1", "failed", "slow") + [settings((0, "timeBoxEscalations", 2), (0, "attempts", 2)), wait(7 * HOUR)] + end("t2", "failed", "slow") + [wait(HOUR)] + end("t3", "failed", "slow"))
scenario("time box: ended with no self-revival left", start() + [settings((0, "timeBoxEscalations", 2), (0, "attempts", 2), (0, "implementationRevives", 9)), wait(7 * HOUR)] + end("t1", "failed", "slow") + [wait(HOUR)])
scenario("time box: the task store is down for the cancel", start() + [settings((0, "timeBoxEscalations", 2)), wait(7 * HOUR), put("throws", ["cancel"])] + end("t1", "failed", "slow"))
scenario("time box: a sprint of a scope ledger on the first rung", start() + [wait(7 * HOUR)] + end("t1", "failed", "slow") + [wait(7 * HOUR)] + end("t2", "failed", "slow") + [wait(7 * HOUR)] + end("t3", "failed", "slow") + [wait(7 * HOUR)] + end("t4", "failed", "slow") + [wait(HOUR)], scopeGateMode="on")
scenario("time box: the last rung of a scope ledger", start(ONE) + [wait(7 * HOUR)] + end("t1", "failed", "slow") + [wait(7 * HOUR)] + end("t2", "failed", "slow") + [wait(7 * HOUR)] + end("t3", "failed", "slow") + [wait(7 * HOUR)] + end("t4", "failed", "slow") + [wait(HOUR)], scopeGateMode="on")
scenario("time box: a short box and a completed sprint", start() + [wait(700_000)] + done("t1"), milestoneTimeBoxMs=600_000)

# ── The evidence of a sprint that is not the last ───────────────────────────────
suite = lambda **more: json.dumps({"total": 9, "passed": 9, "failed": 0, "skipped": 0, "unfiltered": True, "measuredAt": "{now}", **more})
RUN = "Recordings/tests/playmode-last.json"
names = [f"Lamp.Test{i}" for i in range(1, 8)]
scenario("a red record names its tests", start() + [wait(1_000), ["file", RUN, suite(passed=2, failed=7, failedNames=names)]] + done("t1"))
scenario("a green record that still names tests", start() + [wait(1_000), ["file", RUN, suite(passed=9, failedNames=names)]] + done("t1", verification={"testsGreen": True, "detail": "9 of 9", "failedTests": ["Old.One"], "failedTestsOmitted": 3}))
scenario("a filtered green record", start() + [wait(1_000), ["file", RUN, suite(filter="Lamp")]] + done("t1"))
scenario("a record of another run", start() + [wait(1_000), ["file", RUN, suite(runId="other")]] + done("t1", verification={"testsGreen": True, "detail": "4 of 4", "unfiltered": False}))
scenario("a record whose counts do not add up", start() + [wait(1_000), ["file", RUN, suite(passed=3)]] + done("t1"))
scenario("a sprint fails with a long verdict", start() + done("t1", "x" * 1_990 + "🗼" * 20, verification={"testsGreen": False, "detail": "2 of 9 tests failed"}))
scenario("compile: errors without a word", start() + [put("compile", {"ok": False, "ran": True})] + sum([done(f"t{i}") for i in range(1, 6)], []), compile=True)
scenario("compile: an old gate text is replaced", start() + [put("compile", {"ok": False, "ran": True, "errors": 2, "detail": "CS0103"})] + done("t1") + [put("compile", {"ok": False, "ran": True, "errors": 1, "detail": "CS0246"})] + done("t2") + [put("compile", {"ok": True, "ran": True})] + done("t3"), compile=True)
scenario("compile: a proof without its receipt", start() + done("t1") + done("t2") + done("t3"), compile=True, receiptsExpected=True)
scenario("compile: a receipt that does not hold, without and with a word", start() + [put("compile", {"ok": True, "ran": True, "errors": 0, "receipt": "not a receipt"})] + done("t1") + [put("compile", {"ok": True, "ran": True, "errors": 0, "detail": "clean", "receipt": "not a receipt"})] + done("t2") + done("t3"), compile=True, receiptsExpected=True)

# ── A project in a repository ───────────────────────────────────────────────────
IGNORE = [".gitignore", "Recordings/\nBuilds/\n.strada/\n"]
commit = lambda words: [["git", "add", "-A"], ["git", "commit", "-qm", words]]
MAIN = "%YAML 1.1\n" + "".join(f"--- !u!1 &{i}\nGameObject:\n  m_Name: Obj{i}\n" for i in range(1, 9))
build_list = lambda *scenes: "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n" + "".join(f"  - enabled: {on}\n    path: {path}\n    guid: 0\n" for on, path in scenes)
SCENES = [["file", "ProjectSettings/EditorBuildSettings.asset", build_list((1, "Assets/Scenes/Main.unity"))], ["file", "Assets/Scenes/Main.unity", MAIN]]
repo = lambda *files: [["git", "init", "-q"], ["file", *IGNORE], *files, *commit("first"), wait(10_000)]
work = lambda path="Assets/Lamp.cs", text="class Lamp {}\n": [wait(5_000), ["file", path, text], *commit("work"), wait(2_000)]
idle = repo(["file", "docs/GDD.md", GDD])
scenario("a sprint that leaves the repository as it was", idle + start() + done("t1") + done("t2") + work() + done("t3"))
scenario("a sprint that commits only documents", idle + start() + work("notes/plan.md", "# plan\n") + done("t1") + work("docs/more.png", "x") + done("t2") + work() + done("t3"))

# ── A coverage sprint whose art stays what it was ───────────────────────────────
def png(size, rgb):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    row = b"\x00" + bytes(rgb) * size
    return base64.b64encode(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0))
                            + chunk(b"IDAT", zlib.compress(row * size, 9)) + chunk(b"IEND", b"")).decode()


ids = lambda *names: settings(*[(i, "id", f"'{n}'") for i, n in enumerate(names)])
flat = lambda n: [["file64", f"Assets/Art/Shape{i}.png", png(64, (i * 9, 40, 90))] for i in range(n)]
running = lambda i, task, attempts=1: settings((0, "status", "'green'"), (i, "taskId", f"'{task}'"), (i, "taskIds", f"json('[\"{task}\"]')"), (i, "status", "'running'"), (i, "attempts", attempts))
scenario("an art sprint that made no art", start(THREE) + SCENES + flat(12) + [ids("m1", "mcov1-1", "mcov1-2"), column("current_milestone=1"), running(1, "t1", 0), settings((1, "coverageGap", "'sprite art for the keeper'"))] + end("t1", "failed", "no") + done("t2") + end("t3", "failed", "no") + end("t4", "failed", "no"))
scenario("an art sprint that fails until it gives up", start(THREE) + SCENES + flat(12) + [ids("m1", "mcov1-1", "mcov1-2"), column("current_milestone=1"), running(1, "t1", 0), settings((1, "coverageGap", "'sprite art for the keeper'"))] + end("t1", "failed", "no") + end("t2", "failed", "no") + end("t3", "failed", "no") + [wait(HOUR)])

# ── The delivery gate ───────────────────────────────────────────────────────────
RECORD = {"scene": "Main", "session": 1, "outcome": "Won", "reachedOutcome": True, "startAccepted": True, "autoStarted": False, "actions": 12, "sessionCount": 1}
PLAY = {"ok": True, "reasons": [], "record": RECORD, "frames": {"count": 30, "flat": 0, "maxMotionShare": 0.4}}
GREEN = {"total": 9, "passed": 9, "failed": 0, "skipped": 0, "unfiltered": True, "measuredAt": "{now}"}
BUILT = {"ran": True, "ok": True, "artifactPath": "Builds/game.bin", "sizeBytes": 12}
ALL = dict(compile=True, builder=True, playmode=True, player=True, attach=True)
OPEN = [put("audit", []), put("resolve", {"all": "closed"})]
proofs = [put("playmode", {"record": GREEN}), put("build", BUILT), put("player", {"verdict": PLAY}), *OPEN]
played = [wait(1_000), ["file", "Recordings/playthrough/playthrough-verdict.json", json.dumps(PLAY)]]
FRAME = [["file64", "Recordings/frame-001.png", png(64, (200, 60, 20))]]


def gate(name, *, before=(), change=(), rounds=3, l=ONE, gdd=GDD, after=(), then=None, first=1, **options):
    """The last sprint finishes `rounds` times over good proofs with `change` made to them."""
    steps = [*before, *start(l, gdd), *proofs, *SCENES, *change]
    for i in range(first, first + rounds):
        steps += [*played, *done(f"t{i}"), *((then or {}).get(i, []))]
    scenario(name, steps + list(after), **{**ALL, **options})


gate("delivered", rounds=1)
gate("delivered with a frame to show", rounds=1, change=FRAME)
gate("delivered while the channel is down", rounds=1, change=[["set", "tellFails", True]])
gate("delivered from a repository, reviewed", rounds=1, before=repo(["file", "docs/GDD.md", GDD], *SCENES), change=work(), reviewer=True)
gate("moved during the review", rounds=1, change=[put("reviewSql", "UPDATE campaigns SET stop_generation=5 WHERE id='{id1}'")], reviewer=True)
gate("the review throws", rounds=1, change=[put("review", {"throws": "the reviewer is away"})], reviewer=True)
gate("the suite is red at the gate", change=[put("playmode", {"record": {**GREEN, "passed": 2, "failed": 7, "failedNames": names}})], rounds=4)
gate("the suite is filtered at the gate", change=[put("playmode", {"record": {**GREEN, "filter": "Lamp"}})])
gate("the suite answers a detail", change=[put("playmode", {"detail": "the editor is busy with another project"})])
gate("no suite runner", playmode=None)
gate("the suite has no scene list", change=[["remove", "ProjectSettings/EditorBuildSettings.asset"]])
gate("the project stops compiling at the gate", change=[put("compile", {"ok": False, "ran": True, "errors": 4, "detail": "CS1002"})], rounds=4)
gate("the project stops compiling without a word", change=[put("compile", {"ok": False, "ran": True})])
gate("the compile check does not run at the gate", change=[put("compile", {"ok": False, "ran": False, "detail": "no editor is installed"})], rounds=4, after=[wait(HOUR)] + played + done("t4") + played + done("t5") + [wait(HOUR)] + played + done("t6") + played + done("t7") + [wait(HOUR)])
gate("the compile proof is refused at the gate", receiptsExpected=True)
gate("the play-through is refused", rounds=0, after=sum([[wait(1_000), ["file", "Recordings/playthrough/playthrough-verdict.json", json.dumps({**PLAY, "ok": False, "reasons": ["no input reached the game"], "record": {**RECORD, "actions": 0, "missing": "no driver is registered"}, "frames": {"count": 0, "flat": 0}})], *done(f"t{i}")] for i in range(1, 4)], []))
gate("the player build fails", change=[put("build", {"ran": True, "ok": False, "reasons": ["missing scene", "no icon", "bad sdk", "x", "y"]})], rounds=4)
gate("the player build fails with a detail", change=[put("build", {"ran": True, "ok": False, "detail": "the linker died"})])
gate("the player build fails without a word", change=[put("build", {"ran": True, "ok": False})])
gate("the player build does not run", change=[put("build", {"ran": False, "detail": "the build machine is asleep"})])
gate("the player build does not run and does not say why", change=[put("build", {"ran": False})])
gate("the player build throws", change=[put("build", {"throws": "licence server down"})])
gate("no builder", builder=None)
gate("the built player fails", change=[put("player", {"verdict": {**PLAY, "ok": False, "reasons": ["no input", "it froze"]}})], rounds=4)
gate("the built player leaves no verdict", change=[put("player", {})])
gate("the built player throws", change=[put("player", {"throws": "it crashed at once"})])
gate("no player runner", player=None)
answers = [{"ran": False, "detail": "asleep"}, {"ran": True, "ok": False, "reasons": ["no icon"], "target": "StandaloneOSX", "detail": "bad"}, BUILT]
gate("the builder answers another way each time", change=[put("build", answers[0])], rounds=3, then={1: [put("build", answers[1])], 2: [put("build", answers[2])]})
gate("the compiler answers another way each time", change=[put("compile", {"ok": False, "ran": False, "detail": "no editor"})], rounds=3, then={1: [put("compile", {"ok": False, "ran": True, "errors": 2})], 2: [put("compile", {"ok": True, "ran": True})]})
gate("the player answers another way each time", change=[put("player", {})], rounds=3, then={1: [put("player", {"verdict": {"ok": False, "reasons": ["black screen"], "frames": {"count": 3, "flat": 3, "maxMotionShare": 0}, "record": RECORD}})], 2: [put("player", {"verdict": PLAY})]})
foreign = {**BUILT, "artifactPath": "Builds/game.apk"}
gate("the built player cannot run on this machine", change=[put("build", foreign), put("player", {"throws": "game.apk is not a player this machine can run"})])
apk = {"ran": True, "ok": True, "target": "Android", "artifactPath": "Builds/game.apk", "sizeBytes": 12}
PHONES = GDD + "\n## Platforms\nPlatform: Android and iOS phones.\n"
DESK = GDD + "\n## Platforms\nPlatforms: Windows PC and Android.\n"
two_builds = put("build", {"byTarget": {"android": apk, "ios": {"ran": True, "ok": True, "target": "iOS", "artifactPath": "Builds/game.ipa", "sizeBytes": 9}, "windows": {"ran": True, "ok": True, "target": "StandaloneWindows64", "artifactPath": "Builds/game.exe", "sizeBytes": 9}}, "ran": False, "detail": "not that one"})
gate("phones: both built, neither runs here", gdd=PHONES, change=[two_builds, put("player", {"throws": "it is not a player this machine can run"})])
gate("phones: the reason is short", gdd=PHONES, change=[two_builds, put("player", {"throws": "nothing was played"})])
gate("phones: both played", gdd=PHONES, change=[two_builds], rounds=1)
gate("phones: both fail", gdd=PHONES, change=[two_builds, put("player", {"verdict": {**PLAY, "ok": False, "reasons": ["no touch"]}})])
gate("phones: a device stage without a device", gdd=PHONES, change=[two_builds, put("player", {"throws": "it is not a player this machine can run"})], installer=True)
gate("phones: only one of them is built", gdd=PHONES, change=[put("build", apk)])
gate("phones: none is built", gdd=PHONES, change=[put("build", {"ran": False, "detail": "no sdk"})])
gate("a desktop and a phone", gdd=DESK, change=[two_builds, put("player", {"throws": "it is not a player this machine can run"})])
NUMBERS = GDD + "\n## Numbers\nThe game has 12 levels. It must hold 60 fps. It boots in under 3 seconds.\n"
SLOW = {**PLAY, "perf": {"medium": "player", "bootSeconds": 9.5, "avgFps": 21.25, "playFrames": 600, "playSeconds": 20, "worstFrameMs": 90}}
gate("the document's numbers are not met", gdd=NUMBERS, change=[put("player", {"verdict": SLOW})])
gate("the document's numbers are not met on a second target", gdd=PHONES + "\n## Numbers\nIt must hold 60 fps. It boots in under 3 seconds.\n", change=[two_builds, put("player", {"verdict": SLOW})])
gate("the document changed under the campaign", change=[["file", "docs/GDD.md", GDD.replace("Three nights", "Five nights")]])
gate("the project moves while it is measured", before=repo(["file", "docs/GDD.md", GDD]), change=[*commit("scenes"), put("commitOn", "review")], reviewer=True)
gate("queued gaps at the gate", change=[column("pending_coverage_gaps='[\"a second lamp\",\"a storm\",\"a foghorn\",\"a boat\",\"a gull\",\"a tide\"]'")], after=[wait(100_000)])
gate("an unreadable queue at the gate", change=[column("pending_coverage_gaps='not json'")])
gate("an empty document at the gate", change=[column("gdd_text=NULL"), ["remove", "docs/GDD.md"]])

# Structure, scenes and look
gate("placeholder art is refused", change=flat(14), rounds=4, after=[wait(HOUR)])
gate("no scene is enabled", change=[["file", "ProjectSettings/EditorBuildSettings.asset", build_list((0, "Assets/Scenes/Main.unity"))]], rounds=4)
gate("only a test scene is enabled", change=[["file", "ProjectSettings/EditorBuildSettings.asset", build_list((1, "Assets/Scenes/SmokeTest.unity"))], ["file", "Assets/Scenes/SmokeTest.unity", MAIN]], rounds=4)
fresh = [wait(1_000), *FRAME]
for name, answer in [("does not match", {"text": "The frame shows a flat orange square.\nMATCH: no"}), ("matches", {"text": "The frame shows the lamp.\nMATCH: yes"}), ("gives no verdict", {"text": "I cannot tell."}), ("gives no answer", {"text": ""}), ("throws", {"throws": "the eye is shut"})]:
    gate(f"the look {name}", gdd=LOOK, change=[put("vision", answer), *fresh], vision=True, then={1: fresh, 2: fresh})

# Gaps, audits and requirements
gate("the audit names gaps", change=[put("audit", [["the storm never comes", "no foghorn is heard", "no gull", "no tide", "no boat"], []]), put("resolve", {"all": "open"})], rounds=1, after=[wait(100_000)] + played + done("t2") + played + done("t3") + played + done("t4") + played + done("t5") + played + done("t6") + played + done("t7") + played + done("t8") + played + done("t9"))
gate("the audit names a gap and the resolver closes it", change=[put("audit", [["the storm never comes"], []])], rounds=1, after=[wait(100_000)] + played + done("t2") + [wait(100_000)] + played + done("t3") + [wait(100_000)] + played + done("t4"))
gate("the audit throws", change=[put("audit", {"throws": "the model said nothing readable"})], rounds=4)
gate("a capability gap is given a sprint", l=TWO, change=[settings((0, "capabilityGap", "'a real phone'"), (0, "status", "'green'"), (0, "id", "'m1'"), (1, "capabilityGap", "'a spectrum analyser'")), column("current_milestone=1"), running(1, "t1")], rounds=1, after=[wait(100_000)] + played + done("t2") + played + done("t3") + played + done("t4") + played + done("t5"))
REPAIRS = ladder("Build the loop.", "Close the gap.", "Close it again.", "Prove it.")
spent_gap = "'work no tool was available for: a real phone'"
gate("a capability gap past its repairs", l=REPAIRS, change=[ids("m1", "mcov1-1", "mcov2-1", "m4"), settings((0, "capabilityGap", "'a real phone'"), (1, "status", "'failed'"), (1, "coverageGap", spent_gap), (2, "status", "'failed'"), (2, "coverageGap", spent_gap)), column("current_milestone=3"), running(3, "t1"), put("resolve", {"all": "open"})], rounds=3)
gate("a capability gap its repair closed", l=THREE, change=[ids("m1", "mcov1-1", "m3"), settings((0, "capabilityGap", "'a real phone'"), (1, "status", "'green'"), (1, "coverageGap", spent_gap)), column("current_milestone=2"), running(2, "t1")], rounds=2)
gate("the resolver throws at the gate", l=TWO, change=[ids("mcov1-1", "m2"), settings((0, "coverageGap", "'the storm'")), column("current_milestone=1"), running(1, "t1"), put("resolve", {"throws": "the model is away"})], rounds=3)

# Delivery rounds, stops and refused saves
again = lambda a, b: sum([[wait(HOUR), *played, *done(f"t{i}")] for i in range(a, b)], [])
gate("the same proofs are missing round after round", change=[put("build", {"ran": True, "ok": False, "reasons": ["missing scene"]})], after=again(4, 16))
gate("no tooling round after round", change=[put("compile", {"ok": False, "ran": False, "detail": "no compile verifier is configured"})], after=again(4, 16))
gate("no tooling, and the channel is down", change=[put("compile", {"ok": False, "ran": False, "detail": "no compile verifier is configured"}), column("unmeasurable_revives=2"), put("tellFails", True)], after=again(4, 6), reviewer=True)
gate("too many rounds in all", change=[column("delivery_rounds_total=12"), put("build", {"ran": True, "ok": False})], after=again(4, 6), reviewer=True)
gate("the signature is of the old form", change=[column("delivery_proofs_signature='player build failed',delivery_revives=2"), put("build", {"ran": True, "ok": False})], after=again(4, 6))
TRIGGER = "CREATE TRIGGER late AFTER UPDATE ON campaigns WHEN NEW.milestones_json LIKE '%visualVerdict%' OR NEW.coverage_audit_note IS NOT NULL BEGIN UPDATE campaigns SET {} WHERE id=NEW.id; END"
gate("a stop lands while the proofs settle", change=[sql(TRIGGER.format("stop_requested_at={@9000}"))], rounds=1)
gate("a newer generation lands while the proofs settle", change=[sql(TRIGGER.format("stop_generation=6"))], rounds=1)

# ── With a requirement ledger ───────────────────────────────────────────────────
for mode in ["shadow", "on"]:
    scenario(f"ledger {mode}: a green sprint and a last one", start() + proofs + SCENES + played + done("t1") + played + done("t2") + played + done("t3") + played + done("t4") + played + done("t5"), scopeGateMode=mode, author="writer", **ALL)
    scenario(f"ledger {mode}: no writer", start() + proofs + SCENES + played + done("t1") + played + done("t2") + played + done("t3") + [wait(HOUR)] + played + done("t4"), scopeGateMode=mode, reviewer=True, **ALL)
    outage = {"runIntegrity": {"terminalKeys": ["provider_unavailable"], "worst": "provider_unavailable", "workerModels": ["m"]}, "detail": "no run"}
    scenario(f"ledger {mode}: a completed task that ended in an outage", start() + done("t1", verification=outage) + [wait(HOUR)], scopeGateMode=mode)
    scenario(f"ledger {mode}: failed on the machinery alone", start() + sum([end(f"t{i}", "failed", "the runtime threw", verification={"detail": "", "runIntegrity": {"terminalKeys": ["error"], "worst": "error", "infrastructureErrors": 1, "workerModels": []}}) for i in range(1, 7)], []), scopeGateMode=mode)
    only = ["StradaAcceptance.Acceptance_r1.Holds"]
    scenario(f"ledger {mode}: red on the acceptance tests alone", start() + [wait(1_000), ["file", RUN, suite(passed=8, failed=1, failedNames=only)]] + done("t1", verification={"testsGreen": False, "detail": "1 of 9 tests failed", "failedTests": only}) + done("t2"), scopeGateMode=mode)
    scenario(f"ledger {mode}: failed until it is parked", start() + sum([end(f"t{i}", "failed", "broke") for i in range(1, 7)], []) + [wait(HOUR)], scopeGateMode=mode)

# ── Coverage sprints that spent their attempts ──────────────────────────────────
spent = lambda extra=(), l=TWO, names=("m1", "mcov1-1"), at=1: start(l) + [*OPEN, *SCENES, ids(*names), column(f"current_milestone={at}"), running(at, "t1", 2), *extra]
scenario("a partial close: seven gaps stay queued", spent([column("pending_coverage_gaps='[\"a lamp\",\"a storm\",\"a horn\",\"a boat\",\"a gull\",\"a tide\",\"a rope\"]'")]) + end("t1", "failed", "no") + [wait(100_000)])
scenario("a partial close: a stop is recorded", spent([["onTell", "", "UPDATE campaigns SET last_error='x'"], sql("CREATE TRIGGER late AFTER UPDATE ON campaigns WHEN NEW.stop_requested_at IS NULL BEGIN UPDATE campaigns SET stop_requested_at={@9000} WHERE id=NEW.id; END")]) + end("t1", "failed", "no") + [wait(100_000)])
closing = dict(l=THREE, names=("m1", "mfinal-2", "mcov1-1"), at=2)
final_green = settings((1, "status", "'green'"))
scenario("a partial close: the requirements stay open", spent([final_green, put("resolve", {"all": "open"}), settings((2, "coverageGap", "'the storm never comes'"))], **closing) + end("t1", "failed", "no") + [wait(HOUR)], reviewer=True, attach=True)
scenario("a partial close: every requirement is closed", spent([final_green, settings((2, "coverageGap", "'the storm never comes'"))], **closing) + end("t1", "failed", "no") + [wait(HOUR)], reviewer=True, attach=True)
scenario("a partial close: the resolver throws", spent([final_green, put("resolve", {"throws": "away"}), settings((2, "coverageGap", "'the storm never comes'"))], **closing) + end("t1", "failed", "no") + [wait(HOUR)], reviewer=True, attach=True)
scenario("a partial close: the review moves the campaign on", spent([final_green, put("reviewSql", "UPDATE campaigns SET stop_generation=5 WHERE id='{id1}'")], **closing) + end("t1", "failed", "no") + [wait(HOUR)], reviewer=True, attach=True)
scenario("a coverage sprint ends with the attempts of an outage", spent([["quota", "claude"]]) + end("t1", "failed", "429 quota exhausted") + [wait(3 * HOUR)])

# ── A task store that fails once, and what the sprint's own row says late ───────
for method in ["getStatus", "findLineageRootId", "isInLineage"]:
    for nth in range(1, 9):
        down = put("throws", [f"{method}#{nth}"])
        scenario(f"a green sprint, {method} {nth} fails", start() + [down] + done("t1", verification={"testsGreen": True, "detail": "9 of 9 passed", "unfiltered": True}) + [wait(HOUR)])
        scenario(f"a sprint out of time, {method} {nth} fails", start() + [wait(7 * HOUR), down] + later("r1", status="executing"))
for nth in range(1, 7):
    scenario(f"a sprint out of time, lineage read {nth} fails", start() + [wait(7 * HOUR), put("throws", [f"findLatestLineageTask#{nth}"])] + later("r1", status="executing"))
scenario("cancelled with a reason that came late", start() + [["task", "t1", {"status": "cancelled"}], ["emit", "task:cancelled", "t1", "stopped\nEVIDENCE UNAVAILABLE — no tool for it in this run: a phone"], ["task", "t1", {"cancelReason": "user"}], put("throws", ["lineageHasDeliberateStop"]), wait(100_000)])
scenario("a newer task cancelled with a reason", start() + [put("throws", ["lineageHasDeliberateStop"]), ["task", "t1", {"status": "failed"}], ["emit", "task:failed", "t1", "broke"], ["task", "r1", {"parentId": "t1", "status": "cancelled", "cancelReason": "user"}], wait(100_000)])
scenario("a stop waits behind a settle, then the campaign is another generation", start() + [["task", "t1", {"status": "completed"}], ["emit", "task:completed", "t1", "done"], ["task", "t1", {"status": "cancelled", "cancelReason": "user"}], ["emit", "task:cancelled", "t1", ""], column("stop_generation=4"), wait(100_000)])
scenario("a stop waits behind a settle, then the sprint is another", start() + [["task", "t1", {"status": "completed"}], ["emit", "task:completed", "t1", "done"], ["task", "t1", {"status": "cancelled", "cancelReason": "user"}], ["emit", "task:cancelled", "t1", ""], ["task", "x9", {"status": "executing"}], settings((0, "taskId", "'x9'")), wait(100_000)])
scenario("a stop waits behind a settle, then the campaign has ended", start() + [["task", "t1", {"status": "completed"}], ["emit", "task:completed", "t1", "done"], ["task", "t1", {"status": "cancelled", "cancelReason": "user"}], ["emit", "task:cancelled", "t1", ""], column("state='failed'"), wait(100_000)])
scenario("a stop waits behind a settle, then the ladder is empty", start() + [["task", "t1", {"status": "completed"}], ["emit", "task:completed", "t1", "done"], ["task", "t1", {"status": "cancelled", "cancelReason": "user"}], ["emit", "task:cancelled", "t1", ""], column("milestones_json='[]'"), wait(100_000)])
scenario("two settles of one task", start() + [["task", "t1", {"status": "completed"}], ["emit", "task:completed", "t1", "done"], ["emit", "task:completed", "t1", "done again"], wait(100_000)])
scenario("two settles of one draft", [["attach"], TWO, say(IDEA), ["file", "docs/New_GDD.md", GDD], ["task", "t1", {"status": "completed"}], ["emit", "task:completed", "t1", "docs/New_GDD.md"], ["emit", "task:completed", "t1", "docs/New_GDD.md"], wait(100_000)])
scenario("a draft completed without a word", [["attach"], TWO, say(IDEA)] + later("r1", status="completed"))
scenario("time box: the attempt ends while the warning is sent", start() + [wait(7 * HOUR), ["onTell", "narrowing", "SELECT 1", "r1", {"status": "completed", "result": "done"}], *later("r1", status="executing")])
scenario("time box: the cancel fails on the first rung", start() + [wait(7 * HOUR), ["task", "r1", {"parentId": "t1", "status": "executing"}], put("throws", ["cancel#1"]), *later("r1", status="executing")])
scenario("time box: no self-revival is left", start() + [column("implementation_revives=9"), settings((0, "timeBoxEscalations", 2), (0, "attempts", 2)), wait(7 * HOUR)] + end("t1", "failed", "slow") + [wait(HOUR)])

# ── A document with rules, judged row by row ────────────────────────────────────
RULES = "# Lighthouse — Game Design Document\n\n## Loop\n- LP-1: The lamp must be lit before a ship arrives.\n- LP-2: The keeper must trim the wick every night.\n- LP-3: The horn must sound in fog.\n- LP-4: A wrecked ship must end the night.\n- LP-5: The tide must rise at most 3 metres.\n\n## Controls\nMouse and keyboard. Escape must open the pause menu.\n\n## Win\nThree nights without a wreck must show the win screen.\n"
slow = lambda a, b, *more: sum([[wait(7 * HOUR), *end(f"t{i}", "failed", "slow"), *more] for i in range(a, b)], [])
FIVE = "the runtime threw"
threw = {"detail": "", "runIntegrity": {"terminalKeys": ["error"], "worst": "error", "infrastructureErrors": 1, "workerModels": []}}
quota = {"detail": "no run", "runIntegrity": {"terminalKeys": ["provider_quota"], "worst": "provider_quota", "workerModels": ["m"]}}
for mode in ["shadow", "on"]:
    opts = dict(scopeGateMode=mode, author="writer")
    scenario(f"rules {mode}: a sprint out of time, again and again", start(TWO, RULES) + slow(1, 8) + [wait(HOUR)], **opts)
    scenario(f"rules {mode}: the last sprint out of time", start(ONE, RULES) + slow(1, 6) + [wait(HOUR)], **opts)
    scenario(f"rules {mode}: two rows only, out of time", start(TWO, RULES.replace("- LP-3: The horn must sound in fog.\n- LP-4: A wrecked ship must end the night.\n- LP-5: The tide must rise at most 3 metres.\n", "")) + slow(1, 6), **opts)
    scenario(f"rules {mode}: failed until it is parked", start(TWO, RULES) + sum([end(f"t{i}", "failed", "broke") for i in range(1, 9)], []) + [wait(HOUR)], **opts)
    scenario(f"rules {mode}: finished again and again", start(TWO, RULES) + proofs + SCENES + sum([played + done(f"t{i}") for i in range(1, 12)], []) + [wait(HOUR)], reviewer=True, **opts, **ALL)
    scenario(f"rules {mode}: too many for the ledger", start(TWO, RULES) + done("t1") + done("t2") + done("t3"), maxRequirementRows=2, **opts)
    scenario(f"rules {mode}: the machinery threw", start(TWO, RULES) + sum([end(f"t{i}", "failed", FIVE, verification=threw) for i in range(1, 8)], []) + [wait(HOUR)], **opts)
    scenario(f"rules {mode}: a quota ended the run", start(TWO, RULES) + done("t1", verification=quota) + end("t2", "failed", "stopped", verification=quota) + [wait(HOUR)], **opts)
    scenario(f"rules {mode}: the document cannot be read at the settle", start(TWO, RULES) + [column("gdd_text='# x',requirements_json='{'")] + done("t1") + end("t2", "failed", "no"), **opts)
    passed = column("requirements_json=replace(replace(requirements_json,'\"status\":\"open\"','\"status\":\"waived\"'),'\"status\":\"drafted\"','\"status\":\"waived\"')")
    quote = {"ok": True, "model": "reader", "text": "VERDICT: READY\n" + json.dumps({"weakChecks": [], "missing": [{"gddQuote": "The keeper lights the lamp before the ships arrive, every night, and trims the wick.", "why": "no row says it"}]}), "ms": 5}
    gate(f"rules {mode}: the review finds a rule nobody held", change=[put("review", quote)], rounds=4, reviewer=True, after=[wait(HOUR)], **opts)
    gate(f"rules {mode}: every row is waived", gdd=RULES, change=[passed], rounds=3, reviewer=True, then={1: [passed], 2: [passed]}, **opts)
    gate(f"rules {mode}: gaps are found while the sprint is parked", l=TWO, gdd=RULES, change=[settings((1, "status", "'green'")), column("current_milestone=1"), running(1, "t1", 2), put("audit", [["no foghorn is heard"], []]), put("resolve", {"all": "open"})], rounds=8, after=[wait(HOUR)], **opts)

# ── More of the delivery gate ───────────────────────────────────────────────────
one_dead = lambda name, said: {"verdict": PLAY, "byArtifact": {name: said}}
gate("phones: the second is not played", gdd=PHONES, change=[two_builds, put("player", one_dead("game.ipa", {}))])
gate("phones: the second crashes", gdd=PHONES, change=[two_builds, put("player", one_dead("game.ipa", {"throws": "it crashed at once " + "x" * 200}))])
gate("phones: the second cannot run here", gdd=PHONES, change=[two_builds, put("player", one_dead("game.ipa", {"throws": "it is not a player this machine can run"}))])
gate("phones: the second cannot run here, short", gdd=PHONES, change=[two_builds, put("player", one_dead("game.ipa", {"throws": "nothing was played"}))])
gate("phones: the second cannot run here, with a device stage", gdd=PHONES, change=[two_builds, put("player", one_dead("game.ipa", {"throws": "nothing was played"}))], installer=True)
gate("phones: the first is not played", gdd=PHONES, change=[two_builds, put("player", one_dead("game.apk", {}))])
gate("phones: the players without receipts", gdd=PHONES, change=[two_builds], receiptsExpected=True)
gate("phones: many levels", gdd=PHONES + "\n## Numbers\nThe game has 3 levels.\n", change=[two_builds, put("player", {"verdict": {**PLAY, "record": {**RECORD, "sessionCount": 3}}})])
gate("phones: the second is played at last", gdd=PHONES, change=[two_builds, put("player", one_dead("game.ipa", {}))], then={1: [put("player", {"verdict": PLAY})]})
def device(kind="simulator", note=None, **said):
    verdict = {"ok": True, "installed": True, "launched": True, "stillRunning": True, "reasons": [], "watchSeconds": 20, "target": {"kind": kind, "name": "One", "id": "d1"}, **said}
    return {"content": "Installed.\n```json\n" + json.dumps(verdict) + "\n```\n", **({} if note is None else {"note": note})}
no_play = put("player", {"throws": "nothing was played"})
absent = device(installed=False, launched=False, reasons=["it was built for a device"])
crashed = device("emulator", stillRunning=False)
stage = lambda name, answers, more=(), **options: gate(f"device: {name}", gdd=PHONES, change=[two_builds, no_play, put("install", answers), *more], installer="simulator", **options)
stage("one crashes, then stays up", {"android": device("emulator", stillRunning=False, crashLines=["FATAL one", "FATAL two"]), "ios": device()}, then={1: [put("install", {"android": device("emulator", note="the emulator was started for it"), "ios": device()})], 2: [put("install", {})]})
stage("no export can be asked for", {"android": device("emulator"), "ios": absent}, [put("simulator", {"unavailable": "no simulator export could be asked for: the builder has no such option"})])
stage("the export is not made", {"android": crashed, "ios": {**absent, "note": "the default simulator"}}, [put("simulator", {"ran": True, "ok": False, "detail": "no simulator module"})], then={1: [put("install", {"android": crashed, "ios": absent})]})
stage("the export throws", {"android": crashed, "ios": absent}, [put("simulator", {"throws": "the builder went away"})])
stage("the export is made without a receipt", {"android": crashed, "ios": absent}, [put("simulator", {"ran": True, "ok": True, "artifactPath": "Builds/sim.app"})], then={1: [put("install", {"android": crashed, "ios": {**absent, "note": "the default simulator"}})]})
for call in ["play", "audit"]:
    gate(f"the project moves during the {call}", before=repo(["file", "docs/GDD.md", GDD], *SCENES), change=[*work(), put("commitOn", call)], rounds=1, after=sum([work(f"Assets/L{i}.cs", f"class L{i} {{}}\n") + played + done(f"t{i}") for i in range(2, 5)], []))
gate("the look fails to be read", gdd=LOOK, change=[put("vision", {"text": "MATCH: no"}), *fresh, put("throws", ["findLineageRootId"])], vision=True, then={1: fresh, 2: fresh})
gate("the look does not match twice over an old remark", gdd=LOOK, change=[put("vision", {"text": "It is a square.\nMATCH: no"}), *fresh, settings((0, "prompt", "'Build it.\n\nLOOK DOES NOT MATCH THE GDD: an old remark'"))], vision=True, then={1: fresh, 2: fresh})
gate("a capability gap past its repairs, in the last sprint", l=TWO, change=[ids("mcov1-1", "m2"), settings((0, "status", "'failed'"), (0, "coverageGap", spent_gap), (1, "capabilityGap", "'a real phone'")), column("current_milestone=1"), running(1, "t1"), put("resolve", {"all": "open"})], rounds=4)
gate("a bounce of the old form", change=[settings((0, "deliveryVerificationBounced", "json('true')")), put("build", {"ran": True, "ok": False})])
gate("told before that sourcing is blind", l=TWO, change=[settings((1, "assetSourcingBlindTold", "json('true')"))], rounds=0, after=done("t1", verification={"testsGreen": True, "detail": "ok", "assetSourcingBlind": "no session"}))

# ── A last sprint that was proven before the work it followed ───────────────────
late = dict(l=THREE, names=("m1", "mfinal-2", "mcov1-1"), at=2)
gap = settings((2, "coverageGap", "'the storm never comes'"))
for name, more, options in [
    ("proven again", [], {}),
    ("the gap stays open", [put("resolve", {"all": "open"})], {}),
    ("a repair is owed for good", [put("resolve", {"all": "open"}), settings((1, "attempts", 9))], {}),
    ("the structure is refused", flat(14), {}),
    ("without a review", [], {"reviewer": False}),
]:
    scenario(f"an old final: {name}", spent([final_green, gap, *proofs, *more], **late) + end("t1", "failed", "no") + played + done("t2") + played + done("t3") + [wait(HOUR)], **{**ALL, "reviewer": True, **options})
# The final is green and stands behind the sprint for a gap, so nothing is left to run.
dead = dict(l=THREE, names=("m1", "mcov1-1", "mfinal-2"), at=1)
nothing_left = [settings((2, "status", "'green'"), (1, "coverageGap", "'the storm never comes'"))]
STOPPED = "CREATE TRIGGER late AFTER UPDATE ON campaigns WHEN NEW.stop_requested_at IS NULL AND NEW.milestones_json LIKE '%spent it%' BEGIN UPDATE campaigns SET stop_requested_at={@9000} WHERE id=NEW.id; END"
for name, more in [("the gaps stay open", [put("resolve", {"all": "open"})]), ("the gaps are closed", []), ("the structure is refused", flat(14)), ("a stop is recorded", [sql(STOPPED)]), ("the channel is down", [put("tellFails", True)]), ("the resolver throws", [put("resolve", {"throws": "away"})]), ("the review moves the campaign on", [put("reviewSql", "UPDATE campaigns SET stop_generation=5 WHERE id='{id1}'")])]:
    scenario(f"nothing left to run: {name}", spent([*nothing_left, *more], **dead) + end("t1", "failed", "spent it") + [wait(HOUR)], reviewer=True, attach=True)
scenario("nothing left to run: the final was never passed", spent([*nothing_left, settings((2, "status", "'failed'"), (2, "attempts", 9))], **dead) + end("t1", "failed", "spent it") + [wait(HOUR)], reviewer=True, attach=True)
scenario("nothing left to run: the final was never passed and the structure is refused", spent([*nothing_left, settings((2, "status", "'failed'"), (2, "attempts", 9)), *flat(14)], **dead) + end("t1", "failed", "spent it") + [wait(HOUR)], reviewer=True, attach=True)
scenario("a queued gap goes before a green final, which runs again", spent([*nothing_left, *proofs, settings((2, "visualBounces", 1), (2, "taskId", "'t0'")), column("pending_coverage_gaps='[\"a lamp\"]'")], **dead) + end("t1", "failed", "no") + played + done("t2") + played + done("t3"), **ALL)
scenario("nothing left to run: the ladder ends in no sprint for a gap", start() + [column("implementation_revives=9"), settings((0, "attempts", 9))] + end("t1", "failed", "no") + [wait(HOUR)])
scenario("nothing left to run: seven gaps and no name", spent([column("pending_coverage_gaps='[\"a lamp\"]'"), *nothing_left], **dead) + end("t1", "failed", "no") + [wait(HOUR)])

pathlib.Path(__file__).with_name("held-out-scenarios.json").write_text(json.dumps(scenarios, indent=1) + "\n")
print(len(scenarios), len({s["name"] for s in scenarios}))
