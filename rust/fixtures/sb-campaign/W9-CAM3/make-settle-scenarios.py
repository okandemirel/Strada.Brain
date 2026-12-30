#!/usr/bin/env python3
"""Writes settle-scenarios.json: every way a task can end, for drafts and for milestones."""
import json, pathlib

GDD = "# Lighthouse — Game Design Document\n\n## Loop\nThe keeper lights the lamp before the ships arrive, every night, and trims the wick.\n\n## Controls\nMouse and keyboard. Click to light, hold to trim. Escape opens the pause menu.\n\n## Win\nThree nights without a wreck.\n"
IDEA = "Build this game from scratch: a roguelike deck-builder about time-traveling chefs, with daily runs and a lighthouse."


def ladder(*prompts):
    return ["set", "ladder", {"milestones": [
        {"title": f"Sprint {i + 1}", "prompt": p, "coveredSections": ["Loop"], "deliverables": ["a scene"]}
        for i, p in enumerate(prompts)],
        "excluded": [], "uncoveredSections": [], "totalSections": 3, "minMilestones": 1, "maxMilestones": 4}]


TWO = ladder("Build the loop.", "Build the ending.")
ONE = ladder("Build the whole game.")
say = lambda text: ["msg", "c1", "u1", text]
sql = lambda text: ["sql", text]
column = lambda text, n=1: sql(f"UPDATE campaigns SET {text} WHERE id='{{id{n}}}'")
start = lambda l=TWO: [["attach"], l, ["file", "docs/GDD.md", GDD], say("Build the game from the GDD at docs/GDD.md")]


def end(task, status, output="done", **more):
    """The task takes a status, the event is heard and the settle delay passes."""
    return [["task", task, {"status": status, **more}], ["emit", f"task:{status}", task, output], ["advance", 6_000 if status == "completed" else 100_000]]


def done(task, output="Sprint finished.", **more):
    return end(task, "completed", output, **more)


scenarios = []


def scenario(name, steps, **options):
    scenarios.append({"name": name, "options": options, "steps": steps})


# ── A milestone that is not the last ────────────────────────────────────────────
scenario("sprint green, the next one starts, then nothing proves the last", start() + done("t1") + done("t2") + done("t3") + done("t4") + done("t5") + [["advance", 900_000]] + done("t6"))
scenario("completed with a terminal failure report", start() + done("t1", "I was unable to complete the task. Task failed: the build tool crashed.") + done("t2", "Task failed."))
scenario("completed with a red test verdict", start() + done("t1", verification={"testsGreen": False, "detail": "2 of 9 tests failed", "failedTests": ["A.One", "A.Two"]}) + done("t2", verification={"testsGreen": True, "detail": "9 of 9 tests passed", "unfiltered": True}))
RED = {"total": 9, "passed": 7, "failed": 2, "skipped": 0, "unfiltered": True, "failedTests": ["A.One", "A.Two", "A.Three", "A.Four", "A.Five", "A.Six", "A.Seven"]}
scenario("completed over a red run record", start() + [["file", "Recordings/tests/playmode-last.json", json.dumps(RED)]] + done("t1") + [["file", "Recordings/tests/playmode-last.json", "not json"]] + done("t2"))
scenario("a run record that is green, then one without a time", start() + [["file", "Recordings/tests/playmode-last.json", json.dumps({"total": 4, "passed": 4, "failed": 0, "skipped": 0, "unfiltered": True})]] + done("t1") + done("t2"))
scenario("blind asset sourcing is told once", start() + done("t1", verification={"testsGreen": True, "detail": "ok", "assetSourcingBlind": "the library is not linked"}) + done("t2", verification={"testsGreen": True, "detail": "ok", "assetSourcingBlind": "the library is not linked"}))
scenario("visual evidence is demanded once", start(ladder("Build the loop. Capture a frame.", "Build the ending.")) + done("t1") + done("t2"))
scenario("visual evidence found", start(ladder("Build the loop. Capture a frame.", "Build the ending.")) + [["advance", 1_000], ["file", "Recordings/frame-001.png", "png"]] + done("t1"))
scenario("a sprint that changes only documents", start() + [["file", "notes/plan.md", "# plan"]] + done("t1") + done("t2"))
scenario("compile fails until the bounces are spent", start() + [["set", "compile", {"ok": False, "ran": True, "errors": 3, "detail": "CS1002: ; expected"}]] + done("t1") + done("t2") + done("t3") + done("t4"), compile=True)
scenario("compile check does not run", start() + [["set", "compile", {"ok": False, "ran": False, "detail": "no editor"}]] + done("t1") + done("t2"), compile=True)

