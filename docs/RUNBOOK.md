# Strada.Brain — Operations Runbook

What to do when the daemon, a campaign, a mission or a Unity tool misbehaves.
Every step here names the file or command it reads; nothing is inferred.
Paths are the defaults (`~/.strada` is `STRADA_HOME`).

## 1. Is it alive?

| Check | Command | Healthy answer |
|---|---|---|
| Processes | `pgrep -fl "src/index.ts (cli\|start)"` | two `node` pids (the tsx launcher and the loader) |
| Web health | `curl -s http://127.0.0.1:3000/health` | `{"status":"ok", …}` |
| Boot report | `grep -E "Boot report\|Loaded Strada.MCP tools" ~/.strada/strada-brain.log \| tail -2` | a `Loaded Strada.MCP tools` line after the last boot; the boot report lists degraded stages by name |
| Supervisor death | `<Strada.Brain>/.strada/supervisor-dead.json` (written when the supervisor gives up restarting; consumed and reported at the next boot) | absent |
| One-shot read-out | `./strada status` (or `node node_modules/tsx/dist/cli.mjs src/index.ts status`) | `Health: ok (up …)`, `Providers: no bench in effect`, the live campaign's milestone or `Campaign: none active`, `Last auto-update: pulled … ago` |

CI boots the built daemon on every push (`npm run smoke:boot`: throwaway home,
no credentials, stub Ollama, `/health` must say ok, SIGTERM must exit cleanly);
the same command works locally after `npm run build` and prints the daemon's
output when the boot fails.

Two things the daemon learns by itself and `strada status` reports: a provider
whose turn hung past the hard ceiling gets a learned context ceiling (0.8 × the
hung turn's size, persisted in `context-ceilings.json` beside
`provider-health.json`; compaction plans against it; `OPENCODE_CONTEXT_WINDOW`
still overrides), and a tool offer that alone takes more than a quarter of the
window is logged once per provider as the thing to narrow — the conversation
is never compacted below 35 % of the window to make room for schemas.

`strada status` reads four sources and says when one is not readable rather
than skipping it: the web `/health` endpoint, `provider-health.json` (only
benches whose cooldown is still ahead are listed, with the retry time and the
last error), `campaigns.db` (active campaigns with their current milestone,
failed ones with their auto-revive appointment, else the last finished one),
and `<install>/.strada/auto-update.json` (the updater's last twenty outcomes:
`pulled`, `rolled-back`, `rollback-refused`, `deferred`).

The daemon logs to `~/.strada/strada-brain.log` (rotated `.gz` beside it) and
uncaught errors to `~/.strada/strada-brain-error.log`.

## 2. Restart (the only supported way)

Never kill a run mid-task: the workspace lease commits at task end, and a kill
before that loses the sprint's work into a salvage branch. Restart at a task
boundary (`Task settling` / `Task completed` in the log) or into a task that is
only minutes old — the boot re-arm resubmits paused and blocked missions
90 s after boot.

```bash
pkill -f "src/index.ts (cli|start)"; until ! pgrep -f "src/index.ts (cli|start)" >/dev/null; do sleep 1; done
nohup node node_modules/tsx/dist/cli.mjs src/index.ts start --channel cli,web \
  0<> ~/.strada/cli-stdin.fifo >> ~/.strada/strada-brain.log 2>&1 & disown
until grep -q "Loaded Strada.MCP tools" <(tail -c 400000 ~/.strada/strada-brain.log); do sleep 2; done
```

A parent-only kill leaves the loader running and the daemon looks dead while it
is not: always check both pids are gone. Tasks marked `blocked on shutdown` are
resumed by the re-arm pass; `Re-arming keep-alive orphaned by restart` in the
log is the confirmation.

## 3. Talking to the daemon

Commands go through the CLI fifo (`echo "/campaign" > ~/.strada/cli-stdin.fifo`)
or the web chat. The ones an operator needs:

| Command | Does |
|---|---|
| `/campaign` (`/kampanya`) | measured campaign status: milestones, attempts, time box, compile, play-through, player build, GDD numbers, proofs still owed, current task, self-revival timer |
| `/campaign revive` / `kampanya devam` (the words are the whole message) | resume a NOT DELIVERED or failed campaign now with a fresh budget (it also resumes by itself 15 min after a NOT DELIVERED report); only the person who started the campaign, and on a shared chat roster only if that person is the operator (§6c) |
| `/campaign cancel` / `kampanya iptal` | stop the chat's campaign, including one paused for a self-revival, so nothing more is submitted; only the person who started it |
| `amend gdd` | accept the GDD as it is on disk now as the approved one (clears a drift refusal), also after a NOT DELIVERED report; only the person who started the campaign |
| `/campaign measure` / `/measure` | run the delivery-gate structural measurement on the project now |
| `/guardian` (`/bekçi`) | real-tree guardian: last compile verdict, play-through rung, fix task, escalation |
| `/status [taskId]` · `/cancel <taskId>` · `/retry` · `/resume <taskId>` | task lifecycle; `/resume` reports honestly when a task cannot be resumed |

