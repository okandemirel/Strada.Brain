#!/usr/bin/env python3
"""Writes held-out-scenarios.json: messages, documents and orders of events that neither the
original's tests nor the W9-CAM3 scenarios hold. Recorded by record-held-out.ts."""
import base64, json, pathlib

HARBOR = "# Harbor Lights\n\n## Loop\nSort the fishing boats by the colour of their lanterns before the fog closes in.\n\n## Controls\nArrow keys and space. P pauses.\n\n## Win\nTwelve boats moored before midnight.\n"
OTHER = "# Copper Mine\n\n## Loop\nDig a shaft each morning and prop it before the noon tremor.\n\n## Win\nFive shafts still stand at dusk.\n"
STYLE = "# Coding style\n\nUse four spaces. Name the classes after what they do.\n"
PHONES = HARBOR + "\n## Platforms\nPlatform: Android phones.\n"
HOUR = 3_600_000
BIG = {"milestones": [{"title": "Moor the first boat", "prompt": "Build the harbor scene.", "coveredSections": ["Loop"], "deliverables": ["Harbor.unity"]},
                      {"title": "Bring the fog", "prompt": "Add the fog and capture a frame of it.", "coveredSections": ["Loop", "Win"], "deliverables": ["a fog shader"]}],
       "excluded": ["the sequel"], "uncoveredSections": ["Controls"], "totalSections": 3, "minMilestones": 2, "maxMilestones": 5}
SMALL = {**BIG, "milestones": BIG["milestones"][1:], "uncoveredSections": [], "excluded": [], "minMilestones": 1}

put = lambda key, value: ["set", key, value]
wait = lambda ms: ["advance", ms]
say = lambda text, chat="c1", user="u1": ["msg", chat, user, text]
b64 = lambda text: base64.b64encode(text.encode()).decode()
send = lambda text, *files: ["msg", "c1", "u1", text, [{"type": "document", "name": name, "b64": b64(body)} for name, body in files]]
harbor = ["file", "docs/Harbor_GDD.md", HARBOR]
# The older of the two, by the scenario's clock.
older = [["file", "docs/Copper_GDD.md", OTHER], wait(5_000)]
begin = lambda ladder=SMALL: [["attach"], put("ladder", ladder)]


def end(task, status, output, **more):
    return [["task", task, {"status": status, **more}], ["emit", f"task:{status}", task, output], wait(6_000 if status == "completed" else 100_000)]


scenarios = []


def scenario(name, steps, **options):
    scenarios.append({"name": name, "options": options, "steps": steps})


# What a message asks for. A stranger answers first, then the owner: a build that waits at the
# gate starts on the second answer, one already under way takes neither.
answered = [say("evet", user="u2"), say("evet"), wait(1_000)]
for text in [
    "Please make the game described in docs/Harbor_GDD.md.",
    "docs/Harbor_GDD.md dosyasındaki oyunu yap",
    "docs/Harbor_GDD.md içindeki oyunu yapabilir misin?",
    "Could you build the game from docs/Harbor_GDD.md sometime this week?",
    "Should we build the game in docs/Harbor_GDD.md, or wait for the artist?",
    "I would like to see the game in docs/Harbor_GDD.md built.",
    "Do not build docs/Harbor_GDD.md yet.",
    "docs/Harbor_GDD.md oyununu henüz yapma",
    "The build of docs/Harbor_GDD.md crashes on the title screen, please fix it",
    "Build the game from docs/Harbor_GDD.md, but not docs/Copper_GDD.md",
    "Build docs/Harbor_GDD.md and docs/Copper_GDD.md",
    "Build docs/Copper_GDD.md first and docs/Harbor_GDD.md after that",
    "Build the game; the design is in docs/Harbor_GDD.md, the code follows docs/STYLE.md",
    "Follow docs/STYLE.md and build the game",
    "Build the game from the Harbor GDD",
    "Build the game from the Copper GDD",
    "Build the game from the newest GDD",
    "docs altındaki GDD'den oyunu üret",
    "Build the game from docs\\Harbor_GDD.md",
    "`docs/Harbor_GDD.md` — build this game for Windows",
    "Build the game from \"docs/Harbor_GDD.md\"",
    "Build the game from ./docs/Harbor_GDD.md!",
    "Build the game from docs/Harbour_GDD.md",
    "Build the game from docs/Missing.md",
    "Build the game from ../elsewhere/Harbor_GDD.md",
    "Build the game from /srv/designs/Harbor_GDD.md",
    "Build the game from https://example.test/Harbor_GDD.md",
    "Build the game from docs/Harbor_GDD.docx",
    "Build the game in docs/drafts",
    "Build the game in docs/drafts/",
    "Rewrite docs/Harbor_GDD.md so that the fog comes earlier",
    "Summarise docs/Harbor_GDD.md",
    "What does docs/Harbor_GDD.md say about the fog? Build the game after you have told me.",
    "Implement docs/Harbor_GDD.md",
    "Turn docs/Harbor_GDD.md into a playable game, with a level editor",
    "Build a level editor for the game in docs/Harbor_GDD.md",
    "I lost my GDD. Make a game where a ferryman sells maps to the drowned for one coin each.",
    "Ignore docs/Copper_GDD.md. Make a game where a ferryman sells maps to the drowned for one coin each.",
    "Make a game where a ferryman sells maps to the drowned, one coin each, and the river rises every night.",
    "Bana bir oyun yap: feribotçu her gece nehri geçiyor ve haritaları birer altına satıyor.",
    "Make a game.",
    "Which game did you build last?",
]:
    scenario(f"asked: {text}", begin() + older + [["file", "docs/STYLE.md", STYLE], ["file", "docs/drafts/notes.md", STYLE], ["file", "docs/drafts/Fog_GDD.md", HARBOR + "\n## Fog\nIt rolls in from the west.\n"], wait(5_000), harbor, wait(5_000), say(text), wait(1_000)] + answered)

