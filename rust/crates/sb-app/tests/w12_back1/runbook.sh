#!/usr/bin/env bash
# W12-BACK1: the shell-install steps of RECORD-W10-BACK1.md, executed as written, in both
# directions, on a throw-away STRADA_HOME and project; then the two backups are restored (once
# by `npm run restore:db`, once by the native program) and compared with what was backed up.
#
#   STRADA_PROGRAM=<built strada> bash rust/crates/sb-app/tests/w12_back1/runbook.sh
#
# Run from a checkout with `dist/` built (`npm run build`) and `node` on PATH. Nothing leaves the
# machine: the model is a local server, and no STRADA_ variable of the caller is read.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../../.." && pwd)"
PROGRAM="${STRADA_PROGRAM:?the built native program}"
[[ -f "$REPO/dist/index.js" ]] || { echo "no dist/: npm run build" >&2; exit 2; }
NODE_DIR="$(dirname "$(command -v node)")"
T="$(cd "$(mktemp -d)" && pwd -P)"
I="$T/install"
SINK_PID=""

say() { printf '== %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; [[ ! -f "$T/daemon.log" ]] || tail -n 30 "$T/daemon.log" >&2; exit 1; }

cleanup() {
    [[ ! -d "$I" ]] || strada kill >/dev/null 2>&1 || true
    [[ -z "$SINK_PID" ]] || kill "$SINK_PID" 2>/dev/null || true
    [[ -n "${KEEP:-}" ]] && echo "kept $T" || rm -rf "$T"
}
trap cleanup EXIT

# --- the checkout: a copy, so that the native program can be put where an install keeps it ----
mkdir -p "$I/node_modules/.strada-native" "$T/home" "$T/user" "$T/project/Assets" "$T/project/ProjectSettings" "$T/backups"
printf 'm_EditorVersion: 6000.0.1f1\n' > "$T/project/ProjectSettings/ProjectVersion.txt"
cp -R "$REPO/package.json" "$REPO/bin" "$REPO/scripts" "$REPO/dist" "$I/"
mkdir -p "$I/rust/crates/sb-nodehost" && cp -R "$REPO/rust/crates/sb-nodehost/nodehost" "$I/rust/crates/sb-nodehost/"
for entry in "$REPO"/node_modules/* "$REPO"/node_modules/.bin; do
    ln -s "$entry" "$I/node_modules/$(basename "$entry")"
done
VERSION="$(node -p "require('$I/package.json').version")"
mkdir -p "$I/node_modules/.strada-native/$VERSION"
cp "$PROGRAM" "$I/node_modules/.strada-native/$VERSION/strada"

# --- the model ------------------------------------------------------------------------------
cat > "$T/sink.mjs" <<'JS'
import { createServer } from "node:http";
const message = { role: "assistant", content: "Recorded reply." };
createServer((request, response) => {
  request.resume();
  request.on("end", () => {
    const body = request.url.includes("chat")
      ? { id: "c1", object: "chat.completion", model: "invented-model",
          choices: [{ index: 0, message, finish_reason: "stop" }],
          usage: { prompt_tokens: 10, completion_tokens: 3, total_tokens: 13 }, message, done: true }
      : { models: [{ name: "invented-model" }], data: [{ id: "invented-model" }] };
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify(body));
  });
}).listen(0, "127.0.0.1", function () { console.log(this.address().port); });
JS
node "$T/sink.mjs" > "$T/sink.port" &
SINK_PID=$!
for _ in $(seq 600); do [[ -s "$T/sink.port" ]] && break; sleep 0.1; done
SINK="http://127.0.0.1:$(cat "$T/sink.port")"
free_port() { node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'; }
WEB_PORT="$(free_port)"

# --- the person's shell ---------------------------------------------------------------------
# Only these: the caller's own Strada variables and `.env` have no say.
SHELL_ENV=(
    "PATH=$T/fakes:$NODE_DIR:/usr/bin:/bin" "HOME=$T/user" "TMPDIR=$T" "STRADA_HOME=$T/home"
    "UNITY_PROJECT_PATH=$T/project" "PROVIDER_CHAIN=ollama" "OLLAMA_BASE_URL=$SINK"
    "OLLAMA_MODEL=invented-model" "EMBEDDING_PROVIDER=ollama" "RAG_ENABLED=false"
    "DASHBOARD_ENABLED=false" "DASHBOARD_PORT=$(free_port)" "WEB_CHANNEL_PORT=$WEB_PORT"
    "STRADA_VAULT_ENABLED=false" "STRADA_SOURCE_CHECKOUT=false" "LOG_LEVEL=info"
    "HTTP_PROXY=http://127.0.0.1:1" "HTTPS_PROXY=http://127.0.0.1:1" "NO_PROXY=127.0.0.1,localhost"
)
# No real external tool is ever started.
mkdir -p "$T/fakes"
for tool in claude codex gh dotnet; do printf '#!/bin/sh\nexit 1\n' > "$T/fakes/$tool"; done
printf '#!/bin/sh\nexit 128\n' > "$T/fakes/git"
chmod +x "$T/fakes"/*

shell() { (cd "$I" && env -i "${SHELL_ENV[@]}" "$@"); }
# `strada`: the package's command.
strada() { shell node "$I/bin/dist/index.js" "$@"; }

wait_up() {
    for _ in $(seq 1200); do
        node -e 'require("net").connect(+process.argv[1],"127.0.0.1").on("connect",()=>process.exit(0)).on("error",()=>process.exit(1))' "$WEB_PORT" && return 0
        kill -0 "$DAEMON" 2>/dev/null || fail "the daemon ended while starting"
        sleep 0.1
    done
    fail "the web port never answered"
}

# One message through the web channel; the answer is waited for.
one_message() {
    cat > "$I/message.mjs" <<'JS'
import WebSocket from "ws";
const [port, text] = process.argv.slice(2);
const socket = new WebSocket(`ws://127.0.0.1:${port}/ws`);
const limit = setTimeout(() => { console.error("no answer"); process.exit(1); }, 60_000);
socket.on("open", () => {
  socket.send(JSON.stringify({ type: "session_init" }));
  socket.send(JSON.stringify({ type: "message", text, clientMessageId: `m-${Date.now()}` }));
});
socket.on("message", (data) => {
  if (String(data).includes("Recorded reply.")) { clearTimeout(limit); socket.close(); }
});
JS
    shell node "$I/message.mjs" "$WEB_PORT" "$1" || fail "no answer to: $1"
}

# Every database of the memory root and of the Strada home: schema and rows.
dump() {
    cat > "$I/dump.mjs" <<'JS'
import Database from "better-sqlite3";
import { readFileSync } from "node:fs";
import path from "node:path";
const manifest = JSON.parse(readFileSync(process.argv[2], "utf8"));
for (const entry of manifest.databases) {
  const file = path.join(manifest.roots[entry.root], entry.relative);
  const db = new Database(file, { readonly: true });
  console.log(`== ${entry.root}/${entry.relative}`);
  for (const t of db.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY name").all()) {
    console.log(JSON.stringify(t));
    if (t.type === "table" && !/_fts/.test(t.name)) {
      for (const row of db.prepare(`SELECT * FROM "${t.name}"`).raw().all()) console.log(JSON.stringify(row));
    }
  }
  db.close();
}
JS
    shell node "$I/dump.mjs" "$1"
}

# Steps 3 and 4: start with the engine given ("" for the default) and check.
start_and_check() {
    local engine="$1" text="$2"
    : > "$T/daemon.log"
    if [[ -n "$engine" ]]; then
        (cd "$I" && exec env -i "${SHELL_ENV[@]}" "STRADA_ENGINE=$engine" node "$I/bin/dist/index.js" start) > "$T/daemon.log" 2>&1 &
    else
        (cd "$I" && exec env -i "${SHELL_ENV[@]}" node "$I/bin/dist/index.js" start) > "$T/daemon.log" 2>&1 &
    fi
    DAEMON=$!
    wait_up
    local status pid line
    status="$(strada status)"
    pid="$(printf '%s\n' "$status" | grep -oE 'PID:? *[0-9]+' | grep -oE '[0-9]+' | head -n 1 || true)"
    [[ -n "$pid" ]] || fail "status names no pid: $status"
    line="$(ps -o pid=,command= -p "$pid")"
    echo "   ps: ${line//$T/\$T}"
    if [[ "$engine" == rust ]]; then
        [[ "$line" == *"strada $I/dist/index.js start"* ]] || fail "not the Rust daemon"
    else
        [[ "$line" == *node*"index.js start"* ]] || fail "not the Node daemon"
    fi
    one_message "$text"
    if grep -F '[error]' "$T/daemon.log"; then fail "[error] lines in the log"; fi
}

# Steps 1 and 2.
stop_and_back_up() {
    strada kill >/dev/null || fail "strada kill"
    wait "$DAEMON" 2>/dev/null || true
    strada status > "$T/status.txt" || true
    if grep -qE 'PID:? *[0-9]+' "$T/status.txt"; then fail "something is left: $(cat "$T/status.txt")"; fi
    # Two backups within one second would have one name.
    sleep 1
    shell env "BACKUP_DIR=$T/backups" "UNITY_PROJECT_PATH=$T/project" bash scripts/backup.sh > "$T/backup.log" 2>&1 \
        || { cat "$T/backup.log" >&2; fail "backup.sh"; }
    ARCHIVE="$(ls -t "$T"/backups/backup_*.tar.gz | head -n 1)"
    rm -rf "$T/unpacked" && mkdir "$T/unpacked" && tar -xzf "$ARCHIVE" -C "$T/unpacked"
    dump "$(echo "$T"/unpacked/*/databases.manifest.json)" > "$T/$1.dump"
    cp "$(echo "$T"/unpacked/*/databases.manifest.json)" "$T/$1.manifest"
    echo "   backup $1: $(grep -c '^== ' "$T/$1.dump") databases"
}

