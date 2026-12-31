#!/usr/bin/env python3
"""shard.py <index> <count>: the tests of one part of the workspace's crates; run from rust/.

Every crate is in exactly one part. Parts are evened out by the number of test programs, which is
what building them costs. A test program that fails is run once more alone: some measure real time
and fail beside others on a small machine. The part fails if any fails twice, or if nothing ran,
or at once when nothing is said for SILENCE seconds: a test program hangs. When a signal ends cargo
itself, the part is run once more from the start, and says so.
"""

import json
import os
import re
import subprocess
import sys
import tempfile
import time

SILENCE = 20 * 60

index, count = int(sys.argv[1]), int(sys.argv[2])
meta = json.loads(
    subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout
)
weight = {p["name"]: 1 + sum("test" in t["kind"] for t in p["targets"]) for p in meta["packages"]}
parts = [[] for _ in range(count)]
for name in sorted(weight, key=lambda n: (-weight[n], n)):
    min(parts, key=lambda part: sum(weight[n] for n in part)).append(name)
crates = [arg for name in sorted(parts[index]) for arg in ("-p", name)]
print("part", index, "of", count, ":", *sorted(parts[index]), flush=True)


def hangs():
    """Names what still runs and ends the part; a process that cannot end would hold a normal exit."""
    subprocess.run(["ps", "-Ao", "pid,ppid,stat,etime,command"])
    print(f"error: HANGS, nothing said for {SILENCE} s; the programs that run are listed above", flush=True)
    os._exit(1)


def cargo_test(args):
    """Runs cargo test, passes its output on, and returns it with the exit code."""
    # Into a file, not a pipe: a Node child that a test kills leaves a shared pipe unable to block,
    # and then a full one ends the test program, and cargo with it, in the middle of a line.
    said = []
    with tempfile.TemporaryFile() as out:
        run = subprocess.Popen(["cargo", "test", *args], stdout=out, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        rest, at, heard, ended = b"", 0, time.monotonic(), False
        while True:
            new = os.pread(out.fileno(), 1 << 20, at)
            at += len(new)
            *whole, rest = (rest + new).split(b"\n")
            if new:
                heard = time.monotonic()
            elif ended:
                whole = [rest] if rest else []
            elif run.poll() is not None:
                ended = True
            elif time.monotonic() - heard > SILENCE:
                hangs()
            else:
                time.sleep(0.5)
            for line in whole:
                text = line.decode("utf-8", "replace") + "\n"
                said.append(text)
                if not re.match(r"test .* \.\.\. (ok|ignored.*)$", text):
                    sys.stdout.write(text if len(text) <= 2000 else text[:2000] + "\n")
            sys.stdout.flush()
            if ended and not new:
                break
    return run.returncode, "".join(said)


def passed(said):
    return sum(int(n) for n in re.findall(r"^test result: \w+\. (\d+) passed", said, re.M))


def whole_part():
    code, said = cargo_test([*crates, "--no-fail-fast"])
    again = sorted(set(re.findall(r"to rerun pass `([^`]+)`", said)))
    if code != 0 and not again:
        print(f"cargo ended with {code} (below zero: a signal) and named no test program", flush=True)
    return code, said, again


code, said, again = whole_part()
if code < 0 and not again:
    # Something ended cargo itself: what came after was not measured. Once more, and only once.
    print("CARGO WAS KILLED, the whole part runs again", flush=True)
    code, said, again = whole_part()
total = passed(said)
twice = []
if code != 0 and not again:
    twice.append("the build, or a program that named no target")
for target in again:
    code, _ = cargo_test(target.split())
    print("FAILED TWICE:" if code else "FAILED BESIDE OTHERS, PASSED ALONE:", target, flush=True)
    if code:
        twice.append(target)
print(f"{total} tests passed at first, {len(again)} programs run again, {len(twice)} failed for good")
sys.exit(1 if twice or total == 0 else 0)
