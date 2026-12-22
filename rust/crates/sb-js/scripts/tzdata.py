#!/usr/bin/env python3
"""Writes src/date/tzdata.rs from ICU's zoneinfo64.txt.

From `crates/js-compat/scripts/tzdata.py` of rust-anything (MIT, `../src/jsre/LICENSE-MIT`).

The port follows the local time zone the way V8 does, through ICU, so it carries ICU's zone data:
tzdata/icunew/2026e/44/zoneinfo64.txt of https://github.com/unicode-org/icu-data, the tz release
of the oracle's Node (`process.versions.tz`).

    python3 -I scripts/tzdata.py zoneinfo64.txt > src/date/tzdata.rs
"""

import re
import sys


def parse(text):
    version = re.search(r'^ TZVersion \{ "([^"]+)" \}', text, re.M).group(1)
    icu = re.search(r"^// ICU version:\s*(\S+)", text, re.M).group(1)
    zones_at, names_at, rules_at = (
        text.index(" Zones:array {"),
        text.index(" Names {"),
        text.index(" Rules {"),
    )
    regions_at = text.index(" Regions:array {")

    entries = []
    pos = text.index("\n", zones_at) + 1
    entry = re.compile(
        r'  /\* (?P<name>[^ ]+) \*/ (?::int \{ (?P<link>\d+) \}|:table \{\n(?P<body>.*?)\n  \}) //Z#(?P<n>\d+)\n',
        re.S,
    )
    while True:
        m = entry.match(text, pos)
        if not m:
            break
        assert int(m.group("n")) == len(entries), m.group("n")
        if m.group("link") is not None:
            entries.append((m.group("name"), int(m.group("link"))))
        else:
            entries.append((m.group("name"), table(m.group("body"))))
        pos = m.end()
    assert text[pos:].lstrip().startswith("}"), text[pos : pos + 80]
    assert pos < names_at

    names = re.findall(r'"([^"]*)"', text[names_at:rules_at])
    assert names == [n for n, _ in entries], "Names and Zones disagree"
    assert names == sorted(names), "Names are not in code unit order"
    assert all(n.isascii() for n in names)

    rules = {}
    for name, body in re.findall(r"  (\w+):intvector \{\s*([^}]*)\}", text[rules_at:regions_at]):
        values = [int(v) for v in body.replace("\n", " ").split(",")]
        assert len(values) == 11, name
        rules[name] = values
    return version, icu, entries, names, rules


def table(body):
    fields = {}
    for key, kind, value in re.findall(r"    (\w+)(?::(\w+))? \{ (.*?) \}", body):
        fields[key] = (kind, value)
    known = {"transPre32", "trans", "transPost32", "typeOffsets", "typeMap", "finalRule", "finalRaw", "finalYear", "links"}
    assert set(fields) <= known, set(fields) - known

    def ints(key):
        if key not in fields:
            return []
        return [int(v) for v in fields[key][1].split(",")]

    def wide(pairs):
        assert len(pairs) % 2 == 0
        return [(hi << 32) | (lo & 0xFFFFFFFF) for hi, lo in zip(pairs[0::2], pairs[1::2])]

    trans = wide(ints("transPre32")) + ints("trans") + wide(ints("transPost32"))
    assert trans == sorted(trans)
    offsets = ints("typeOffsets")
    assert len(offsets) >= 2 and len(offsets) % 2 == 0
    types = bytes.fromhex(fields["typeMap"][1].strip('"')) if "typeMap" in fields else b""
    assert len(types) == len(trans)
    assert all(t < len(offsets) // 2 for t in types)
    final = None
    if "finalRule" in fields:
        final = (
            fields["finalRule"][1].strip('"'),
            int(fields["finalRaw"][1]),
            int(fields["finalYear"][1]),
        )
    return trans, types, offsets, final


def rust(version, icu, entries, names, rules):
    holders = [i for i, (_, e) in enumerate(entries) if not isinstance(e, int)]
    slot = {i: n for n, i in enumerate(holders)}
    rule_names = sorted(rules)
    out = []
    w = out.append
    w("//! ICU's time zone data, written by `scripts/tzdata.py`: do not edit.")
    w("//!")
    w(f"//! From `zoneinfo64.txt` of ICU {icu}, tz {version}: tzdata/icunew/{version}/44 of")
    w("//! <https://github.com/unicode-org/icu-data>, the data of Node 24.22.3's ICU. Times are")
    w("//! seconds since the epoch, offsets seconds east of UTC.")
    w("")
    w("use super::tz::{Final, ZoneData};")
    w("")
    w("/// Every zone ID ICU knows, in the order ICU searches them, and the `ZONES` entry it names.")
    w(f"pub(super) static NAMES: [(&str, u16); {len(names)}] = [")
    for name, e in entries:
        target = e if isinstance(e, int) else entries.index((name, e))
        assert not isinstance(entries[target][1], int), f"{name} links to a link"
        w(f'    ("{name}", {slot[target]}),')
    w("];")
    w("")
    w("/// ICU's final rules: start month, day, day of week, time, time mode, then the same for the")
    w("/// end, then the saving, as `SimpleTimeZone` takes them.")
    w(f"pub(super) static RULES: [[i32; 11]; {len(rule_names)}] = [")
    for name in rule_names:
        w(f"    {rules[name]}, // {name}")
    w("];")
    w("")
    w(f"pub(super) static ZONES: [ZoneData; {len(holders)}] = [")
    for i in holders:
        name, (trans, types, offsets, final) = entries[i]
        w(f"    // {name}")
        w("    ZoneData {")
        w(f"        trans: &{list(trans)},")
        w(f"        types: &{list(types)},")
        w(f"        offsets: &{offsets},")
        if final:
            w(
                f"        fin: Some(Final {{ rule: {rule_names.index(final[0])}, raw: {final[1]}, year: {final[2]} }}),"
            )
        else:
            w("        fin: None,")
        w("    },")
    w("];")
    return "\n".join(out) + "\n"


def main():
    args = sys.argv[1:]
    if len(args) != 1:
        sys.exit("usage: tzdata.py zoneinfo64.txt")
    with open(args[0], encoding="utf-8") as f:
        text = f.read()
    sys.stdout.write(rust(*parse(text)))


if __name__ == "__main__":
    main()