say "a Node daemon with one message (the state the change starts from)"
start_and_check "" "the first message, written by node"

say "to Rust: kill, status, backup.sh"
stop_and_back_up node
NODE_ARCHIVE="$ARCHIVE"
say "to Rust: STRADA_ENGINE=rust strada start, ps, one message"
start_and_check rust "the second message, written by rust"

say "back to Node: kill, status, backup.sh"
stop_and_back_up rust
RUST_ARCHIVE="$ARCHIVE"
say "back to Node: strada start without the variable, ps, one message"
start_and_check "" "the third message, written by node again"
strada kill >/dev/null || fail "strada kill"
wait "$DAEMON" 2>/dev/null || true

# What was backed up is what is there after a restore; the daemon is stopped.
compare() {
    local name="$1" restored="$T/$1.restored"
    dump "$T/$name.manifest" > "$restored"
    diff "$T/$name.dump" "$restored" > "$T/$name.diff" || { head -c 3000 "$T/$name.diff" >&2; fail "restore of the $name backup differs"; }
    echo "   identical to what the $name backup held"
}

say "npm run restore:db -- --archive (the backup Node's state was in)"
shell npm run --silent restore:db -- --archive "$NODE_ARCHIVE" > "$T/restore.log" 2>&1 || { cat "$T/restore.log" >&2; fail restore:db; }
grep -q 'restored and integrity-checked' "$T/restore.log" || fail "restore:db said nothing of a restore"
compare node

say "the native program's __restore (the backup Rust's state was in)"
shell "$I/node_modules/.strada-native/$VERSION/strada" __restore --archive "$RUST_ARCHIVE" > "$T/restore.log" 2>&1 || { cat "$T/restore.log" >&2; fail __restore; }
grep -q 'restored and integrity-checked' "$T/restore.log" || fail "__restore said nothing of a restore"
compare rust

say "a start after the restore answers"
start_and_check rust "a message after the restore"
strada kill >/dev/null || fail "strada kill"
echo PASS