## 4. Where the evidence is

| Evidence | Path | Written by |
|---|---|---|
| Play-through verdict (ok/reasons, sessions, timing, frames) | `<project>/Recordings/playthrough/playthrough-verdict.json` + `frame_*.png` | `unity_playthrough` (Strada.MCP); the campaign reads it at every sprint, requires it ok at the last |
| Player build | `<project>/Builds/<target>/…`, verdict in the tool output JSON | `unity_build_player`, run by the campaign itself at the final gate |
| Play-through inside the built player (real frame rate) | `<project>/Recordings/player-playthrough/playthrough-verdict.json` + `frame_*.png` | `unity_run_player`, run by the campaign itself right after a successful build; its fps answers the GDD's frame-rate target |
| Tool failures (full input/output) | `~/.strada/tool-failures/<date>/<time>-<tool>.txt` | every failed tool call |
| Provider health / cooldowns | `~/.strada/provider-health.json` (identity = endpoint\|model\|key hash; credential cooldown 8 h) | provider fallback chain |
| Lease workspaces | `$TMPDIR/strada-workspaces/<task>-<uuid>` (git worktrees under `<project>/.git/worktrees`), `.strada-lease-owner.json` names the owning pid | workspace lease manager |
| Lease conflicts (project kept, agent copy quarantined) | `<project>/.strada/lease-conflicts/<lease>/` | lease commit |
| Salvage branches (commits that did not land) | `git -C <project> branch --list "lease-salvage/*"` (the same in a submodule) | lease release, boot salvage |
| Tasks | `~/.strada/tasks.db` | task manager |
| Campaigns | `~/.strada/strada.db` | campaign storage |

## 5. Reading a delivery report

The headline follows the newest measurement, never the ladder's mood:

- `🏁 Campaign delivery — game build complete` — every proof stood: unfiltered green suite, compile ok, play-through ok, GDD numbers met or disclosed as not measurable, player built (path + size in the report), structure and scene hygiene ok.
- `⛔ NOT DELIVERED — …` — a proof is missing after the bounce budget. The campaign is `failed`, names the proofs, and resumes the final sprint by itself after 15 min. Nothing is delivered with a caveat.

Lines starting `GDD … : MET / NOT MET / NOT MEASURED` are the GDD's own numbers
(frame rate, boot time, level count, session length). A frame rate from the
batch editor is always NOT MEASURED — it is a loop rate, not the player's.

## 6. Common situations

| Symptom | Read | Do |
|---|---|---|
| Every provider "cooling down" | `provider-health.json`, log `provider_unavailable` | wait for the horizon the file names, or add a key in `.env` (never copy `.env` anywhere) |
| Mission keeps failing verification with the same reason | `/campaign`, the mission's `Mission keep-alive scheduled … reason` lines | the reason is the work; the system retries with backoff (attempt N, up to 8 min) |
| Real tree red | `/guardian` | the guardian opens its own fix task (workspacePolicy none); a play-through rung runs after a green compile at most every 20 min |
| Two Unity runs at once | log `Waited for the Unity editor … behind …` | expected: batch-mode tools queue on the editor lock |
| Lease dir left behind after a crash | `.strada-lease-owner.json` pid not alive | the next boot salvages it: it publishes the files, replays the commits made in the lease, and keeps what it could not replay on a `lease-salvage/*` branch — a lease left by an older version, or one that took in a commit the project no longer holds, has every commit kept there and none replayed. Do not delete it by hand |
| `Task workspace had conflicting files — project kept, agent copy quarantined` | `<project>/.strada/lease-conflicts/` | the project's copy won because it changed during the run, a commit made while the workspace was being set up included; merge by hand if the agent's copy is wanted. A crashed lease left by an older version keeps every file this way where the project no longer holds what the lease was given, and all of them when the lease's reflog cannot say what that was |

## 6b. The portal's instance owner (shared instances)

One daemon serves more than one browser. The FIRST identity the portal ever
issues owns the instance: only the owner writes settings and `.env`, starts or
stops the daemon, switches the provider, toggles autonomous mode or decides a
change review. Everyone else is a guest, whose own chats, boards, canvases,
attachments and tasks stay their own. The owner is recorded in
`<memory.dbPath>/web-identities.db` and survives restarts; the model itself is
`src/channels/web/instance-access.ts`.

**If the owner's browser loses its storage** it comes back as a guest, and every
owner-only power is then refused with a reason that names the identity. That is
inherent to "the first identity owns the instance", and the way back is an
explicit handover — NOT deleting the owner row, which the boot-time adoption of
the oldest established identity simply undoes:

