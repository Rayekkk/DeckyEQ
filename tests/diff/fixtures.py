# SPDX-License-Identifier: GPL-3.0-or-later
# Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
# Copyright (c) 2026 Rayek

"""Writes the cases of tests/diff (see README.md) into tests/diff/build/: each case's JSON and its home folder.

    python3.14 tests/diff/fixtures.py

Each home holds the fake PipeWire session (fakebin/, see fakeworld.py) and its starting state, the settings a case
starts from, and eqplugin/: the Rust side's plugin folder (package.json and a stand-in bin/deckyeq_dsp.so; diff.py
gives the Rust side only its program).
"""

import json
import os
import shutil
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
BUILD = HERE / "build"
SANDBOX = Path(tempfile.gettempdir()) / f"drl-diff-{os.getuid()}"
HOME = SANDBOX / "home"
NAME = "DeckyEQ"
SPEAKERS = "alsa_output.pci-0000_c2_00.6.analog-stereo"
HEADSET = "bluez_output.AA_BB_CC_DD_EE_FF.1"
FLAT = [31.5, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]


def write(path, data, mode=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data if isinstance(data, bytes) else data.encode())
    if mode is not None:
        path.chmod(mode)


def world(**options):
    return {"default": SPEAKERS, "next_id": 100, "filters": [],
            "sinks": [{"id": 51, "index": 51, "name": SPEAKERS, "description": "Speakers", "mute": False,
                       "port": "analog-output-speaker", "volume": [42000, 42000]},
                      {"id": 61, "index": 61, "name": HEADSET, "description": "WH-1000XM4", "mute": False,
                       "port": "headphone-output", "volume": [30000, 30000]}], **options}


def eq(**changes):
    value = {"bands": [{"type": "peaking", "frequency": float(f), "gain": 0.0, "q": 1.4} for f in FLAT],
             "bass": 0.0, "treble": 0.0, "preamp": 0.0, "auto_headroom": True, "width": 1.0, "limiter": True}
    value.update(changes)
    return value


def settings(**changes):
    value = {"version": 2, "enabled": False, "target": "", "speakers_only": True, "boost": 0.0, "selected": "flat",
             "working": eq(), "presets": []}
    value.update(changes)
    return value


def home(name, world_state, files=()):
    """The case's home folder: the fake session, the plugin folder of the Rust side and the given files."""
    root = BUILD / name / "home"
    shutil.rmtree(BUILD / name, ignore_errors=True)
    fakebin = root / "fakebin"
    write(fakebin / "fakeworld.py", (HERE / "fakeworld.py").read_bytes(), 0o755)
    for tool in ("pactl", "pw-dump", "pw-cli", "pipewire"):
        (fakebin / tool).symlink_to("fakeworld.py")
    write(fakebin / "world.json", json.dumps(world_state, indent=1))
    package = json.loads((REPO / "package.json").read_text())
    write(root / "eqplugin" / "package.json", json.dumps({"name": "deckyeq", "version": package["version"]}))
    write(root / "eqplugin" / "bin" / "deckyeq_dsp.so", b"stand-in")
    for path, data, mode in files:
        write(root / path, data, mode)
    return f"{name}/home"


def case(name, home_name, steps, **extra):
    body = {"name": NAME, "home": home_name,
            "env": {"DECKY_PLUGIN_DIR": str(HOME / "eqplugin"), "DECKY_PLUGIN_VERSION": "2.0.0",
                    "PATH": f"{HOME}/fakebin:{SANDBOX}/bin:/usr/bin:/bin"},
            # preset ids and the filter's owner are random (a SHA-256 is longer), a damaged file's copy is named
            # after the time, Python names the stack it used when a preset file nests too deep
            "steps": steps, "ignore": [r"\b[0-9a-f]{32}\b", r"(?<=\.corrupt-)\d{8}T\d{6}Z-[0-9a-f]{6}",
                                       r"(?<=Stack overflow \(used )\d+(?= kB\))",
                                       # Legion Go 2's description, in every state
                                       r"(?<=sets Volume boost to 9 dB)(, except in a game's own sound)?"], **extra}
    (BUILD / f"{name}.json").write_text(json.dumps(body, indent=1, ensure_ascii=False))


