# Writes scenarios.json: `python3 scenarios.py`.
import json
import pathlib

S = []
def scenario(name, ops, **setup):
    S.append({"name": name, "setup": setup, "ops": ops})
def sub(prompt, chat="c1", **options):
    return {"op": "submit", "prompt": prompt, "chat": chat, **({"options": options} if options else {})}
def adv(ms):
    return {"op": "advance", "ms": ms}
HEART = {"kind": "heartbeat", "message": ""}

scenario("one run completes", [sub("[a] do it"), adv(50), {"op": "running"}],
         runs={"[a]": [{"text": "all done", "touched": ["a.cs"], "usage": [{"provider": "claude", "inputTokens": 1000, "outputTokens": 100}]}]},
         wallet={}, monitor=True)
scenario("microtask order of a run", [{"op": "submit", "prompt": "[a] go", "ticks": 40}, adv(10)],
         runs={"[a]": [{}]}, admission={}, monitor=True)
scenario("full queue keeps order per conversation and defers daemon work", [
    sub("[w] first", "c1"), sub("[w] second same chat", "c1"), sub("[w] daemon", "c2", origin="daemon"),
    sub("[w] user", "c3", origin="user"), sub("[w] fourth", "c4"), adv(30), adv(30), adv(30), adv(30)],
    concurrency=2, runs={"[w]": [{"wait": 11}]})
scenario("paused conversation waits", [{"op": "pause", "key": "web:c1"}, sub("[w] held"), sub("[w] free", "c2"),
    adv(20), {"op": "resume", "key": "web:c1"}, adv(20), {"op": "running"}], runs={"[w]": [{"wait": 7}]})
scenario("the queue is full", [{"op": "submitMany", "count": 103, "prompt": "[h] hang"}, {"op": "running"}],
    concurrency=1, runs={"[h]": [{"hang": True}]})
scenario("watchdog stops a silent run", [sub("[h] hang"), adv(1001), adv(20), {"op": "status", "t": 0}],
    inactivity=1000, runs={"[h]": [{"hang": True}]}, monitor=True)
scenario("progress and heartbeats re-arm the watchdog", [sub("[p] slow"), adv(900), adv(900), adv(900), adv(1300)],
    inactivity=1000, runs={"[p]": [{"progress": [{"at": 800, "update": HEART}, {"at": 1600, "update": "working"}], "hang": True}]})
scenario("stream window raises the inactivity floor", [sub("[h] hang"), adv(1500), adv(600)],
    inactivity=1000, stream=1000, runs={"[h]": [{"hang": True}]})
scenario("a user cancel stays silent", [sub("[h] hang", origin="user"), adv(5), {"op": "cancel", "t": 0, "reason": "user"}, adv(100), adv(100000)],
    runs={"[h]": [{"hang": True}]}, monitor=True, wallet={})
scenario("reaper fails a stuck task and keeps it alive", [sub("[s] stuck", origin="user"), adv(3600000), adv(300000), adv(70000)],
    inactivity=100000000, runs={"[s]": [{"hang": True}, {"text": "second try"}]})
scenario("reaper settles a vanished lease", [sub("[v] [shared] lost", origin="user", forceSharedPlanning=True), adv(300000), adv(70000)],
    inactivity=100000000, runs={"[v]": [{"hang": True}, {}]}, admission={}, leases={"commits": [{"missing": True}]})
scenario("refused reservation waits for the budget", [sub("[b] costly", origin="user"), adv(10), adv(3600000), adv(10)],
    runs={"[b]": [{}]}, wallet={"refuse": 1}, monitor=True)
scenario("exceeded budget parks the mission until the window drains", [
    {"op": "wallet", "set": {"exceeded": True}}, sub("[b] walled", origin="user"), adv(10), adv(3600000),
    {"op": "wallet", "set": {"exceeded": False}}, adv(3600000), adv(10)],
    runs={"[b]": [{"status": "failed", "reason": "boom"}, {}]}, wallet={})
