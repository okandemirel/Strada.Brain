# Writes scenarios.json, the input of record-manager.ts.
import base64, json

LADDER = {"milestones": [
    {"title": "Sprint 1 — core loop", "prompt": "Build the loop. Capture a frame.", "coveredSections": ["Loop", "Controls"], "deliverables": ["a scene"]},
    {"title": "Sprint 2 — ending", "prompt": "Build the ending.", "coveredSections": [], "deliverables": []}],
    "excluded": ["multiplayer"], "uncoveredSections": ["Audio"], "totalSections": 3, "minMilestones": 2, "maxMilestones": 4}
GDD = "# Lighthouse — Game Design Document\n\n## Loop\nThe keeper lights the lamp before the ships arrive, every night, and trims the wick.\n\n## Controls\nMouse and keyboard. Click to light, hold to trim. Escape opens the pause menu.\n\n## Win\nThree nights without a wreck.\n"
IDEA = "Build this game from scratch: a roguelike deck-builder about time-traveling chefs, with daily runs and a lighthouse."
doc = {"type": "document", "name": "GDD.md", "b64": base64.b64encode(GDD.encode()).decode()}
say = lambda text, user="u1", chat="c1", att=None: ["msg", chat, user, text] + ([att] if att else [])
ladder = ["set", "ladder", LADDER]
state = lambda s, n=1: ["sql", f"UPDATE campaigns SET state='{s}' WHERE id='{{id{n}}}'"]
start = [ladder, ["file", "docs/GDD.md", GDD], say("Build the game from the GDD at docs/GDD.md")]
idea_gate = [ladder, say(IDEA), state("awaiting-approval"), ["file", "docs/GDD.md", GDD],
             ["sql", "UPDATE campaigns SET gdd_path='docs/GDD.md' WHERE id='{id1}'"]]
named = ["set", "named", {"docs/GDD.md": {"text": GDD, "path": "docs/GDD.md", "source": "docs/GDD.md"}}]
S = []
def scenario(name, steps, **options):
    S.append({"name": name, "options": options, "steps": steps})

scenario("idea, stranger ignored, revisions to the budget", [say(IDEA), state("awaiting-approval"),
    say("evet", "u2"), say("what is the weather"), say("revise: harder"), state("awaiting-approval"),
    say("revizyon — shorter"), state("awaiting-approval"), say("change: more"), state("awaiting-approval"), say("change: again"),
    say("kampanya devam", "u2"), say("kampanya devam"), say("campaign cancel"), say("campaign cancel"), say("kampanya iptal", "u1", "c9")])
scenario("idea approved, planned, cancelled and revived", idea_gate + [say("evet"), ["status", "c1"], ["rows", "c1"],
    say("cancel the campaign", "u2"), say("cancel the campaign"), ["status", None], say("campaign resume please", "u2"), say("campaign resume please"),
    say("campaign resume"), ["cancelCmd", "c1", "u1"], ["reviveCmd", "c1", "u1"], ["reviveCmd", "c2", "u1"]])
scenario("approval with nothing to approve", [say(IDEA), state("awaiting-approval"), say("onay")])
scenario("revive says nothing when the submit does not run", idea_gate + [say("evet"), say("kampanya durdur"), ["set", "submitRuns", False], ["set", "ledgerNote", "ledger note"], say("kampanya devam")])
scenario("gdd attachment, asked plainly", [ladder, say("build the game in this GDD", "u1", "c1", [doc])])
scenario("gdd attachment, asked tentatively, confirmed gate", [ladder, ["file", "docs/GDD.md", GDD], say("Build this game. GDD: see above.", "u1", "c1", [doc]),
    say("could you maybe build the game in this GDD?", "u1", "c1", [doc]), say("revise: use another"), say("please Build the game from the GDD at docs/Other.md"), say("evet")])
scenario("from docs, named and refused", [ladder, ["file", "docs/GDD.md", GDD], say("Build the game from the GDD at docs/Missing.md"), named, say("Build the game from the GDD at docs/GDD.md"),
    say("Build the game from the GDD at docs/GDD.md"), say("Build this game from scratch: a sailing game about boats in a storm with daily runs.", "u3", "c7")])
scenario("from docs, nothing found", [say("Build the game from the GDD")])
scenario("maybe from docs", [ladder, ["file", "docs/GDD.md", GDD], named, say("Build this game. GDD: docs/GDD.md maybe?"), say("amend gdd"),
    say("amend the gdd", "u2"), say("kampanya iptal"), say("kampanya devam")])
