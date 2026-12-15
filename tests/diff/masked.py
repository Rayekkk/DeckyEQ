# SPDX-License-Identifier: GPL-3.0-or-later
# Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
# Copyright (c) 2026 Rayek

"""diff.py's file comparison again, for files longer than diff.py shows (4096 bytes): the settings once a preset is
saved or imported hold its random id, so diff.py sees a different SHA-256. Here every file of both sandboxes is
compared with the case's `ignore` patterns applied to the whole text.

    python3.14 tests/diff/masked.py <case.json> --diff <DeckyReloaded>/tests/compat/diff.py --python <dir> --rust <bin>

Prints IDENTICAL or each differing file and exits 0 or 1. Answers, events and programs are diff.py's to compare.
"""

import argparse
import difflib
import importlib.util
import json
import re
import shutil
import sys
import tempfile
from pathlib import Path


def load(path):
    spec = importlib.util.spec_from_file_location("diff", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def files(root, patterns):
    out = {}
    for path in sorted(root.rglob("*")):
        rel = str(path.relative_to(root))
        if (rel.split("/")[0] in ("plugin", "bin", "programs.log") or "/homebrew/logs/" in f"/{rel}"
                or path.name == ".drl-backend.lock"):
            continue
        if path.is_file() and not path.is_symlink():
            text = path.read_bytes().decode(errors="replace")
            for p in patterns:
                text, rel = p.sub("<ignored>", text), p.sub("<ignored>", rel)
            out[rel] = (oct(path.stat().st_mode & 0o7777), text)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("case", type=Path)
    ap.add_argument("--diff", type=Path, required=True)
    ap.add_argument("--python", type=Path, required=True)
    ap.add_argument("--rust", type=Path, required=True)
    args = ap.parse_args()
    diff = load(args.diff)
    case = json.loads(args.case.read_text())
    base = args.case.resolve().parent
    patterns = [re.compile(p) for p in case.get("ignore", [])]
    sides = {}
    with tempfile.TemporaryDirectory() as keep:
        for side, target in (("python", args.python), ("rust", args.rust)):
            diff.run_side(case, base, side, target.resolve(), 120)
            copy = Path(keep) / side
            shutil.copytree(diff.SANDBOX, copy, symlinks=True)
            sides[side] = files(copy, patterns)
    shutil.rmtree(diff.SANDBOX, ignore_errors=True)
    py, rs = sides["python"], sides["rust"]
    different = [p for p in sorted(set(py) | set(rs)) if py.get(p) != rs.get(p)]
    for path in different:
        a, b = py.get(path, ("", "")), rs.get(path, ("", ""))
        print(f"file {path}: python {a[0]}, rust {b[0]}", file=sys.stderr)
        for line in difflib.unified_diff(a[1].splitlines(), b[1].splitlines(), "python", "rust", lineterm="", n=1):
            print("  " + line[:200], file=sys.stderr)
    print("IDENTICAL" if not different else f"DIFFERENT: {len(different)}", file=sys.stderr)
    return 1 if different else 0


if __name__ == "__main__":
    sys.exit(main())