1. open the portal in the replacement browser and let it connect once. It is
   issued an identity and stores it as `strada-profileId` in that browser's
   localStorage (DevTools → Application → Local Storage);
2. stop the daemon (§2) — this database must not be open for a write twice;
3. hand ownership over, either through `WebIdentityStore.reassignOwner(<profile
   id>)` or with the SQL it performs — which writes NOTHING unless that id is one
   this instance actually issued, and tells you which happened:

   ```sh
   sqlite3 "$HOME/.strada/db/web-identities.db" \
     "UPDATE web_instance_meta SET value = '<the new profile id>'
       WHERE key = 'owner_profile_id'
         AND EXISTS (SELECT 1 FROM web_identities WHERE profile_id = '<the new profile id>');
      SELECT changes() AS applied;"
   ```

   `applied` is **1** when the handover happened and **0** when the id is not an
   identity this instance issued — a typo, or a profile copied from the wrong
   browser. A 0 means nothing changed: fix the id and run it again.

4. start the daemon, and confirm: the replacement browser writes settings without
   a refusal, and the lost identity is now an ordinary guest.

Both routes refuse an id the instance never issued and leave the current owner
alone, so a typo in step 3 cannot leave the instance with an owner nobody can
present and every owner-only power refused for everybody. Deleting the whole
`web-identities.db` is the nuclear option: every identity is revoked, every
browser gets a fresh one, and the first to connect owns the instance again.

| Symptom | Read | Do |
|---|---|---|
| `deny:guest-owner-only` / `deny:unidentified` on settings, daemon control or a change review | the refusal names the identity and the owner | you are a guest on this instance: hand ownership over as above, or ask the owner |
| `unavailable:identity-store` (HTTP 503) on those surfaces | the log line `identity store could not be opened` / `not examinable` | the identity database exists and cannot be read (permissions on `<memory.dbPath>`, a lock, a corrupt page). Nothing is granted while it cannot be read — fix the file, no restart needed |

## 6c. The operator on a shared chat roster