scenario("amendments", start[:2] + [named] + start[2:] + [say("amend gdd"), ["set", "amend", {"hash": "0123456789abcdef", "note": "rows re-read"}], say("gdd amendment."),
    say("campaign cancel"), say("/campaign amend gdd"), say("amend gdd", "u1", "c5")])
scenario("plan fails and is revived", [["set", "planError", "planner broke"], ["file", "docs/GDD.md", GDD], named, say("Build the game from the GDD at docs/GDD.md"), ["set", "planError", None], ladder, say("kampanya devam")])
scenario("plan fails in a provider outage", [["quota", "provider-a"], ["set", "planError", "429 quota exhausted"], ["file", "docs/GDD.md", GDD], named, say("Build the game from the GDD at docs/GDD.md"),
    ["set", "planError", None], ladder, ["advance", 60_000]])
scenario("no document to plan from", [ladder, ["file", "docs/GDD.md", GDD], named, ["set", "persisted", None], say("Build the game from the GDD at docs/GDD.md")])
scenario("approval expires", [say(IDEA), state("awaiting-approval"), ["restart"], ["advance", 3_600_001], say("hello there"), ["advance", 3_600_001], say("kampanya devam")],
    approvalTimeoutMs=7_200_000)
scenario("approval written to after arming", idea_gate + [["restart"], ["advance", 3_000_000], ["sql", "UPDATE campaigns SET updated_at=updated_at+3000000 WHERE id='{id1}'"],
    ["advance", 4_300_000], ["advance", 3_000_001]], approvalTimeoutMs=7_200_000)
scenario("approval longer than a timer can hold", idea_gate + [["restart"], ["advance", 2_147_483_648], ["advance", 2_147_483_648]], approvalTimeoutMs=5_000_000_000)
scenario("confirm gate expires", [ladder, ["file", "docs/GDD.md", GDD], named, say("Build this game. GDD: docs/GDD.md maybe?"), ["advance", 7_200_001], ["remove", "docs/GDD.md"], say("kampanya devam")],
    approvalTimeoutMs=7_200_000)
for tip in ["pending", "paused", "completed", "failed", "gone"]:
    steps = start[:2] + [named] + start[2:]
    if tip == "gone":
        steps += [["sql", "UPDATE campaigns SET milestones_json=replace(milestones_json,'\"taskId\":\"t1\"','\"taskId\":\"zz\"')"]]
    else:
        steps += [["task", "t1", {"status": tip, "result": "done it", "error": "boom" if tip == "failed" else None}]]
    scenario(f"restart while executing, tip {tip}", steps + [["restart"]])
scenario("restart, paused draft refused", [say(IDEA), ["task", "t1", {"status": "paused"}], ["set", "refuseResume", True], ["restart"], ["set", "refuseResume", False],
    ["task", "t2", {"status": "paused"}], ["restart"]])
scenario("restart with a completed draft", [say(IDEA), ["task", "t1", {"status": "completed", "result": "wrote docs/GDD.md"}], ["restart"]])
scenario("restart with a cancelled draft", [say(IDEA), ["task", "t1", {"status": "cancelled", "deliberate": True, "cancelReason": "user"}], ["restart"]])
scenario("restart after a person stopped the sprint", start[:2] + [named] + start[2:] + [["task", "t1", {"status": "cancelled", "cancelReason": "user"}], ["restart"]])
scenario("restart while planning", start[:2] + [named] + start[2:] + [state("planning"), ["restart"], ["sql", "UPDATE campaigns SET state='planning', milestones_json='[]'"], ["restart"]])
scenario("restart planning an unapproved idea", [say(IDEA), state("planning"), ["restart"], ["file", "docs/GDD.md", GDD], ["sql", "UPDATE campaigns SET gdd_path='docs/GDD.md', state='planning'"], ["restart"]])
scenario("restart: terminal lineages and an unsent report", start[:2] + [named] + start[2:] + [state("done"), ["restart"], ["restart"]])
scenario("restart: a failed campaign keeps its lineage, a report that cannot be sent", start[:2] + [named] + start[2:] + [state("failed"),
    ["sql", "UPDATE campaigns SET delivery_reported=0, last_error='NOT DELIVERED — x'"], ["set", "tellFails", True], ["restart"], ["set", "tellFails", False], ["restart"]])