scenario("unreadable wallet refuses and counts as exceeded", [sub("[b] x", origin="user"), adv(10)],
    runs={"[b]": [{}]}, wallet={"reserveThrows": True, "throws": True})
scenario("usage is booked against the agent", [sub("[u] agent", agentId="ag", campaignId="camp", triggerName="n"), adv(10)],
    runs={"[u]": [{"usage": [{"provider": "claude", "model": "claude-x", "inputTokens": 5000, "outputTokens": 900, "cacheReadInputTokens": 2000}, {"provider": "ollama", "inputTokens": 1, "outputTokens": 1}]}]},
    wallet={})
fail = {"status": "failed", "reason": "provider blew up"}
scenario("failed mission retries with backoff until the cap", [sub("[f] mission", origin="user")] + [adv(1900000) for _ in range(12)],
    runs={"[f]": [fail]})
scenario("cooldown of every provider is waited out", [
    {"op": "providerDown", "name": "claude", "how": "recordQuotaExhausted", "error": "quota exceeded"},
    sub("[f] mission", origin="user"), adv(100), adv(900000), adv(900000), {"op": "providerUp", "name": "claude"}, adv(900000), adv(100)],
    runs={"[f]": [fail, {}]})
scenario("cancelled lineage is not woken", [sub("[f] mission", origin="user"), adv(100), {"op": "cancel", "t": 0, "reason": "user"}, adv(1900000)],
    runs={"[f]": [fail, {}]})
scenario("thrown run keeps the mission alive", [sub("[t] mission", origin="user"), adv(100), adv(100000)],
    runs={"[t]": [{"throws": "socket hang up sk-" + "ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"}, {}]}, monitor=True)
scenario("thrown run of a plain task fails it", [sub("[t] plain"), adv(10)], runs={"[t]": [{"throws": "nope"}]})
scenario("blocked on a question is announced once", [sub("[q] ask", origin="user"), adv(100), adv(100000)],
    runs={"[q]": [{"status": "blocked", "reason": "blocked:ask_user", "text": "Which colour?"}]})
scenario("blocked without a question continues", [sub("[q] block", origin="user"), adv(100), adv(100000)],
    runs={"[q]": [{"status": "blocked", "reason": "blocked", "text": "NOT DELIVERED"}, {}]})
scenario("blocked waiting on a person stays", [sub("[q] block", origin="user"), adv(100000)],
    runs={"[q]": [{"status": "blocked", "reason": "needs your input"}]})
test_trace = [{"toolName": "unity_run_tests", "success": True, "summary": "Tests: 3 passed, 0 failed, 3 total", "timestamp": 0}]
scenario("verdicts and notes", [sub("[v] one"), adv(10), sub("[n] two"), adv(10), sub("[z] three"), adv(10)],
    runs={"[v]": [{"trace": test_trace, "touched": ["a", "b"]}], "[n]": [{"touched": ["a"], "model": "m"}], "[z]": [{}]}, hook=True)

TREE = {"root": "goal_r", "task": "Build the lighthouse", "nodes": [{"id": "n1", "task": "first step"}, {"id": "n2", "task": "second step", "dependsOn": ["n1"], "status": "completed"}]}
def sup(**kw):
    return {"supervisor": kw}
NODES = [{"id": "n1", "artifacts": [{"path": "a.cs", "action": "create"}]}, {"id": "n2", "status": "failed"}]
scenario("supervisor success completes the goal after publication", [
    sub("[g] build the lighthouse", forceSharedPlanning=True, origin="user"), adv(100)],
    admission={"[g]": [sup(success=True, succeeded=2, output="built", tree=TREE, updates=["**Phase** one", "**Phase** one", "two"],
        nodes=NODES, usage=[{"provider": "claude", "inputTokens": 100, "outputTokens": 10}])]},
    leases={"commits": [{"result": {"written": ["a.cs"], "removed": ["b.cs"], "deleted": []}}]},
    wallet={}, monitor=True, bus=True, hook=True)
