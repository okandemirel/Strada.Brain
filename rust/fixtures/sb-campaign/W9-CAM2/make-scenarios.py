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
json.dump(S, open(__file__.replace("make-scenarios.py", "scenarios.json"), "w"), ensure_ascii=False, indent=1)
