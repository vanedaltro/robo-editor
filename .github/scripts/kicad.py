"""Reads what Solder wrote for KiCad with KiCad itself, and compares which pins are joined.

Usage: kicad.py FOLDER, with one folder for each schematic: its files and nets.json. Or with
NAME.nets.json beside NAME.kicad_sch anywhere in it."""

import json
import pathlib
import re
import subprocess
import sys


def nets(text):
    """The pins on each net of a netlist, as REF.PIN."""
    # Solder leaves out the parts that are marked as not fitted.
    comps = re.split(r"\(comp\s", text[:text.index("(nets")])[1:]
    out_of_it = {re.search(r'\(ref\s+"((?:[^"\\]|\\.)*)"\)', c)[1] for c in comps if re.search(r'\(property\s+\(name\s+"dnp"\)', c)}
    part = text[text.index("(nets"):]
    out = set()
    for net in re.split(r"\(net\s", part)[1:]:
        nodes = re.findall(r'\(node\s+\(ref\s+"((?:[^"\\]|\\.)*)"\)\s+\(pin\s+"((?:[^"\\]|\\.)*)"\)', net)
        nodes = frozenset(f"{ref}.{pin}" for ref, pin in nodes if not ref.startswith("#") and ref not in out_of_it)
        if len(nodes) > 1:
            out.add(nodes)
    return out


bad = 0
root = pathlib.Path(sys.argv[1])
work = [(p / f"{p.name}.kicad_sch", p / "nets.json") for p in root.iterdir() if (p / "nets.json").exists()]
work += [(p.with_name(p.name.replace(".nets.json", ".kicad_sch")), p) for p in root.rglob("*.nets.json")]
print(len(work), "schematics")
bad += not work
for first, wanted in sorted(work):
    folder, name = first.parent, first.stem
    for command in (["netlist", "-o", str(folder / "out.net")], ["pdf", "-o", str(folder / f"{name}.pdf")]):
        run = subprocess.run(["kicad-cli", "sch", "export", *command, str(first)], capture_output=True, text=True)
        if run.returncode:
            bad += 1
            print(f"{name}: KiCad cannot read it\n{run.stdout}{run.stderr}")
            break
    else:
        got = nets((folder / "out.net").read_text())
        want = {frozenset(n) for n in json.loads(wanted.read_text())}
        print(f"{name}: {len(want)} nets, {'the same' if got == want else 'DIFFERENT'}")
        if got != want:
            bad += 1
            for n in sorted(map(sorted, want - got)):
                print("  only in Solder:", *n)
            for n in sorted(map(sorted, got - want)):
                print("  only in KiCad: ", *n)
sys.exit(bad > 0)