scenario("publication note and conflicts", [sub("[g] x", forceSharedPlanning=True), adv(100)],
    admission={"[g]": [sup(success=True, output="built")]},
    leases={"commits": [{"result": {"written": ["a.cs"], "conflicts": ["b.cs"], "quarantined": 1, "conflictsQuarantinedUnder": "q"}}]}, monitor=True)
for label, commit in [("threw", {"commitThrows": "disk gone"}), ("failed files", {"result": {"failed": ["a.cs"]}}),
                      ("release fails", {"releaseThrows": "busy"})]:
    scenario("publication " + label, [sub("[g] x", forceSharedPlanning=True, origin="user"), adv(100)],
        admission={"[g]": [sup(success=True, succeeded=1, output="built", tree=TREE)]},
        leases={"commits": [commit]}, monitor=True, bus=True)
scenario("cancel while publishing records no completion", [sub("[g] x", forceSharedPlanning=True, origin="user"), adv(5),
    {"op": "cancel", "t": 0, "reason": "user"}, adv(100)],
    admission={"[g]": [sup(success=True, output="built")]}, leases={"commits": [{"wait": 50}]})
scenario("partial goal is resumed then replanned then left", [sub("[g] goal", forceSharedPlanning=True, origin="user")] + [adv(2000000) for _ in range(6)],
    admission={"[g]": [sup(partial=True, succeeded=0, failed=1, blocked=0, output="half", tree=TREE, nodes=NODES, wait=13)]}, bus=True)
scenario("goal paused on a question", [sub("[g] goal", forceSharedPlanning=True, origin="user"), adv(100)],
    admission={"[g]": [sup(partial=True, blocked=1, output="need", tree=TREE,
        nodes=[{"id": "n1", "status": "failed", "blockedReason": "blocked:ask_user which one?"}])]}, bus=True)
scenario("goal deferred while every provider cools", [
    {"op": "providerDown", "name": "claude", "how": "recordQuotaExhausted", "error": "quota"},
    sub("[g] goal", forceSharedPlanning=True, origin="user"), adv(100)],
    admission={"[g]": [sup(partial=True, output="half", tree=TREE)]})
scenario("supervisor partial without a tree", [sub("[g] goal", forceSharedPlanning=True, origin="user"), adv(100)],
    admission={"[g]": [sup(partial=True, output="")]})
scenario("supervisor full failure of a plain task", [sub("[g] goal", forceSharedPlanning=True), adv(100)],
    admission={"[g]": [sup(output="all broke", failed=1)]})
scenario("admission throws", [sub("[g] goal", forceSharedPlanning=True, goalTree=TREE), adv(100)],
    admission={"[g]": [{"throws": "planner down"}]}, bus=True, monitor=True)
scenario("direct worker with policy none takes no lease", [sub("[a] x", forceSharedPlanning=True, workspacePolicy="none"), adv(20), sub("[a] y", supervisorMode="off"), adv(20)],
    runs={"[a]": [{}]}, admission={}, leases={})
scenario("direct worker takes its own lease", [sub("[a] x"), adv(20)], runs={"[a]": [{}]}, admission={}, leases={"commits": [{"result": {"written": ["a"]}}]})
scenario("envelope lease that loses work fails the run", [sub("[a] x", origin="user"), adv(20), adv(200000)],
    runs={"[a]": [{}]}, admission={}, leases={"commits": [{"commitThrows": "no space"}, {}]})
scenario("sub goal joins the parent episode", [sub("[a] part"), adv(20)], runs={"[a]": [{}]}, monitor=True, campaignDoc=True, monitorScope="parent-scope")
scenario("delivered branches are merged", [{**sub("[g] ship it", forceSharedPlanning=True), "io": 3000}],
    git=True, admission={"[g]": [sup(success=True, output="built", branch="feature/x")]})
