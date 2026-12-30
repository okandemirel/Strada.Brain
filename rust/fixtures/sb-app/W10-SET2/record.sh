#!/bin/sh
# record.mjs forbids listening, which these cases do (a taken port, the web wizard on
# 127.0.0.1), so the recorder is run here: providers are answered in the recorded process
# (preload.mjs) and nothing leaves the machine. Run from the repository with Node 26.15.0:
#   sh rust/fixtures/sb-app/W10-SET2/record.sh <script.ts> <fixture.json>
# SB_CASES=./heldout-cases.ts records that file's cases.
set -eu
here=$(mktemp -d)
trap 'rm -rf "$here"' EXIT
env -i PATH="$PATH" HOME="$here" TZ=UTC LANG=en_US.UTF-8 SB_REPLAY_OUT="$(realpath "$2")" \
  ${SB_SEED+SB_SEED="$SB_SEED"} ${SB_CASES+SB_CASES="$SB_CASES"} node --import tsx "$1"
# Invented keys are written so that the key-literal check passes.
node --import tsx rust/crates/sb-replay/node/escape-keys.ts "$2"