def call(name, *args):
    return {"call": name, "args": list(args)}


class Revision:
    """perform() with the revision every change before it left."""

    def __init__(self):
        self.value = 0

    def __call__(self, action, payload, changes=True):
        step = call("perform", action, payload, self.value)
        self.value += bool(changes)
        return step

    def stale(self, action, payload):
        return call("perform", action, payload, self.value - 1)

    def game(self, appid, name, switches):
        """set_game; a switch to or from a game's own sound is a change too."""
        self.value += switches
        return call("set_game", appid, name)


SETTLE = {"sleep": 1.5}  # the start (scan, filter) and the event monitor's first wait


def refusals():
    return [
        call("get_status", 1),
        call("perform"),
        call("perform", "edit", {}),
        call("perform", "edit", {}, 0, 1),
        call("set_game"),
        call("set_game", "1", "x", "y"),
        call("updates_download"),
        call("updates_check", True),
        call("perform", ["edit"], {}, 0),
        call("perform", {"a": 1}, {}, 0),
        call("perform", None, {}, 0),
        call("perform", "nope", {}, 0),
        call("perform", "reset", [], 0),
        call("perform", "reset", "x", 0),
        call("perform", "reset", {}, "0"),
        call("perform", "reset", {}, 0.0),
        call("perform", "reset", {}, True),
        call("perform", "reset", {}, 99),
        call("perform", "reset", {}, -1),
        call("perform", "reset", {"scope": "1145360"}, 0),
        call("perform", "edit", {"eq": None}, 0),
        call("perform", "edit", {"eq": eq(bass=10)}, 0),
        call("perform", "edit", {"eq": eq(bass="1")}, 0),
        call("perform", "edit", {"eq": eq(extra=1)}, 0),
        call("perform", "edit", {"eq": eq(), "boost": 13}, 0),
        call("perform", "edit", {"eq": eq(), "boost": True}, 0),
        call("perform", "enable", {}, 0),
        call("perform", "enable", {"enabled": 1}, 0),
        call("perform", "output", {"target": SPEAKERS}, 0),
        call("perform", "select", {"id": "missing"}, 0),
        call("perform", "select", {}, 0),
        call("perform", "save", {}, 0),
        call("perform", "rename", {"name": "x"}, 0),
        call("perform", "rename", {"name": "x", "id": "more-bass"}, 0),
        call("perform", "delete", {}, 0),
        call("perform", "revert", {"id": "nope"}, 0),
        call("perform", "save_as", {"name": ""}, 0),
        call("perform", "save_as", {"name": " \u200b "}, 0),
        call("perform", "save_as", {"name": "x" * 65}, 0),
        call("perform", "save_as", {"name": 5}, 0),
        call("perform", "own_sound", {"enabled": True, "appid": "1"}, 0),
        call("perform", "own_sound", {"enabled": "yes"}, 0),
        call("perform", "forget_game", {"appid": "1"}, 0),
        call("perform", "import", {"path": "/etc/passwd"}, 0),
        call("perform", "import", {"path": "missing.json"}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents/missing.json"}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents"}, 0),
        call("perform", "import", {"path": f"{HOME}/../outside.json"}, 0),
        call("perform", "import", {"path": 5}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents/a\0b.json"}, 0),  # resolve() raises ValueError
        call("perform", "export", {"directory": f"{HOME}/Documents\0"}, 0),
        call("perform", "import", {}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents/bad/trailing.json"}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents/bad/nan.json"}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents/bad/duplicate.json"}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents/bad/other.json"}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents/bad/empty.json"}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents/bad/text.txt"}, 0),
        call("perform", "import", {"path": f"{HOME}/Documents/bad/unicode.json"}, 0),
        *(call("perform", "import", {"path": f"{HOME}/Documents/bad/json{i}.json"}, 0) for i in range(len(JSON_ERRORS))),
        call("perform", "export", {"all": 1}, 0),
        call("perform", "export", {"directory": "/etc"}, 0),
        call("perform", "export", {"directory": 5}, 0),
        call("set_game", "12x", "Bad"),
        call("set_game", 5, None),
        call("set_game", None, None),
        call("set_game", "", ""),  # 1.2.0 took the 5
    ]