scenario("shutdown stops running work", [sub("[h] hang", origin="user"), sub("[h] queued"), adv(5), {"op": "shutdown", "ms": 500}, {"op": "running"}],
    runs={"[h]": [{"hang": True}]}, monitor=True, leases={})
scenario("shutdown gives up on a run that ignores it", [sub("[i] stubborn"), adv(5), {"op": "shutdown", "ms": 10500}],
    runs={"[i]": [{"wait": 60000, "ignoreAbort": True}]}, leases={})
scenario("restart re-arms what was blocked", [
    sub("[f] mission one", "c1", origin="user"), sub("[f] mission two", "c2", origin="user"), adv(10), {"op": "restart"},
    adv(90000), adv(45000), adv(45000), adv(1900000)],
    runs={"[f]": [fail, fail, {}]})

# Cancel, reap and shutdown in the middle of a run, before and between its timed waits.
def still(op): return {**op, "still": True}
for path, setup in [
    ("direct", dict(runs={"[x]": [{"wait": 10}]})),
    ("supervisor", dict(admission={"[x]": [{"supervisor": {"success": True, "succeeded": 1, "output": "o", "wait": 10}}]})),
]:
    for stop, op in [("cancel", still({"op": "cancel", "t": 0})), ("reap", still({"op": "vanish"})),
                     ("shutdown", {"op": "shutdown", "ms": 20000})]:
        for at, ticks in [(0, 0), (10, 0), (20, 0)]:
            scenario(f"{stop} meets a {path} run at {at}",
                     [still(sub("[x] work", forceSharedPlanning=True)), still({"op": "sleep", "ms": at}), op, adv(30000)],
                     leases={"commits": [{"wait": 10}]}, wallet={}, **setup)
# What a checker of the port added.
def on(op, **kw): return {"op": op, **kw}
MISSION = dict(origin="user", forceSharedPlanning=True)
PICTURE = [{"type": "text", "text": "look"}, {"type": "image", "source": {"type": "url", "url": "https://example.invalid/a.png"}}]
FILES = [{"type": "image", "name": "a.png", "data": "abc", "mimeType": "image/png", "size": 3}, {"type": "file", "name": "n.txt", "url": "https://example.invalid/n"}]
LONG = "[a] please build a lighthouse with a spiral stair and a working lamp room"
for how, scope in [("a run of its own", None), ("a joined run", "outer")]:
    scenario(f"a monitor set while the task runs hears the end of {how}",
             [sub("[a] go"), adv(5), on("attachMonitor"), adv(50)], monitor="late", runs={"[a]": [{"wait": 20}]}, **({"monitorScope": scope} if scope else {}))
scenario("an estimate that cannot be read keeps the wallet closed", [sub("[b] x", origin="user"), adv(20),
    on("wallet", set={"estimateThrows": True}), adv(3700000), on("wallet", set={"estimateThrows": False, "canSpend": False}), adv(3700000),
    on("wallet", set={"canSpend": True}), adv(3700000)], wallet={"refuse": 1}, runs={"[b]": [{"wait": 1}]})
for at in (119, 160, 200):
    cut = "a" * at + "\U0001f6a2" + "b" * 50
    scenario(f"texts cut inside a letter at {at}", [sub("[f] " + cut[4:], origin="user"), adv(20), sub("[t] " + cut[4:], "c2", origin="user"), adv(20),
        sub("[q] " + cut[4:], "c3", origin="user"), adv(20), sub("[g] " + cut[4:], "c4", **MISSION), adv(20)],
        runs={"[f]": [{"status": "failed", "reason": cut, "wait": 1}], "[t]": [{"throws": cut}], "[q]": [{"status": "blocked", "reason": "blocked:ask_user", "text": cut}]},
        admission={"[g]": [sup(partial=True, failed=1, output=cut, wait=1, tree={"root": "goal_c", "task": cut, "nodes": [{"id": "n1", "task": cut}]},
            nodes=[{"id": "n1", "status": "failed", "output": cut, "blockedReason": cut}])]}, hook=True, bus=True)