scenario("restart with a revival appointment", start[:2] + [named] + start[2:] + [["sql", "UPDATE campaigns SET state='failed', auto_revive_at=updated_at+600000"],
    ["restart"], ["advance", 119_000], ["advance", 600_000]])
scenario("revival appointment, stale and cancelled on purpose", start[:2] + [named] + start[2:] + [["sql", "UPDATE campaigns SET state='failed', auto_revive_at=updated_at+600000"],
    ["restart"], ["sql", "UPDATE campaigns SET auto_revive_at=auto_revive_at+1000"], ["advance", 601_000], ["restart"], ["task", "t1", {"status": "cancelled", "cancelReason": "user"}], ["advance", 601_000]])
scenario("revival appointment while the project is busy", start[:2] + [named] + start[2:] + [["sql", "UPDATE campaigns SET state='failed', auto_revive_at=updated_at+600000"],
    ["restart"], say("Build the game from the GDD at docs/GDD.md", "u9", "c9"), ["advance", 601_000], ["advance", 301_000]])
for name, sql in [
    ("stop from a newer generation", "UPDATE campaigns SET stop_generation=5"),
    ("newer approved document", "UPDATE campaigns SET gdd_revision=7, gdd_text='newer', gdd_sha256='ff', gdd_path='docs/New.md'"),
    ("stop order carried forward", "UPDATE campaigns SET stop_requested_at=12345"),
]:
    scenario(f"second writer: {name}", idea_gate + [["onTell", "GDD approved", sql], say("evet")])
scenario("message delivery fails", [["set", "tellFails", True], say(IDEA), say("campaign cancel")])
scenario("waive and rows without a ledger", start[:2] + [named] + start[2:] + [["waive", "c1", "u1", "G-04", "not needed"], ["waive", "c1", "u2", "G-04", "x"],
    ["waive", "c1", "u1", "  ", "x"], ["waive", "c1", "u1", "G-04", " \n "], ["waive", "c3", "u1", "G-04", "why"], ["rows", "c1"], ["rows", "c1", "m1"], ["rejudge", "c1"], ["rejudge", "c1", "nope"], ["rejudge", "c1", "  {id1} "]])
scenario("nothing at all", [["status", "c1"], ["rows", "c1"], ["rejudge", "c1"], ["waive", "c1", "u1", "G-1", "why"], say("campaign cancel"), say("kampanya devam"), say("amend gdd"), say("evet"), ["dispose"]])

# Second part: commands refused, ownership, restarts over real lineages, saves over a changed row,
# outages, the rows of a ledger.
built = start[:2] + [named] + start[2:]
LEDGER = json.load(open(__file__.replace("make-scenarios.py", "ledger.json")))
def ledger(change=lambda rows: None, extra="", n=1, **top):
    held = json.loads(json.dumps(LEDGER))
    change(held["rows"])
    held.update(top)
    text = json.dumps(held, ensure_ascii=False, separators=(",", ":")).replace("'", "''")
    return ["sql", f"UPDATE campaigns SET requirements_json='{text}'{extra} WHERE id='{{id{n}}}'"]
def test(i, outcome, revision="abc123", **more):
    def change(rows):
        rows[i]["checks"] = [{"kind": "test", "testName": f"Accept.T{i}", "path": "Assets/Acceptance/T.cs", "bodySha": f"b{i}", **more}]
        rows[i]["status"] = {"pass": "passing", "fail": "failing"}.get(outcome, "open")
        rows[i]["last"] = {"revision": revision, "atMs": 1700000000500, "outcome": outcome, "detail": f"{outcome}: said the run"}
    return change
def both(*changes):
    return lambda rows: [c(rows) for c in changes] and None
column = lambda sql, n=1: ["sql", f"UPDATE campaigns SET {sql} WHERE id='{{id{n}}}'"]
stop_words = say("kampanya iptal")
go_words = say("kampanya devam")
patch_ladder = lambda path, value: column(f"milestones_json=json_set(milestones_json, '{path}', json('{json.dumps(value)}'))")

scenario("a sprint revived twice keeps its keys in place", built + [["advance", 5000], stop_words, ["advance", 5000], go_words, stop_words, ["advance", 7], go_words,
    column("state='failed', auto_revive_at=updated_at+1000"), ["restart"], ["advance", 200_000]])