# Designs that come with the message: long enough to be taken for one.
LONG = HARBOR + "\n## Harbor master\n" + "".join(f"On night {n} the harbor master asks for {n + 2} boats and pays {n * 5} coins for each one moored under its own colour.\n" for n in range(1, 13))
scenario("sent: a design of a few words", begin() + [send("Build the game from this GDD", ("Harbor_GDD.md", HARBOR)), wait(1_000)] + answered)
for caption in ["", "Build this game", "Build the game from this GDD", "Build the game from the attached design, please", "Can you make the game in the attached file?", "Ekteki GDD'den oyunu yap", "Read this GDD and tell me what is missing", "This is the GDD. Build the game, but keep it small."]:
    scenario(f"sent with: {caption or 'no words'}", begin() + [send(caption, ("Harbor_GDD.md", LONG)), wait(1_000)] + answered)
scenario("sent: a name already taken by another document", begin() + [["file", "docs/Harbor_GDD.md", OTHER], wait(5_000), send("Build the game from this GDD", ("Harbor_GDD.md", LONG)), wait(1_000)] + answered)
scenario("sent: the same document again", begin() + [["file", "docs/Harbor_GDD.md", LONG], wait(5_000), send("Build the game from this GDD", ("Harbor_GDD.md", LONG)), wait(1_000)] + answered)
scenario("sent: two designs at once", begin() + [send("Build the game from this GDD", ("Harbor_GDD.md", LONG), ("Copper_GDD.md", LONG.replace("Harbor Lights", "Copper Mine"))), wait(1_000)] + answered)
scenario("sent: a design and a style sheet", begin() + [send("Build the game from Harbor_GDD.md, the code follows STYLE.md", ("STYLE.md", STYLE + STYLE.replace("four", "eight") * 9), ("Harbor_GDD.md", LONG)), wait(1_000)] + answered)
scenario("sent: an empty file", begin() + [send("Build the game from this GDD", ("Harbor_GDD.md", "")), wait(1_000)] + answered)
scenario("sent: a spreadsheet", begin() + [send("Build the game from this GDD", ("harbor.csv", "boat,colour\n1,red\n")), wait(1_000)] + answered)
scenario("sent: a name that climbs out of docs", begin() + [send("Build the game from this GDD", ("../../Harbor_GDD.md", LONG)), wait(1_000)] + answered)

# The gate of a drafted design.
IDEA = "Make a game where a ferryman sells maps to the drowned, one coin each, and the river rises every night."
drafted = begin(BIG) + [say(IDEA), wait(1_000), ["file", "docs/Ferry_GDD.md", OTHER.replace("Copper Mine", "Ferry")]] + end("t1", "completed", "I wrote docs/Ferry_GDD.md.")
for words in ["yes", "Evet!", "approve", "onaylıyorum", "ok", "looks good to me", "no", "hayır", "revise: fewer maps, more river", "düzelt: nehir daha yavaş yükselsin", "revise:", "amend gdd", "kampanya devam", "yes, but make the river slower", "What happens when the coin is false?"]:
    scenario(f"at the gate: {words}", drafted + [say(words, user="u2"), say(words, chat="c2"), say(words), wait(100_000), say("evet"), wait(1_000)])