for at in (0, 1):  # The cut falls inside a letter for one of the two.
    ships = "x" * at + "\U0001f6a2" * 200
    scenario(f"log lines cut inside a letter, {at}", [sub("[p] go"), adv(20), sub("[g] go", **MISSION), adv(20)],
        runs={"[p]": [{"wait": 1}]}, leases={"commits": [{"commitThrows": ships}]},
        admission={"[g]": [sup(partial=True, failed=1, output="o", wait=1, nodes=[{"id": "n1", "status": "failed", "output": ships, "blockedReason": ships}])]})
scenario("pictures and files reach a direct run", [sub("[a] see", userContent=PICTURE, attachments=FILES, conversationId="conv", userId="u1", origin="user"), adv(20)],
    runs={"[a]": [{"scopes": True}]}, leases={})
scenario("pictures and files reach the planner first", [sub("[a] see", userContent=PICTURE, attachments=FILES, conversationId="conv", userId="u1", campaignId="k", **MISSION), adv(20)],
    admission={}, runs={"[a]": [{"scopes": True}]}, leases={}, campaignDoc=True)
scenario("a decomposable prompt asks for admission", [sub(LONG), adv(20), sub(LONG, supervisorMode="off"), adv(20), sub(LONG, agentId="x"), adv(20),
    sub(LONG, origin="daemon"), adv(20), sub(LONG, orchestrator=True), adv(20), sub("[a] hi"), adv(20)], decomposer=True, runs={"[a]": [{}]}, admission={}, leases={})
for method, calls in [("complete", 2), ("complete", 6), ("fail", 1), ("block", 1), ("updateStatus", 1), ("appendTaskNotice", 1), ("announceBlockedOnce", 1)]:
    scenario(f"{method} throws {calls} times", [sub("[a] ok"), adv(20), sub("[f] bad", origin="user"), adv(20), sub("[t] plain", "c2"), adv(20), adv(400000)],
        faults={method: [1] * calls}, monitor=True, runs={"[a]": [{"wait": 1}], "[f]": [{**fail, "wait": 2}, {"wait": 3}], "[t]": [{"throws": "no"}]})
# A task's own estimate, the values the condition refuses, and the walled retry that asks again.
scenario("a task's own estimate is reserved", [sub("[a] one"), adv(20), sub("[b] zero", "c2", agentId="g"), adv(20), sub("[c] minus", "c3"), adv(20),
    sub("[d] nan", "c4"), adv(20), sub("[e] endless", "c5"), adv(20), sub("[h] own", "c6", agentId="g", origin="user"), adv(20)],
    estimates={"[a]": 2.5, "[b]": 0, "[c]": -2, "[d]": "NaN", "[e]": "Infinity", "[h]": 0.25}, wallet={},
    runs={"[a]": [{}], "[b]": [{}], "[c]": [{}], "[d]": [{}], "[e]": [{}], "[h]": [{}]})
scenario("a task's own estimate is asked about while it waits for the budget", [sub("[w] walled", origin="user"), adv(20),
    on("wallet", set={"canSpend": False}), adv(3700000), on("wallet", set={"canSpend": True}), adv(3700000)],
    estimates={"[w]": 3}, wallet={"refuse": 1}, runs={"[w]": [{"wait": 1}]})
# The process ends under running work: the parked runs hold no timer of their own.
scenario("restart while runs are in progress", [
    sub("[h] mission", "c1", origin="user"), adv(13), sub("[h] plain", "c2"), adv(13), sub("[h] third", "c3", origin="user"), adv(13),
    sub("[h] queued behind them", "c4", origin="user"), adv(13), sub("[g] goal", "c5", **MISSION), adv(13), {"op": "restart"},
    adv(90000), adv(45000), adv(45000), adv(700000), adv(1900000)],
    runs={"[h]": [{"hang": True}, {"hang": True}, {"hang": True}, {"wait": 7}]},
    admission={"[g]": [sup(success=True, output="built", wait=17, tree={"root": "goal_r", "task": "Build", "nodes": [{"id": "n1", "task": "one"}]})]},
    leases={}, monitor=True, bus=True)