# ── Failed, blocked, paused, cancelled, outage, shutdown ───────────────────────
scenario("failed until the attempts are spent, then revived, then stopped", start() + end("t1", "failed", "NullReferenceException in the lamp") + end("t2", "failed", "still broken") + [["advance", 3_600_000]] + end("t3", "failed", "broken") + end("t4", "failed", "broken") + [["advance", 3_600_000]] + end("t5", "failed", "broken") + end("t6", "failed", "broken") + [["advance", 3_600_000]] + end("t7", "failed", "broken") + end("t8", "failed", "broken"))
scenario("failed once with retry plumbing in the output", start() + end("t1", "failed", "Reaped: no progress signal for 60 minutes. Auto-retry 1/3 in ~30s") + end("t2", "failed", ""))
scenario("blocked is nudged once", start() + end("t1", "blocked", "Which art style should I use?") + end("t2", "blocked", "Which art style?") + end("t3", "blocked", "Which?"))
scenario("paused is left alone until it moves", start() + end("t1", "paused", "paused by the executor") + [["advance", 900_000]] + end("t1", "completed", "done"))
scenario("waiting for input", start() + end("t1", "waiting_for_input", "what now?") + [["advance", 900_000]])
scenario("cancelled by a person", start() + end("t1", "cancelled", "", cancelReason="user", deliberate=True) + [["advance", 900_000]])
scenario("cancelled by nobody", start() + end("t1", "cancelled", "") + end("t2", "cancelled", "") + [["advance", 3_600_000]])
scenario("cancelled as superseded", start() + end("t1", "cancelled", "", cancelReason="superseded"))
scenario("provider outage waits and resubmits", start() + [["quota", "claude"]] + end("t1", "failed", "All providers are unavailable: 429 quota exhausted") + [["advance", 7_200_000]])
scenario("outage with the attempts spent parks the campaign", start() + end("t1", "failed", "broke") + [["quota", "claude"]] + end("t2", "failed", "429 quota exhausted on every provider") + [["advance", 7_200_000]])
scenario("blocked because no provider answers", start() + end("t1", "blocked", "blocked:provider_unavailable — 429 quota exhausted") + [["advance", 7_200_000]])
scenario("shutdown charges nothing", start() + end("t1", "failed", "[strada:interrupted=system] shutting down") + end("t2", "cancelled", "[strada:interrupted=system] shutting down"))
scenario("the time box is narrowed, then ends it", start() + [["advance", 21_700_000]] + end("t1", "failed", "slow") + [["advance", 21_700_000]] + end("t2", "failed", "slow") + [["advance", 21_700_000]] + end("t3", "failed", "slow") + [["advance", 21_700_000]] + end("t4", "failed", "slow"))
scenario("an outage past the time box", start() + [["advance", 21_700_000], ["quota", "claude"]] + end("t1", "failed", "429 quota exhausted"))

# ── Retried tasks, lost tasks, restarts between a write and a settle ────────────
scenario("the executor's own retry is waited for", start() + [["task", "t1", {"status": "failed", "error": "Auto-retry 1/3 in ~10m"}], ["emit", "task:failed", "t1", "Auto-retry 1/3 in ~10m"], ["advance", 700_000], ["advance", 1_200_000]])
scenario("a retry that arrives is adopted", start() + [["task", "t1", {"status": "failed", "error": "Auto-retry 1/3 in ~30s"}], ["emit", "task:failed", "t1", "Auto-retry 1/3 in ~30s"], ["task", "r1", {"parentId": "t1", "status": "executing"}], ["advance", 700_000]] + end("r1", "completed", "done"))
scenario("an event for a task nobody owns", start() + end("zz", "completed") + end("t1", "completed") + end("t1", "completed"))
for status in ["completed", "failed", "blocked", "cancelled", "paused", "executing"]:
    scenario(f"restart with the sprint's task {status} and no event", start() + [["task", "t1", {"status": status, "result": "the result", "error": "the error"}], ["restart"], ["advance", 100_000]])
scenario("restart after the event, before the settle", start() + [["task", "t1", {"status": "completed", "result": "done"}], ["emit", "task:completed", "t1", "done"], ["restart"], ["advance", 100_000]])
scenario("restart with the task gone", start() + [column("milestones_json=replace(milestones_json,'\"taskId\":\"t1\"','\"taskId\":\"gone\"')"), ["restart"], ["advance", 100_000]])
scenario("cancelled while the settle waits", start() + [["task", "t1", {"status": "completed"}], ["emit", "task:completed", "t1", "done"], ["cancelCmd", "c1", "u1"], ["advance", 6_000]])