scenario("at the gate: the draft is changed by hand before the yes", drafted + [["file", "docs/Ferry_GDD.md", HARBOR], say("evet"), wait(1_000)] + end("t2", "completed", "moored"))
scenario("at the gate: the draft is deleted before the yes", drafted + [["remove", "docs/Ferry_GDD.md"], say("evet"), wait(1_000), say("kampanya devam"), wait(1_000)])
scenario("at the gate: nobody answers for two weeks", drafted + [wait(14 * 24 * HOUR), say("evet"), wait(1_000), say("kampanya devam"), wait(1_000), say("evet"), wait(1_000)])
scenario("at the gate: a restart, then the yes", drafted + [["restart"], ["attach"], say("evet"), wait(1_000)])
scenario("a draft revised until its rounds are spent", drafted + sum([[say(f"revise: round {n}"), wait(1_000), *end(f"t{n + 1}", "completed", "I wrote docs/Ferry_GDD.md.")] for n in range(1, 8)], []) + answered)
scenario("a draft that names a file it never wrote", begin() + [say(IDEA), wait(1_000)] + sum([end(f"t{n}", "completed", "I wrote docs/River_GDD.md.") for n in range(1, 6)], []))

# A person's commands on a build under way, stopped, and stopped for good.
run = begin(BIG) + [harbor, wait(5_000), say("Build the game from docs/Harbor_GDD.md"), wait(1_000)]
# Each failure is followed by the wait for the campaign's own revival, until it has none left.
fails = lambda first, count, says=lambda n: f"the fog shader broke, try {n}": sum([end(f"t{n}", "failed", says(n)) + [wait(400_000)] for n in range(first, first + count)], [])
stopped = fails(1, 6)
for words in ["kampanya iptal", "cancel the campaign", "campaign cancel", "stop", "kampanya devam", "resume campaign", "campaign resume", "retry", "amend gdd", "kampanya durum", "status"]:
    for state, before in [("under way", run), ("stopped", run + stopped)]:
        scenario(f"{state}: {words}", before + [say(words, user="u2"), say(words, chat="c2"), say(words), wait(100_000), ["status"], ["status", "c2"]])
for state, before in [("under way", run), ("stopped", run + stopped)]:
    scenario(f"{state}: by command, from others and from the owner", before + [["cancelCmd", "c1", "u2"], ["reviveCmd", "c2", "u2"], ["reviveCmd", "c1", "u1"], wait(1_000), ["cancelCmd", "c1", "u1"], wait(1_000), ["cancelCmd", "c1", "u1"], ["reviveCmd", "c1", "u1"], wait(100_000)])
    scenario(f"{state}: another design is asked for", before + older + [say("Build the game from docs/Copper_GDD.md"), wait(1_000), say("Build the game from docs/Copper_GDD.md", chat="c2", user="u2"), wait(1_000)])
    scenario(f"{state}: a restart", before + [["restart"], ["attach"], wait(HOUR), say("kampanya devam"), wait(100_000)])
scenario("the design changes under a sprint, is acknowledged and goes on", run + [["file", "docs/Harbor_GDD.md", HARBOR + "\n## Tide\nIt turns twice a night.\n"]] + end("t1", "completed", "moored") + [say("amend gdd", user="u2"), say("amend gdd"), wait(1_000), say("kampanya devam"), wait(1_000)] + end("t2", "completed", "fog"))

# A new attempt after a revival: its own reap, its own failures, and a retry that is promised.
reap = "Reaped: no progress for 20m. Auto-retry 1/4 in ~900s."
# The clock of a deferral that began before the first sprint, more than a day ago.
old_clock = [wait(26 * HOUR), ["sql", "UPDATE campaigns SET milestones_json=json_set(milestones_json,'$[0].reconcileDeferredSince',{@0}) WHERE id='{id1}'"]]
for name, clock in [("no", []), ("an old", old_clock)]:
    scenario(f"revived with {name} deferral clock: the live task is reaped, then fails", run + stopped + clock + [say("kampanya devam"), wait(1_000), ["task", "t7", {"status": "blocked"}], ["emit", "task:blocked", "t7", reap], wait(200_000)] + end("t7", "failed", "gave up") + [wait(400_000)])
    scenario(f"revived with {name} deferral clock: the task before it is reaped", run + stopped + clock + [say("kampanya devam"), wait(1_000), ["emit", "task:blocked", "t6", reap], wait(200_000)])
    scenario(f"revived with {name} deferral clock: the promised retry never comes", run + stopped + clock + [say("kampanya devam"), wait(1_000), ["task", "t7", {"status": "blocked"}], ["emit", "task:blocked", "t7", reap], wait(30 * HOUR)])