BAD_IMPORTS = [
    ("bad/trailing.json", '{"format": "deckyeq-preset", "version": 2,}'),
    ("bad/nan.json", '{"format": "deckyeq-preset", "version": 2, "preset": {"name": "x", "eq": {"bass": NaN}}}'),
    ("bad/duplicate.json", '{"format": "deckyeq-preset", "format": "deckyeq-preset"}'),
    ("bad/other.json", '{"format": "something-else", "version": 2}'),
    ("bad/empty.json", ""),
    ("bad/text.txt", "hello"),
    ("bad/unicode.json", '﻿{"a": "\\ud800"} x'),
]
# Python's json error messages and positions (in characters), each a refusal the panel shows
JSON_ERRORS = ['{"a" 1}', '{"a": 1 "b": 2}', '[1 2]', '{1: 2}', '"abc', '"\\x"', '"\\u12G4"', '"a\tb"', '[1,]',
               '{"a": [}', 'tru', '-', '1.5e', '[', '{"é": 1, "ü": }', '  \n {"a":1}  x', '{"a": -Infinity}',
               '{"a": 1e999}', '[' * 3000, '{"a": "\\ud83d\\ude00", "format": 5}', '﻿﻿{}', '{"a":1,}',
               '"\\', '{"a', '{"a":', '[-]', '{"a": 01}', '"\x7f\x00"', '[1.]', '{"a": .5}', '[' * 989 + ']' * 989,
               '[' * 50000 + ']' * 50000, '[' * 60000, '{"a":' * 60000,
               '{"format": "deckyeq-bank", "version": 2, "presets": [{"name": "x", "eq": {}}]}']
BAD_IMPORTS += [(f"bad/json{i}.json", text) for i, text in enumerate(JSON_ERRORS)]


def main_case():
    r = Revision()
    files = [(f"Documents/{path}", text, 0o644) for path, text in BAD_IMPORTS]
    files.append(("Documents/warm.json", json.dumps(
        {"format": "deckyeq-preset", "version": 2, "preset": {"name": "Warm import", "eq": eq(bass=3)}}), 0o644))
    steps = [
        SETTLE,
        call("get_status"),
        *refusals(),
        r("enable", {"enabled": True}),  # starts the filter in front of the speakers
        call("get_status"),
        r("edit", {"eq": eq(bass=9.0)}),  # level down first
        r("edit", {"eq": eq(bass=9.0, treble=-4.5), "boost": 3}),
        r("edit", {"eq": eq()}),  # level up last
        r.stale("edit", {"eq": eq(bass=1)}),
        r("select", {"id": "legion-go-2"}),  # brings a volume boost
        r("edit", {"eq": eq(bass=1), "boost": 9}),  # the user's own from here on: 1.2.0 never gives the old one back
        r("select", {"id": "go-s-original"}),
        r("revert", {}, changes=False),  # nothing to revert
        r("reset", {}),
        r("save_as", {"name": "Warm"}),
        r("edit", {"eq": eq(preamp=-3.5)}),
        r("save", {}),
        r("rename", {"name": "Flat"}, changes=False),  # a built-in's name
        r("rename", {"name": "Warm 🎧"}),
        call("perform", "delete", {"id": "flat"}, r.value),
        r("export", {}, changes=False),
        r("export", {"all": True}, changes=False),
        r("export", {"directory": "Documents/out"}, changes=False),
        r("export", {"directory": f"{HOME}/Documents/out"}, changes=False),
        r("rename", {"name": "Głośniki"}),
        r("export", {}, changes=False),  # 1.2.0 names the file G-o-niki.json
        r("delete", {}),
        r.game("1145360", "Hades", False),
        r("own_sound", {"enabled": True, "appid": "1145360"}),
        r("edit", {"eq": eq(treble=2)}),
        r.game("", "", True),
        r("edit", {"eq": eq(bass=2)}),
        r.game("1145360", "Hades II\u0007", True),
        r("forget_game", {"appid": "1145360"}),  # in the game; 1.2.0 did the same for own_sound off
        r.game("1145360", "Hades", False),
        r("own_sound", {"enabled": True, "appid": "1145360"}),
        r.game("", "", True),
        r("forget_game", {"appid": "1145360"}),
        r("output", {"target": HEADSET, "speakers_only": True}),  # not a speaker: EQ stops at once, muted
        call("get_status"),
        r("output", {"target": HEADSET, "speakers_only": False}),  # starts in front of the headset
        r("output", {"target": SPEAKERS, "speakers_only": True}),
        r("refresh", {}, changes=False),
        r("import", {"path": f"{HOME}/Documents/warm.json"}),
        r("enable", {"enabled": False}),
        r("enable", {"enabled": True}),
        {"sleep": 0.5},
        {"lifecycle": "unload"},
    ]
    case("main", home("main", world(), files), steps)