Telegram, Discord, Slack and Teams admit people by id. A roster of exactly one
id is that person's instance. A roster of more (or one a Discord role or Teams
open access opens) is shared, and there only the ids named in
`TELEGRAM_OWNER_USER_IDS`, `DISCORD_OWNER_USER_IDS`, `SLACK_OWNER_USER_IDS` or
`TEAMS_OWNER_USER_IDS` keep the owner-only chat commands (`/daemon start|stop`,
`/autonomous on|off`, `/token`, `/routing preset`, `/persona switch|create|delete`,
`/model` changes, `/vault init|sync`, `/campaign revive`, `/run`) and the
sentences that stand in for them ("I raised the budget to 100000k", "full
autonomy please", "kampanya devam"). Everyone else gets `Refused: guest identity
<id> may not …`. Only a whole-sentence instruction counts ("Use the formal
persona."), never a line that merely names one ("Add a casual mode for new
players."); a sentence that turns autonomy off for its speaker is never refused,
and a daemon task's own prompt is never judged at all. Nor is a `/goal`'s text:
it runs in the background, and sets no persona or autonomy for anyone (use
`/persona switch` or `/autonomous on`). With no id named, nobody on a shared roster has these powers,
the operator included, and a failed campaign then revives only by itself.
Each named id must also be admitted by the channel's allowlist.

## 6d. Backups (`scripts/backup.sh`)

Run it from a built checkout (`npm run build`). Settings of the script itself
(`BACKUP_DIR`, `RETENTION_DAYS`, `KEEP_COUNT`, `RCLONE_REMOTE`, `AWS_S3_BUCKET`,
webhooks) and `UNITY_PROJECT_PATH` are read from its environment only.

**Which data.** The memory root and the Strada home are resolved the way the
runtime resolves them, from any directory: the config root's `.env`,
`MEMORY_DB_PATH` and `STRADA_HOME`, with the environment winning over `.env`. A
relative `MEMORY_DB_PATH` is relative to the config root. The run prints the
memory root it chose.

**When it fails.** A memory root that does not exist or holds no database fails
the run (non-zero exit, failure webhook). That run writes no archive, the Strada
home's databases included, sends nothing off-site and expires nothing.

**Off-site copies are never deleted.** The script runs `rclone copy` and
`aws s3 sync` without `--delete`. `RETENTION_DAYS` and `KEEP_COUNT` apply to
`BACKUP_DIR` only, so set an age rule on the remote itself (for example a bucket
lifecycle rule), or it grows without bound.

**Upgrading.** If you relied on the rclone remote being trimmed to match
`BACKUP_DIR`, add that age rule. Run the script once by hand and check the
`Memory root:` line: a cron job that used to succeed against the wrong directory
now fails.

## 7. Checks you can run yourself

Each of these PERFORMS the thing it reports, and each says NOT MEASURED (never
"ok") for the parts it could not perform. The exit codes are the same
everywhere: **0** ran and passed, **1** ran and failed, **2** bad invocation,
**3** something the run needed did NOT run — unproven, never accepted.

| Command | What it actually does | Where it stops |
|---|---|---|
| `npm run smoke:boot` | boots the built CLI and shuts it down | needs `dist/` (run `npm run build` first) |
| `node scripts/ci/first-run-rehearsal.mjs` | walks a new developer's path in a THROWAWAY home and project: `strada doctor` with no configuration (must fail and name the setup command), a configuration written through production's persistence, then `strada doctor` again | the human trial (8-12 developers), the wizard's own screens and the first campaign plan are NOT MEASURED, with reasons |
| `npm run accept:release` | performs a clean install, an upgrade over an existing home, and a backup → restore | the upgrade row needs a REAL previous release (`--previous-release <tgz>`, a `tests/fixtures/release-acceptance/*.tgz`, or the registry); without one it exits 3 rather than claiming an upgrade it never installed |
| `npm run restore:db -- --help` | restores the runtime databases from a backup archive, refusing a tampered one and refusing while a database still has users | `--project-root` redirects project data when restoring onto another machine |
| `node scripts/eval/learning-eval.mjs --ablation-only` | trains three arms on throwaway databases and measures repeat-error reduction, harmful recall and cost per accepted result | the answer-quality arm needs a live provider; it reports NOT MEASURED instead of spending credit. It exits **1** today: harmful recall is 0.40 against a pre-registered budget of 0.34 — a real open finding about retrieval precision, not a broken harness |

Two rules that hold for all of them: a pre-registered budget is never moved to
make a run green, and a step that did not run is never folded into a pass.

## 7b. Live verify (real services, started by hand)

The unit suite never reaches huggingface.co or a provider's API. The **Live
verify** workflow (`.github/workflows/live-verify.yml`) does, on a
GitHub-hosted runner. Run it from **Actions → Live verify → Run workflow**. It
never runs on push or pull_request, so it gates nothing, and a fork's code
never sees the secret. Each job writes its table to the run's summary page.

| Command (job) | What it actually does | Reads |
|---|---|---|
| `node scripts/ci/live-verify-weights.mjs` (`local-weights`) | downloads the smallest catalog model's weights from the real Hugging Face hub through the runner's own fetch, into a throwaway install root and a venv holding only `huggingface_hub`; checks the `models.lock.json` pin (40-hex commit, origin `download`), the readiness check at that pin, and that once the pin is removed, adoption re-pins the same commit from disk (origin `disk`) under `HF_HUB_OFFLINE=1`, with a guard that records every network or process attempt (there must be none) | no secrets |
| `node scripts/ci/live-verify-providers.mjs` (`providers`) | OpenCode only: a short completion, a streamed completion and a tool-call round trip through the project's `OpencodeProvider`, on the cheapest OpenCode model in the project's catalog, at most 1024 output tokens per call. The key is redacted from everything it prints | secret `OPENCODE_API_KEY`; optional variables `OPENCODE_BASE_URL`, `OPENCODE_DEFAULT_MODEL` |

Set the secret under Settings → Secrets and variables → Actions. No other
provider key is read, and the other providers are out of scope for this
workflow.

Each row reads **PASS** (it ran against the real service and passed, for
this run only), **FAIL** with the reason (exit 1, the job is red), or
**NOT RUN**. NOT RUN proves nothing and is never a pass. In `providers` it
means `OPENCODE_API_KEY` is not configured: the job stays green, but it raises
the warning `NOT RUN: OPENCODE_API_KEY is not configured` and the summary says
NOT RUN, never "passed". That exit 0 is the one deliberate difference from the
exit codes above, so that a repository without the secret shows no red job. In
`local-weights`, NOT RUN rows follow a failed check, and the job is red.

## 8. Universality rule

Nothing in `src/` may carry a game's own names, scene names or defaults. The
game-facing contracts live in Strada.Core (`Strada.Core.Play.IPlaythroughDriver`,
`ISessionCatalog`, `GameBootstrapper`), the tools in Strada.MCP. The game being
built (any Unity project) is configured through its own GDD and project, never
through Strada.Brain.

The repository is public and the games built with it are not, so the rule
covers every published file: tests, fixtures, comments and docs as well as
code. `src/universality.test.ts` checks every publishable file against the
product names and confidential design documents that a checkout lists in the
gitignored `tests/fixtures/local/*.txt`. On a checkout without those lists the
check is skipped, and the skip reason names the missing file.