# A cost that cannot be recorded fails the run at the call that reported it.
SPEND = [{"provider": "claude", "model": "claude-opus-4", "inputTokens": 2000, "outputTokens": 600}]
scenario("a cost the wallet cannot record fails the run", [sub("[u] spend"), adv(20)],
         wallet={"recordThrows": True}, runs={"[u]": [{"wait": 5, "usage": SPEND}]})
scenario("a cost the daemon budget cannot record fails the run", [sub("[u] spend", origin="user"), adv(20)],
         tracker=True, ledgerRefuses=True, runs={"[u]": [{"wait": 5, "usage": SPEND}]})

# The goal root cannot be attached: the admission's callback fails.
for calls in (1, 2, 6):
    S.append({"name": f"attaching the goal root throws {calls} times", "setup": {'faults': None, 'monitor': True, 'bus': True, 'admission': {'[g]': [{'supervisor': {'partial': True, 'succeeded': 1, 'failed': 1, 'output': 'half', 'tree': {'root': 'goal_h', 'task': 'Build the harbour', 'nodes': [{'id': 'n1', 'task': 'lay the pier'}, {'id': 'n2', 'task': 'raise the crane', 'dependsOn': ['n1']}, {'id': 'n3', 'task': 'paint', 'dependsOn': ['n2'], 'depth': 1}]}, 'nodes': [{'id': 'n1'}, {'id': 'n2', 'status': 'failed'}], 'wait': 1}}]}, 'runs': {'[a]': [{'wait': 1}], '[f]': [{'status': 'failed', 'reason': 'provider blew up', 'wait': 1}, {'wait': 2}], '[t]': [{'throws': 'no'}], '[q]': [{'status': 'blocked', 'reason': 'blocked:ask_user', 'text': 'Which?', 'wait': 1}]}} | {"faults": {"attachGoalRoot": [1] * calls}},
        "ops": [{'op': 'submit', 'prompt': '[a] ok', 'chat': 'c1'}, {'op': 'advance', 'ms': 20}, {'op': 'submit', 'prompt': '[f] bad', 'chat': 'c1', 'options': {'origin': 'user'}}, {'op': 'advance', 'ms': 20}, {'op': 'submit', 'prompt': '[t] plain', 'chat': 'c2'}, {'op': 'advance', 'ms': 20}, {'op': 'submit', 'prompt': '[q] ask', 'chat': 'c3', 'options': {'origin': 'user'}}, {'op': 'advance', 'ms': 20}, {'op': 'submit', 'prompt': '[g] goal', 'chat': 'c4', 'options': {'origin': 'user', 'forceSharedPlanning': True}}, {'op': 'advance', 'ms': 20}, {'op': 'advance', 'ms': 400000}, {'op': 'advance', 'ms': 400000}]})
for method in ["retryTask", "listTasks", "findLatestLineageTask", "listRecoverableTasks"]:
    scenario(f"{method} throws while missions recover", [sub("[f] bad", origin="user"), adv(20), on("restart"), adv(20)] + [adv(700000)] * 3,
        faults={method: [1, 1, 0, 1]}, runs={"[f]": [{**fail, "wait": 1}, {**fail, "wait": 2}, {"wait": 3}]})