def import_case():
    """A bank with two presets imported into a library with one; the library is full after one more."""
    bank = {"format": "deckyeq-bank", "version": 2,
            "presets": [{"name": "Flat", "eq": eq(bass=-1.5)}, {"name": "Night", "eq": eq(treble=-6, preamp=-2)}]}
    full = settings(presets=[{"id": f"{i:032x}", "name": f"P{i}", "eq": eq()} for i in range(1, 64)])
    files = [("Documents/bank.json", json.dumps(bank), 0o644)]
    steps = [SETTLE, call("perform", "import", {"path": f"{HOME}/Documents/bank.json"}, 0), {"sleep": 1.2}]
    case("import", home("import", world(), files), steps)
    files.append(("homebrew/settings/DeckyEQ/settings.json", json.dumps(full, indent=2), 0o600))
    steps = [SETTLE, call("perform", "import", {"path": f"{HOME}/Documents/bank.json"}, 0),
             call("perform", "save_as", {"name": "P1"}, 0), call("perform", "save_as", {"name": "Last"}, 1)]
    case("full", home("full", world(), files), steps)


def startup_case():
    """EQ left on, Steam's output set to DeckyEQ with its own volume at half: one volume, handed back on unload."""
    data = settings(enabled=True, target=SPEAKERS, boost=2.0, working=eq(bass=4.0, width=1.3))
    files = [("homebrew/settings/DeckyEQ/settings.json", json.dumps(data, indent=2), 0o600)]
    steps = [SETTLE, call("get_status"), call("perform", "edit", {"eq": eq(bass=-2.0)}, 0), {"sleep": 0.3},
             {"lifecycle": "unload"}, {"lifecycle": "uninstall"}]
    case("startup", home("startup", world(steal_default=True, own_volume=[32768, 32768]), files), steps)


def legacy_case():
    """A DeckyEQ 1.0 restore journal (one output back, one absent) and damaged settings with a good copy."""
    journal = {"version": 2, "previous": SPEAKERS,
               "pending": [{"target": "alsa_output.gone", "port": "", "force": True,
                            "level": {"values": [50000, 50000], "mute": False}}],
               "volume": {"target": SPEAKERS, "port": "analog-output-speaker",
                          "original": {"values": [20000, 20000], "mute": False},
                          "last": {"values": [21000, 21000], "mute": False}},
               "volume_committed": False}
    good = settings(target=HEADSET, speakers_only=False, working=eq(treble=3.0))
    files = [("homebrew/data/DeckyEQ/routing.json", json.dumps(journal), 0o600),
             ("homebrew/settings/DeckyEQ/settings.json", "{broken", 0o600),
             ("homebrew/settings/DeckyEQ/settings.json.last-good", json.dumps(good, indent=2), 0o600)]
    w = world()
    w["sinks"][0]["volume"] = [65536, 65536]
    steps = [SETTLE, call("get_status"), call("perform", "enable", {"enabled": True}, 0), {"sleep": 0.3},
             {"lifecycle": "unload"}]
    case("legacy", home("legacy", w, files), steps)