# ── The last sprint and delivery ────────────────────────────────────────────────
scenario("nothing proves the last sprint", start(ONE) + done("t1") + done("t2") + done("t3") + [["advance", 900_000]] + done("t4") + [["advance", 900_000]] + done("t5") + [["advance", 900_000]] + done("t6") + [["advance", 900_000]] + done("t7") + [["advance", 900_000]] + done("t8"))
PLAY = {"ok": True, "reasons": [], "scene": "Main", "session": 1, "outcome": "Won", "autoStarted": False, "actions": 12, "frames": {"count": 30, "flat": 0, "maxMotionShare": 0.4}, "sessionCount": 1}
GOOD = {"record": {"total": 9, "passed": 9, "failed": 0, "skipped": 0, "unfiltered": True}}
ALL = dict(compile=True, builder=True, playmode=True, player=True)
proofs = [["set", "playmode", GOOD], ["set", "build", {"ran": True, "ok": True, "target": "StandaloneOSX", "artifactPath": "Builds/game.bin", "sizeBytes": 12}], ["set", "player", {"verdict": PLAY}]]
played = lambda at: [["advance", 1_000], ["file", "Recordings/playthrough/playthrough-verdict.json", json.dumps(PLAY)]]
scenario("every proof stands", start(ONE) + proofs + played(0) + done("t1") + played(1) + done("t2") + played(2) + done("t3"), **ALL)
scenario("the player is not built", start(ONE) + proofs + [["set", "build", {"ran": True, "ok": False, "reasons": ["missing scene"]}]] + played(0) + done("t1") + played(1) + done("t2") + played(2) + done("t3") + [["advance", 900_000]], **ALL)
scenario("the player fails its play-through", start(ONE) + proofs + [["set", "player", {"verdict": {**PLAY, "ok": False, "reasons": ["no input"]}}]] + played(0) + done("t1") + played(1) + done("t2"), **ALL)
scenario("the player is never played", start(ONE) + proofs + [["set", "player", {}]] + played(0) + done("t1") + played(1) + done("t2"), **ALL)
scenario("the suite is red at the gate", start(ONE) + proofs + [["set", "playmode", {"record": {**GOOD["record"], "passed": 8, "failed": 1, "failedTests": ["A.One"]}}]] + played(0) + done("t1") + played(1) + done("t2"), **ALL)
scenario("the suite cannot run", start(ONE) + proofs + [["set", "playmode", {"throws": "editor is locked"}]] + played(0) + done("t1") + played(1) + done("t2"), **ALL)

# ── Coverage sprints that spent their attempts ──────────────────────────────────
ids = lambda *names: column("milestones_json=" + "".join("json_set(" for _ in names) + "milestones_json" + "".join(f",'$[{i}].id','{n}')" for i, n in enumerate(names)))
green0 = column("milestones_json=json_set(milestones_json,'$[0].status','green')")
THREE = ladder("Build the loop.", "Close the first gap.", "Close the second gap.")
spent = column("milestones_json=json_set(milestones_json,'$[1].attempts',2)")
scenario("a gap sprint moves on to the next gap", start(THREE) + [ids("m1", "mcov1-1", "mcov1-2"), green0, column("current_milestone=1"), column("milestones_json=json_set(milestones_json,'$[1].taskId','t1','$[1].taskIds',json('[\"t1\"]'),'$[1].status','running','$[1].attempts',2)")] + end("t1", "failed", "the lamp still does not light"))
last_gap = lambda extra=(): start(TWO) + [ids("m1", "mcov1-1"), green0, column("current_milestone=1"), column("milestones_json=json_set(milestones_json,'$[1].taskId','t1','$[1].taskIds',json('[\"t1\"]'),'$[1].status','running','$[1].attempts',2)"), *extra]
scenario("the last gap sprint ends in a final proof sprint", last_gap() + end("t1", "failed", "no") + done("t2"))
scenario("queued gaps are drained before the final proofs", last_gap([column("pending_coverage_gaps='[\"a second lamp\",\"a storm\"]'")]) + end("t1", "failed", "no"))
scenario("a cancelled gap sprint delivers nothing", last_gap() + end("t1", "cancelled", ""))
final = column("milestones_json=json_set(milestones_json,'$[0].status','green')")
scenario("a pending final proof sprint is run", start(THREE) + [ids("m1", "mfinal-2", "mcov1-1"), green0, column("current_milestone=2"), column("milestones_json=json_set(milestones_json,'$[2].taskId','t1','$[2].taskIds',json('[\"t1\"]'),'$[2].status','running','$[2].attempts',2)")] + end("t1", "failed", "no"))
scenario("a failed final proof ends without delivery", start(THREE) + [ids("m1", "mfinal-2", "mcov1-1"), green0, column("milestones_json=json_set(milestones_json,'$[1].status','failed','$[1].attempts',2)"), column("current_milestone=2"), column("milestones_json=json_set(milestones_json,'$[2].taskId','t1','$[2].taskIds',json('[\"t1\"]'),'$[2].status','running','$[2].attempts',2)")] + end("t1", "failed", "no"))