scenario("a real wallet and the daemon's budget", [sub("[u] 1", origin="user"), sub("[u] 2", "c2", agentId="g", campaignId="k"), adv(20), sub("[u] 3", "c3", origin="user"),
    sub("[u] 4", "c4", origin="daemon", triggerName="nightly"), adv(20), adv(3700000), adv(90000000)], tracker=True,
    realWallet={"STRADA_BUDGET_TASK_RESERVATION_USD": "0.2", "STRADA_BUDGET_DAILY_USD": "0.5", "AGENT_DEFAULT_BUDGET_USD": "0.3"},
    runs={"[u]": [{"wait": 5, "usage": [{"provider": "claude", "model": "claude-opus-4", "inputTokens": 20000, "outputTokens": 6000}]}]})
scenario("a node's own lease", [on("envelope", run="r1", prompt="[a] node", sourceRoot=True, params={"conversationId": "cv", "userId": "u", "assignedProvider": "p",
    "assignedModel": "m", "goalContext": {"rootId": "g", "nodeId": "n"}, "monitorScope": "s", "userContent": PICTURE, "attachments": FILES}), adv(9),
    on("envelope", run="r2", prompt="[a] node", params={"workspacePolicy": "none"}), adv(9), on("envelope", run="r3", prompt="[a] node", callerLease=True), adv(9)],
    runs={"[a]": [{"scopes": True}]}, leases={})
for label, commit in [("with a note", {"result": {"written": ["a"], "conflicts": ["b"], "quarantined": 1, "conflictsQuarantinedUnder": "q"}}),
                      ("lost", {"commitThrows": "L" * 280 + "\U0001f6a2" * 20}), ("of a missing workspace", {"missing": True})]:
    scenario(f"a node's publication {label}", [on("envelope", run="r1", prompt="[a] node"), adv(20)], runs={"[a]": [{"text": "out"}]}, leases={"commits": [commit]})
scenario("a node whose workspace vanishes is stopped", [on("envelope", run="r1", prompt="[h] node"), adv(20), on("vanish"), adv(20)],
    runs={"[h]": [{"hang": True}]}, leases={})
scenario("a node its caller cancels", [on("envelope", run="r1", prompt="[h] node"), adv(20), on("abortEnvelope", run="r1"), adv(20)], runs={"[h]": [{"hang": True}]}, leases={})
scenario("a mission replayed by hand is left alone", [sub("[f] m", origin="user"), adv(20), on("replay", t=0), adv(400000), on("replayed", carried=True), adv(400000)],
    runs={"[f]": [{**fail, "wait": 1}, {}]})
scenario("tool calls re-arm the watchdog and chat activity touches the row", [sub("[h] hang", "c7"), adv(900), on("tool"), adv(900), on("liveness", chat="c7"), adv(300)],
    inactivity=1000, runs={"[h]": [{"hang": True}]})
SEED = {"commit": "seed", "files": {"a.txt": "one\n"}}
shipped = lambda branch, files, **kw: {"[g]": [sup(success=True, output="built", branch=branch, files=files, **kw)]}
scenario("a delivered branch that conflicts stays unmerged", [on("repo", steps=[SEED, {"commit": "move", "files": {"a.txt": "three\n"}}]),
    {**sub("[g] ship", **MISSION), "io": 3000}], git=True, admission=shipped("feature/new", {"a.txt": "two\n"}, **{"from": "main~1"}))
scenario("a branch is delivered while the tree is dirty", [on("repo", steps=[SEED, {"write": {"a.txt": "dirty\n"}}]), {**sub("[g] ship", **MISSION), "io": 3000}],
    git=True, admission=shipped("feature/x", {"a.txt": "four\n"}))
scenario("a branch with a person's name is not merged", [{**sub("[g] ship", **MISSION), "io": 3000}], git=True, admission=shipped("person/work", {"b.txt": "b\n"}))
# One letter of the fake key goes escaped, so that no committed line looks like a key.
text = json.dumps(S, ensure_ascii=False, indent=0).replace("sk-" + "ant-", "sk-" + "a\\u006et-")
pathlib.Path(__file__).with_name("scenarios.json").write_text(text + "\n")