scenario("a revival over a ladder with keys of its own", built + [
    column("""milestones_json=json_set(milestones_json, '$[0].timeBoxEscalations', 3, '$[0].laterField', json('{"a":1}'), '$[0].deliveryProofsMissing', json('["x"]'), '$[0].artBounced', json('true'), '$[0].reconcileDeferredSince', 5)"""),
    stop_words, go_words, stop_words, go_words])
scenario("a revival of a sprint that never started its clocks", built + [
    column("milestones_json=json_remove(milestones_json, '$[0].startedAtMs', '$[0].attemptStartedAtMs')"), stop_words, ["advance", 9], go_words, ["advance", 9], stop_words, go_words])
scenario("events: attached once, heard, silent after dispose", built + [["attach"], ["attach"], ["emit", "task:completed", "t1", "done"], ["emit", "task:failed", "t1", "broke"],
    ["emit", "task:blocked", "t9", "waits"], ["emit", "task:cancelled", "t1"], ["emit", "task:other", "t1", "x"], ["restart"], ["emit", "task:completed", "t1", "again"], ["attach"], ["emit", "task:completed", "t1", "again"],
    ["dispose"], ["attach"], ["emit", "task:completed", "t1", "late"], ["dispose"]])
scenario("wiring: nothing given", [["wiring"]])
scenario("wiring: all given, planned with the gate off", built + [["wiring"], ["rows", "c1"], stop_words, go_words], scopeGateMode="off", author="writer X", suite=True)
scenario("wiring: shadow, a writer and no runner", built + [["wiring"], ledger(), ["rows", "c1"], ["rejudge", "c1"]], scopeGateMode="shadow", author="writer X")
scenario("the command gate answers for a sentence", built + [["gate", True], say("campaign cancel", "u2"), stop_words, go_words, say("campaign resume", "u2"), ["gate", False], say("campaign resume", "u2"),
    ["gate", "throws"], go_words, ["reviveCmd", "c1", "u1"], stop_words, ["gate", None], go_words])
scenario("the requester moves, and answers from the new chat", idea_gate + [["follow", "c5", "u2", None], ["follow", "c5", "u1", None], say("evet", "u1", "c1"), say("evet", "u1", "c5"),
    ["follow", "c6", "u1", "thread-1"], ["status", "c6"], say("kampanya iptal", "u1", "c6"), ["follow", "c7", "u1", None], say("kampanya devam", "u1", "c7"), ["dispose"], ["follow", "c8", "u1", None]])
scenario("a program answers the gate", [say(IDEA), state("awaiting-approval"), ["answer", "c1", "   "], ["answer", "c1", "make it 😀 shorter"], state("awaiting-approval"), ["answer", "c1", "revise: x"], state("awaiting-approval"),
    ["answer", "c2", "evet"], ["file", "docs/GDD.md", GDD], column("gdd_path='docs/GDD.md'"), ladder, ["answer", "c1", " Onay. "]], maxDraftAttempts=2)
scenario("a campaign nobody signed belongs to its chat", idea_gate + [column("user_id=''"), say("evet", "u7"), say("campaign cancel", "u8", "c2"), say("campaign cancel", "u8"), column("user_id='  '"), say("campaign resume", " "), column("user_id=' u1 '"), say("campaign cancel", "u1"), say("campaign cancel", "u2")])
scenario("a second build in the chat, on another person's project", built + [say(IDEA), say(IDEA, "u5", "c5"), say("campaign cancel", "u5", "c5"), ["status", "c5"], ["status", "c1"], ["cancelCmd", "c1", None], ["reviveCmd", "c1", None], ["cancelCmd", "c1", "u1"],
    say(IDEA, "u5", "c5"), go_words, say("kampanya iptal", "u5", "c5"), go_words, ["status", "c5"]])
scenario("another project's campaigns are not ours", built + [column("project_root='/somewhere/else'"), ["status", "c1"], ["rows", "c1"], ["rejudge", "c1", "{id1}"], stop_words, go_words, say("amend gdd"), ["waive", "c1", "u1", "G-01", "x"], ["restart"],
    ["link", "../alias", "<root>/project"], column("project_root=''"), ["status", "c1"]])