def broken_case():
    """An unreadable journal, settings from the future, and a filter PipeWire cannot start."""
    files = [("homebrew/data/DeckyEQ/routing.json", '{"version": 9}', 0o600),
             ("homebrew/settings/DeckyEQ/settings.json", json.dumps({"version": 3}), 0o600)]
    steps = [SETTLE, call("get_status"), call("perform", "reset", {}, 0), {"lifecycle": "unload"}]
    case("broken", home("broken", world(), files), steps)
    data = settings(enabled=True, target=SPEAKERS)
    files = [("homebrew/settings/DeckyEQ/settings.json", json.dumps(data, indent=2), 0o600)]
    steps = [SETTLE, call("get_status"), call("perform", "refresh", {}, 0), call("get_status"),
             {"lifecycle": "unload"}]
    case("crash", home("crash", world(crash=True), files), steps)
    w = world()
    w["sinks"] = [w["sinks"][1]]
    steps = [SETTLE, call("get_status"), call("perform", "enable", {"enabled": True}, 0),
             call("perform", "output", {"target": HEADSET, "speakers_only": False}, 0),
             call("perform", "enable", {"enabled": True}, 1), {"sleep": 0.3}, {"lifecycle": "unload"}]
    case("no-speakers", home("no-speakers", w), steps)


def byhand_case():
    """Settings edited by hand, still whole: another order and layout, whole numbers as 3 and 3.0, spaces around a
    name, keys no version writes. Each kind of change is made once; whatever it does not touch stays."""
    warm, night = "a" * 32, "b" * 32
    bands = [{"q": 1.4, "gain": 3, "frequency": f, "type": "peaking"} for f in FLAT]
    data = {"presets": [{"eq": eq(bands=bands, bass=4), "name": "Warm", "id": warm, "note": "mine"},
                        {"id": night, "name": " Night ", "eq": eq(treble=-6, width=1)}],
            "games": {"730": {"working": eq(bass=2, preamp=-3), "selected": warm, "name": "Counter-Strike 2",
                              "later": [1]}},
            "working": eq(bass=0.00001), "selected": "flat", "boost": 3, "speakers_only": True, "target": SPEAKERS,
            "enabled": True, "version": 2, "theme": {"dark": 1.0}}
    r = Revision()
    steps = [
        SETTLE, call("get_status"),
        r("edit", {"eq": eq(treble=1.5)}),
        r("select", {"id": night}),
        r("rename", {"id": warm, "name": "Warmer"}),
        r.game("730", "Counter-Strike 2", True),
        r("edit", {"eq": eq(bass=-1)}),
        r.game("", "", True),
        r("output", {"target": SPEAKERS, "speakers_only": False}),
        r("delete", {"id": night}),
        {"lifecycle": "unload"},
    ]
    files = [("homebrew/settings/DeckyEQ/settings.json", json.dumps(data), 0o600)]
    case("byhand", home("byhand", world(), files), steps)


def releases_case():
    """The settings 1.0 and 1.2 left (a library, sounds of games, a game's sound playing), one change to each."""
    for version in ("1.0", "1.2"):
        data = (REPO / "tests" / "fixtures" / f"settings-{version}.json").read_bytes()
        files = [("homebrew/settings/DeckyEQ/settings.json", data, 0o600)]
        steps = [SETTLE, call("get_status"), call("perform", "enable", {"enabled": False}, 0), {"lifecycle": "unload"}]
        case(f"settings-{version}", home(f"settings-{version}", world(), files), steps)


def main():
    shutil.rmtree(BUILD, ignore_errors=True)
    BUILD.mkdir()
    main_case()
    import_case()
    startup_case()
    legacy_case()
    broken_case()
    byhand_case()
    releases_case()
    print(f"cases written to {BUILD}")


if __name__ == "__main__":
    main()