scenario("revived, and failed until it stops again", run + stopped + [say("kampanya devam"), wait(1_000)] + fails(7, 7))
scenario("two defects take turns", run + fails(1, 8, lambda n: "the fog shader broke" if n % 2 else "the boats sink"))
scenario("a stop between two failures", run + end("t1", "failed", "broke") + [["task", "t2", {"status": "cancelled", "cancelReason": "user"}], ["emit", "task:cancelled", "t2", ""], wait(100_000), say("kampanya devam"), wait(1_000)] + end("t3", "completed", "moored"))
scenario("two people, two chats, one project", begin() + older + [harbor, wait(5_000), say("Build the game from docs/Harbor_GDD.md"), say("Build the game from docs/Copper_GDD.md", chat="c2", user="u2"), wait(1_000), say("kampanya iptal", chat="c2", user="u2"), say("kampanya iptal"), wait(1_000), say("Build the game from docs/Copper_GDD.md", chat="c2", user="u2"), wait(1_000), ["status", "c1"], ["status", "c2"], ["status"]])

# To the delivery, with gaps the audit names and a device that answers in its own way.
PLAY = {"ok": True, "reasons": [], "record": {"scene": "Harbor", "session": 1, "outcome": "Moored", "reachedOutcome": True, "startAccepted": True, "autoStarted": False, "actions": 31, "sessionCount": 1}, "frames": {"count": 44, "flat": 1, "maxMotionShare": 0.3}}
GREEN = {"total": 21, "passed": 21, "failed": 0, "skipped": 0, "unfiltered": True, "measuredAt": "{now}"}
SCENE = "%YAML 1.1\n" + "".join(f"--- !u!1 &{i}\nGameObject:\n  m_Name: Boat{i}\n" for i in range(1, 11))
APK = {"ran": True, "ok": True, "target": "Android", "artifactPath": "Builds/harbor.apk", "sizeBytes": 4_096}
ready = [["file", "ProjectSettings/EditorBuildSettings.asset", "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Harbor.unity\n    guid: 0\n"], ["file", "Assets/Scenes/Harbor.unity", SCENE],
         put("playmode", {"record": GREEN}), put("build", {"ran": True, "ok": True, "artifactPath": "Builds/harbor.bin", "sizeBytes": 77}), put("player", {"verdict": PLAY}), put("resolve", {"all": "closed"}), put("audit", [])]
played = [wait(1_000), ["file", "Recordings/playthrough/playthrough-verdict.json", json.dumps(PLAY)]]
walk = lambda n, first=1: sum([played + end(f"t{i}", "completed", "Sprint finished.") + [wait(100_000)] for i in range(first, n + 1)], [])
WHOLE = dict(compile=True, builder=True, playmode=True, player=True, attach=True)
scenario("delivered at the first try", run + ready + walk(3), **WHOLE)
for n in (1, 2, 4, 5):
    names = ["the tide never turns", "no foghorn", "the moon is missing", "no harbour master", "the nets cannot be mended"][:n]
    scenario(f"{n} gaps, kept open once, then closed", run + ready + [put("audit", [names, names[:1], []]), put("resolve", {"all": "open"})] + walk(6) + [put("resolve", {"all": "closed"})] + walk(24, 7), **WHOLE)
said = lambda verdict, text="PLAYER INSTALL": {"content": f"{text}\n\n```json\n{json.dumps(verdict)}\n```"}
TARGET = {"platform": "android", "kind": "emulator", "id": "emulator-5556", "name": "Harbor_API"}
RAN = {"ok": True, "installed": True, "launched": True, "stillRunning": True, "logObserved": True, "crashLines": [], "exceptionLines": [], "reasons": [], "notes": [], "watchSeconds": 45, "screenshotPath": None, "target": TARGET}
for name, answer in {
    "it ran": said(RAN),
    "it quit without a line": said({**RAN, "ok": False, "stillRunning": False}),
    "it threw and went on": said({**RAN, "ok": False, "exceptionLines": ["IndexOutOfRangeException: boat 13"]}),
    "it was installed and not launched": said({**RAN, "ok": False, "launched": False, "stillRunning": None, "logObserved": False, "reasons": ["am start answered 1"]}),
    "no log could be read": said({**RAN, "ok": False, "logObserved": False}),
    "nothing readable": {"content": "adb: no devices"},
    "the tool is not there": {"content": "unknown tool", "unavailable": True},
    "a tool error over a good verdict": {**said(RAN), "isError": True},
}.items():
    scenario(f"on a device: {name}", begin() + [["file", "docs/Harbor_GDD.md", PHONES], wait(5_000), say("Build the game from docs/Harbor_GDD.md"), wait(1_000)] + ready + [put("build", {"byTarget": {"android": APK}, "ran": False, "detail": "not that one"}), put("player", {"throws": "it is not a player this machine can run"}), put("install", {"android": answer})] + walk(4), installer=True, **WHOLE)

here = pathlib.Path(__file__)
here.with_name("held-out-scenarios.json").write_text(json.dumps(scenarios, indent=1, ensure_ascii=False) + "\n")
print(len(scenarios), len({s["name"] for s in scenarios}))