scenario("an approval writes history, and survives a history that fails", idea_gate + [["set", "historyFails", True], say("evet"), ["set", "historyFails", False], state("awaiting-approval"), ["file", "docs/GDD.md", GDD + "\n## More 😀\nText.\n"], say("evet")])
scenario("the approved document is a link out of the project", [ladder, say(IDEA), state("awaiting-approval"), ["file", "../outside.md", GDD], ["link", "docs/GDD.md", "<root>/outside.md"], column("gdd_path='docs/GDD.md'"), say("evet"),
    column("gdd_text='the text kept'"), say("evet")])
scenario("approved text whose file is gone is written back", idea_gate + [column("gdd_text='# Held text 😀'"), ["remove", "docs/GDD.md"], say("evet"), column("state='planning', milestones_json='[]'"), ["file", "docs/GDD.md", "someone else's words"], ["restart"]])
scenario("style: words found in the document", [["file", "docs/GDD.md", GDD], ladder, ["set", "named", {"docs/GDD.md": {"text": GDD + "\nA dark pixel art horror mood, low poly, 2D, neon.", "path": "docs/GDD.md", "source": "docs/GDD.md"}}], say("Build the game from the GDD at docs/GDD.md")], style=True)
scenario("style: nothing found", built, style=True)
scenario("planning: the ledger changed and has a note", [["set", "ledgerChanged", True], ["set", "ledgerNote", "6 rows"]] + built + [stop_words, go_words, state("awaiting-approval"), say("evet")])
for gone in ["getStatus", "findLatestLineageTask", "findLineageRootId", "lineageHasDeliberateStop", "listLiveInLineage", "listTasks", "cancel", "resumeTask", "submit"]:
    scenario(f"the task store cannot answer: {gone}", built + [["set", "throws", [gone]], ["task", "t1", {"status": "blocked"}], ["restart"], stop_words, go_words, column("state='failed', auto_revive_at=updated_at+600000"), ["restart"], ["advance", 700_000],
        say("campaign cancel"), ["dispose"]])
family = [["task", "t1", {"status": "cancelled", "cancelReason": "superseded"}], ["task", "a", {"parentId": "t1", "status": "failed"}], ["task", "b", {"parentId": "t1", "status": "blocked"}], ["task", "c", {"parentId": "b", "status": "executing"}]]
scenario("restart adopts the lineage's live end", built + family + [["restart"], stop_words, go_words, ["restart"]])
bare = column("milestones_json=json_remove(milestones_json, '$[0].taskIds', '$[0].attemptStartedAtMs')")
scenario("restart adopts an end over a ladder that records no ownership", built + family + [bare, ["restart"], stop_words, go_words])
scenario("restart adopts an end, and the save brings rows", built + family + [column("milestones_json=json_remove(milestones_json, '$[0].taskIds', '$[0].attemptStartedAtMs')"), ledger(test(0, "pass")), ["restart"]])
scenario("restart: the lineage was stopped by a person above its end", built + family + [["task", "b", {"status": "cancelled", "cancelReason": "user"}], ["restart"], go_words])
scenario("restart: the lineage was stopped beside its end", built + family + [["task", "t1", {"deliberate": True}], ["restart"], ["restart"]])
scenario("restart: a cancelled end nobody meant", built + family + [["task", "c", {"status": "cancelled", "cancelReason": "superseded"}], ["restart"]])
for tip in ["planning", "executing", "blocked", "waiting_for_input", "paused"]:
    scenario(f"restart, end {tip}", built + [["task", "t1", {"status": tip, "result": "", "error": "why"}], ["restart"], stop_words])
    scenario(f"restart, draft {tip}", [say(IDEA), ["task", "t1", {"status": tip, "result": None, "error": "why"}], ["restart"], stop_words])
scenario("restart: a paused sprint whose resume is refused", built + [["task", "t1", {"status": "paused"}], ["set", "refuseResume", True], ["restart"]])
scenario("restart: a draft and a sprint with no task", [say(IDEA), column("draft_task_id=NULL"), ["restart"], column("draft_task_id='gone'"), ["restart"]])
scenario("restart: a sprint with no task, and a ladder that ends", built + [column("milestones_json=json_remove(milestones_json, '$[0].taskId')"), ["restart"], column("current_milestone=9"), ["restart"], stop_words, go_words])
scenario("restart: a recorded stop is carried out", built + [column("stop_requested_at=updated_at"), ["restart"], ["restart"], go_words])
scenario("restart: a recorded stop on a draft, and at the gate", [say(IDEA), column("stop_requested_at=updated_at"), ["restart"], go_words, state("awaiting-approval"), column("stop_requested_at=updated_at"), ["restart"]])
PROMPT = "Build the loop. Capture a frame."
scenario("legacy ladders are found by their prompt", built + [column("milestones_json=json_remove(milestones_json, '$[0].taskIds')"), ["task", "t1", {"prompt": "  " + PROMPT + " And go."}], ["task", "q", {"prompt": "explain: " + PROMPT}], ["task", "r", {"prompt": PROMPT, "status": "completed"}],
    ["task", "s", {"prompt": PROMPT, "parentId": "t1", "status": "blocked"}], stop_words])
