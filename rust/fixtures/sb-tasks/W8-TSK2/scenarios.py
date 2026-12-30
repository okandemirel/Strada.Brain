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
scenario("sub goal joins the parent episode", [sub("[a] part", monitorScope="parent-scope"), adv(20)], runs={"[a]": [{}]}, monitor=True, campaignDoc=True)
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
# One letter of the fake key goes escaped, so that no committed line looks like a key.
text = json.dumps(S, ensure_ascii=False, indent=0).replace("sk-" + "ant-", "sk-" + "a\\u006et-")
pathlib.Path(__file__).with_name("scenarios.json").write_text(text + "\n")