# ── Drafts ──────────────────────────────────────────────────────────────────────
idea = lambda: [["attach"], TWO, say(IDEA)]
written = ["file", "docs/GDD.md", GDD]
scenario("draft written and approved", idea() + [written] + done("t1", "I wrote docs/GDD.md.") + [say("evet")])
scenario("draft completed without a document", idea() + done("t1", "Here is my plan.") + done("t2", "Still thinking.") + done("t3", "No file.") + done("t4", "No file."))
scenario("draft completed with a terminal failure report", idea() + done("t1", "Task failed: nothing was written.") + done("t2", "Task failed.") + done("t3", "Task failed."))
for status, output in [("failed", "broke"), ("blocked", "which genre?"), ("cancelled", ""), ("paused", "paused"), ("waiting_for_input", "which?")]:
    scenario(f"draft {status}", idea() + end("t1", status, output) + [["advance", 900_000]] + end("t2", status, output) + [["advance", 900_000]] + end("t3", status, output) + [["advance", 900_000]])
scenario("draft cancelled by a person", idea() + end("t1", "cancelled", "", cancelReason="user", deliberate=True))
scenario("draft in a provider outage", idea() + [["quota", "claude"]] + end("t1", "failed", "429 quota exhausted on every provider") + [["advance", 7_200_000]])
scenario("draft interrupted by a shutdown", idea() + end("t1", "failed", "[strada:interrupted=system] shutting down"))
scenario("draft with a retry promised", idea() + [["task", "t1", {"status": "failed", "error": "Auto-retry 1/3 in ~10m"}], ["emit", "task:failed", "t1", "Auto-retry 1/3 in ~10m"], ["advance", 700_000], ["advance", 90_000_000]])
for status in ["completed", "failed", "cancelled", "paused"]:
    scenario(f"restart with the draft's task {status}", idea() + [written, ["task", "t1", {"status": status, "result": "I wrote docs/GDD.md.", "error": "it broke"}], ["restart"], ["advance", 100_000]])

# ── The kill at each durable write of a settle, then one restart ────────────────
# After the Nth write of the campaign row every later one is refused, as if the process died
# there; the triggers go and a new manager takes up the same stores.
def killed(writes):
    return [sql("CREATE TABLE crash(n INTEGER)"), sql(f"INSERT INTO crash VALUES({writes})"),
            sql("CREATE TRIGGER die BEFORE UPDATE ON campaigns WHEN (SELECT n FROM crash)<=0 BEGIN SELECT RAISE(ABORT,'killed'); END"),
            sql("CREATE TRIGGER counted AFTER UPDATE ON campaigns BEGIN UPDATE crash SET n=n-1; END")]


revived = [sql("DROP TRIGGER die"), sql("DROP TRIGGER counted"), ["restart"], ["advance", 100_000], ["advance", 100_000]]


def matrix(name, before, settle, writes, **options):
    for n in range(writes):
        scenario(f"killed after {n} writes: {name}", before + killed(n) + settle + revived, **options)


matrix("a green sprint", start(), done("t1"), 6)
matrix("a failed sprint", start(), end("t1", "failed", "broke"), 4)
matrix("a failed sprint on its last attempt", start() + end("t1", "failed", "broke"), end("t2", "failed", "broke"), 4)
matrix("a sprint a person cancelled", start(), end("t1", "cancelled", "", cancelReason="user", deliberate=True), 3)
matrix("a sprint in an outage", start() + [["quota", "claude"]], end("t1", "failed", "429 quota exhausted"), 4)
matrix("a blocked sprint", start(), end("t1", "blocked", "which?"), 4)
matrix("the last sprint with every proof", start(ONE) + proofs + played(0) + done("t1") + played(1) + done("t2"), played(2) + done("t3"), 14, **ALL)
matrix("the last gap sprint", last_gap(), end("t1", "failed", "no"), 6)
matrix("a finished draft", idea() + [written], done("t1", "I wrote docs/GDD.md."), 4)
matrix("a failed draft", idea(), end("t1", "failed", "broke"), 4)

pathlib.Path(__file__).with_name("settle-scenarios.json").write_text(json.dumps(scenarios, indent=1) + "\n")
print(len(scenarios))