scenario("every task a sprint owned is retired", built + family + [["task", "old", {"status": "blocked"}], ["task", "old2", {"parentId": "old", "status": "failed"}], ["task", "old3", {"parentId": "old2", "status": "blocked"}], patch_ladder("$[0].taskIds", ["old2", "t1"]), patch_ladder("$[1].taskId", "zz"), stop_words, go_words])
scenario("a done campaign's lineages after a restart", built + family + [patch_ladder("$[0].status", "green"), state("done"), column("delivery_reported=1"), ["restart"], stop_words, go_words, say("amend gdd")])
scenario("outage: parked before planning, followed over a restart", [["quota", "p1"], ["set", "planError", "429 quota exhausted"], ["file", "docs/GDD.md", GDD], named, say("Build the game from the GDD at docs/GDD.md"), ["cause", "429"], ["restart"], ["advance", 60_000],
    ["quota", "p1"], ["set", "planError", None], ladder, ["advance", 3_600_000], ["advance", 90_000_000], ["cause", "  "], ["cause", "plain words"]])
scenario("outage: a parked sprint waits for the providers", built + [["quota", "p1"], column("state='failed', last_error='out of quota', auto_revive_at=updated_at+1000"), ["restart"], ["advance", 121_000], ["advance", 3_600_000], ["advance", 90_000_000]])
scenario("outage: a parked idea goes back to its gate or its draft", [["quota", "p1"], say(IDEA), column("state='failed', auto_revive_at=updated_at+1000"), ["restart"], ["advance", 90_000_000], ["file", "docs/GDD.md", GDD], column("state='failed', gdd_path='docs/GDD.md', auto_revive_at=updated_at+1000"), ["restart"], ["advance", 200_000]])
scenario("outage: a parked sprint is cancelled by its owner", built + [column("state='failed', auto_revive_at=updated_at+600000"), ["restart"], say("campaign cancel", "u2"), stop_words, stop_words, ["advance", 700_000]])
scenario("a sprint that ran out of attempts revives itself, twice at most", built + [["selfRevive", "{id1}", "failed", "NullReference in Lamp.cs\n\n[retry 2] more"], ["advance", 3000], ["selfRevive", "{id1}", "blocked", "x" * 400], ["advance", 3000], ["selfRevive", "{id1}", "over its time box", ""], ["selfRevive", "{id1}", "failed", "last"], ["selfRevive", "{id1}", "failed", "last"]],
    implementationReviveDelayMs=2000)
