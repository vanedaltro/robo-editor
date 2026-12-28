"""Reads what Solder wrote for KiCad with KiCad itself, and compares which pins are joined.

Usage: kicad.py FOLDER, with one folder for each schematic: its files and nets.json."""

import json
import pathlib
import re
import subprocess
import sys


def nets(text):
    """The pins on each net of a netlist, as REF.PIN."""
    part = text[text.index("(nets"):]
    out = set()
    for net in re.split(r"\(net\s", part)[1:]:
        nodes = re.findall(r'\(node\s+\(ref\s+"((?:[^"\\]|\\.)*)"\)\s+\(pin\s+"((?:[^"\\]|\\.)*)"\)', net)
        nodes = frozenset(f"{ref}.{pin}" for ref, pin in nodes if not ref.startswith("#"))
        if len(nodes) > 1:
            out.add(nodes)
    return out


bad = 0
for folder in sorted(p for p in pathlib.Path(sys.argv[1]).iterdir() if p.is_dir()):
    first = folder / f"{folder.name}.kicad_sch"
    for command in (["netlist", "-o", str(folder / "out.net")], ["pdf", "-o", str(folder / f"{folder.name}.pdf")]):
        run = subprocess.run(["kicad-cli", "sch", "export", *command, str(first)], capture_output=True, text=True)
        if run.returncode:
            bad += 1
            print(f"{folder.name}: KiCad cannot read it\n{run.stdout}{run.stderr}")
            break
    else:
        got = nets((folder / "out.net").read_text())
        want = {frozenset(n) for n in json.loads((folder / "nets.json").read_text())}
        print(f"{folder.name}: {len(want)} nets, {'the same' if got == want else 'DIFFERENT'}")
        if got != want:
            bad += 1
            for n in sorted(map(sorted, want - got)):
                print("  only in Solder:", *n)
            for n in sorted(map(sorted, got - want)):
                print("  only in KiCad: ", *n)
sys.exit(bad > 0)