scenario("a self-revival abandoned: stopped, busy, stale", built + [["selfRevive", "{id1}", "failed", "a"], ["task", "t1", {"status": "cancelled", "cancelReason": "user"}], ["advance", 1_000_000]])
scenario("resubmit soon", built + [["resubmitSoon", "{id1}"], ["advance", 10], stop_words, ["resubmitSoon", "{id1}"], ["advance", 10], ["resubmitSoon", "nobody"], ["advance", 10], ["resubmitSoon", "{id1}"], ["dispose"], ["advance", 10]])
scenario("a held copy: older generation", built + [["hold", "{id1}"], ["current", "{id1}"], stop_words, go_words, ["save", {"state": "failed", "lastError": "old news"}]])
scenario("a held copy: newer document, no ledger", built + [["hold", "{id1}"], column("gdd_revision=4, gdd_text='newer', gdd_sha256='ff', gdd_path=NULL"), ["save", {"lastError": "kept"}]])
scenario("a held copy: newer document and its rows", built + [["hold", "{id1}"], ledger(gddRevision=4, extra=", gdd_revision=4, gdd_text='newer', gdd_sha256='ff'"), ["save", {"lastError": "kept"}], ["save", {"noLedger": True}], ["save", {"noLedger": True, "cleared": True}]])
scenario("a held copy: rows older than the document", built + [ledger(gddRevision=3), ["hold", "{id1}"], ledger(test(0, "pass"), gddRevision=2, extra=", gdd_revision=9"), ["save", {}]])
scenario("a held copy: a ledger built meanwhile", built + [["hold", "{id1}"], ledger(test(1, "fail")), ["save", {}]])
scenario("a held copy: an unreadable ledger", built + [column("requirements_json='{broken'"), ["hold", "{id1}"], ["rows", "c1"], ["waive", "c1", "u1", "G-01", "why"], ["save", {}], ledger(), ["save", {"lastError": "x"}]])
scenario("a held copy: waived meanwhile", built + [ledger(test(3, "fail")), ["hold", "{id1}"], ["waive", "c1", "u1", "G-04", "sold elsewhere"], ["save", {"lastError": "x"}], ["rows", "c1"]])
scenario("a held copy: a stop ordered meanwhile", built + [["hold", "{id1}"], column("stop_requested_at=777"), ["save", {}], column("stop_generation=0, stop_requested_at=888"), ["save", {}]])
scenario("waiving rows", built + [ledger(both(test(0, "pass"), test(3, "fail"), test(4, "fail", weak="too weak"))), ["rows", "c1"], ["rows", "c1", "m1"], ["rows", "c1", " M2 "], ["rows", "c1", "m9"], ["waive", "c1", "u2", "G-04", "no"],
    column("pending_coverage_gaps='" + json.dumps([LEDGER["rows"][3]["encoded"], "something else"], ensure_ascii=False) + "'"),
    ["waive", "c1", "u1", " g-04 ", "  sold \n elsewhere "], ["waive", "c1", "u1", "G-04", "again"], ["waive", "c1", "u1", "G-99", "none"], ["waive", "c1", "u1", "§7.4", "the whole shop"], ["waive", "c1", "u1", LEDGER["rows"][0]["rid"], "by id"], ["waive", "c1", "u1", "§7.4", "twice"], ["rows", "c1"],
    ["waive", "c4", "u1", "3", "from another chat"], ["rejudge", "c1"]])
scenario("a waiver that cannot be saved", built + [ledger(), ["onTell", "zzz", "SELECT 1"], state("done"), ["waive", "c1", "u1", "G-01", "after delivery"], ["rows", "c1"]])
more = lambda rows: rows.extend([{**rows[3], "rid": f"req-1{i:02d}-aaaa", "encoded": f"Item {i}", "text": f"Item {i}", "label": None and "", "line": 40 + i} for i in range(14)])
def plenty(rows):
    more(rows)
    for r in rows:
        if r.get("label") is None: r.pop("label", None)
scenario("waiving more rows than are listed", built + [ledger(plenty), ["rows", "c1"], ["waive", "c1", "u1", "§7.4", "the shop is cut"]])
settled = [patch_ladder("$[0].status", "green"), patch_ladder("$[0].requirementIds", [r["rid"] for r in LEDGER["rows"][:3]])]
scenario("judging again: rebuilt from the record", built + settled + [ledger(both(test(0, "pass"), test(1, "fail"), test(2, "pass", revision="other"))), ["task", "t1", {"status": "completed", "result": "Built it. All tests passed."}], ["rejudge", "c1"], ["rejudge", None, "{id1}"], ["task", "t1", {"status": "failed", "result": "I could not finish."}], ["rejudge", "c1"],
    ["sql", "INSERT INTO campaign_acceptance VALUES ((SELECT id FROM campaigns), 'm1', 'Assets/Acceptance/T.cs', 'beef', x'00', '{}', 5)"], ["rejudge", "c1"]])
scenario("judging again: no task, gate off", built + settled + [column("milestones_json=json_remove(milestones_json, '$[0].taskId')"), ledger(test(0, "pass")), ["rejudge", "c1"], ["set", "throws", ["findLatestLineageTask"]], patch_ladder("$[0].taskId", "t1"), ["rejudge", "c1"]], scopeGateMode="off")
scenario("the time to approve passes on a document that changed", idea_gate + [["restart"], column("gdd_to_confirm=1"), ["advance", 7_200_001], go_words, say("evet"), stop_words], approvalTimeoutMs=7_200_000)
json.dump(S, open(__file__.replace("make-scenarios.py", "scenarios.json"), "w"), ensure_ascii=False, indent=1)
