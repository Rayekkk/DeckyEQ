#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
# Copyright (c) 2026 Rayek

"""A small PipeWire session for tests/diff: copied as pactl, pw-dump, pw-cli and pipewire, it acts by its name.

The state (outputs, Steam's output, running filters) is kept in the sandbox's bin/ (left out of diff.py's comparison),
started from world.json next to this file. Every run is logged as diff.py's stand-ins log it, with the environment
that matters added, into programs.log, sorted by process id: tools run together (asyncio.gather, tokio::join!) are
started in the same order by both backends, but may finish in either.

- `pipewire -c <conf>` reads the filter's config from PIPEWIRE_CONFIG_DIR, appears as the DeckyEQ sink with the
  config's controls, linked to its smart-filter target, and leaves when it gets SIGTERM. The config names a random
  owner and the stage library's path (the two backends run from different plugin folders here), so those two are
  replaced in the file by fixed text; the log line keeps the SHA-256 of what was read, with them masked.
- `pw-dump [id]`, `pw-cli set-param <id> Props <json>`, `pactl --format=json list sinks`, `pactl get-default-sink`,
  `pactl set-default-sink|set-sink-volume|set-sink-mute ...`, `pactl subscribe` (no events: it waits until ended).
- A filter that is starting is waited for (up to 3 s) before anything reads the session, so a backend's polling
  sees the same answers however fast the machine is.
"""

import fcntl
import hashlib
import json
import os
import re
import signal
import sys
import time
from pathlib import Path

ME = Path(__file__).resolve()
NAME = os.path.basename(sys.argv[0])
SANDBOX = Path(os.environ["DRL_DIFF_PROGRAMS"]).parent
STATE = SANDBOX / "bin" / "fakeworld"
OWNER = re.compile(r'("deckyeq\.owner": ")([0-9a-f]{32})(")')
STAGE = re.compile(r'("plugin": ")([^"]*)(/bin/deckyeq_dsp\.so")')
ENV = ("LC_ALL", "PIPEWIRE_CONFIG_DIR", "PIPEWIRE_CONFIG_PREFIX", "PIPEWIRE_CONFIG_NAME", "LD_LIBRARY_PATH")


class Locked:
    def __enter__(self):
        STATE.mkdir(parents=True, exist_ok=True)
        self.lock = open(STATE / "lock", "w")
        fcntl.flock(self.lock, fcntl.LOCK_EX)
        path = STATE / "world.json"
        self.world = json.loads((path if path.exists() else ME.parent / "world.json").read_text())
        return self.world

    def __exit__(self, *exc):
        (STATE / "world.json").write_text(json.dumps(self.world))
        self.lock.close()


def log(*extra):
    env = {k: os.environ[k] for k in ENV if k in os.environ}
    record = [NAME] + sys.argv[1:] + [env] + list(extra)
    with Locked():
        calls = STATE / "calls"
        with open(calls, "a") as f:
            f.write(f"{os.getpid()}\t{json.dumps(record)}\n")
        lines = sorted((line.split("\t", 1) for line in calls.read_text().splitlines()), key=lambda x: int(x[0]))
        Path(os.environ["DRL_DIFF_PROGRAMS"]).write_text("".join(line + "\n" for _, line in lines))


def alive(pid):
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except (OSError, IndexError):
        return False


def starting(world):
    """Fake pipewire processes running that have not appeared yet."""
    known = {f["pid"] for f in world["filters"]}
    found = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit() or int(entry.name) in known:
            continue
        try:
            argv = (entry / "cmdline").read_bytes().split(b"\0")
        except OSError:
            continue
        # also while a launcher (env, Python 1.x's dk_process) still runs before it
        if any(a.endswith(b"/pipewire") and os.path.realpath(os.fsdecode(a)) == str(ME) for a in argv) and alive(entry.name):
            found.append(int(entry.name))
    return found


def session():
    """The world once no filter is starting, without filters that ended."""
    deadline = time.monotonic() + 3
    while True:
        with Locked() as world:
            world["filters"] = [f for f in world["filters"] if alive(f["pid"])]
            if not starting(world) or time.monotonic() > deadline:
                return world
        time.sleep(0.01)


def sink_json(index, name, description, port, volume, mute, properties):
    channels = ["front-left", "front-right"][:len(volume)]
    return {"index": index, "state": "RUNNING", "name": name, "description": description, "driver": "PipeWire",
            "mute": mute, "channel_map": ",".join(channels),
            "volume": {c: {"value": v, "value_percent": f"{round(v * 100 / 65536)}%", "db": "0.00 dB"}
                       for c, v in zip(channels, volume)},
            "properties": properties, "ports": [], "active_port": port or None}


def pactl(args):
    if args[:1] == ["subscribe"]:
        signal.signal(signal.SIGTERM, lambda *_: os._exit(0))
        while True:
            time.sleep(60)
    world = session()
    if args == ["--format=json", "list", "sinks"]:
        sinks = [sink_json(s["index"], s["name"], s["description"], s["port"], s["volume"], s["mute"], {})
                 for s in world["sinks"]]
        for f in world["filters"]:
            sinks.append(sink_json(f["sink_index"], "DeckyEQ", "DeckyEQ", "", f["volume"], f["mute"],
                                   {"deckyeq.owner": f["owner"], "node.name": "DeckyEQ"}))
        print(json.dumps(sinks))
        return 0
    if args == ["get-default-sink"]:
        print(world["default"])
        return 0
    with Locked() as world:
        names = [s["name"] for s in world["sinks"]] + ["DeckyEQ"] * bool(world["filters"])
        if args[0] == "set-default-sink" and len(args) == 2 and args[1] in names:
            world["default"] = args[1]
            return 0
        if args[0] in ("set-sink-volume", "set-sink-mute") and len(args) >= 3 and args[1] in names:
            target = next((s for s in world["sinks"] if s["name"] == args[1]), None) or world["filters"][-1]
            if args[0] == "set-sink-mute":
                target["mute"] = args[2] == "1"
            else:
                target["volume"] = [int(v) for v in args[2:]]
            return 0
    print("Failure: No such entity", file=sys.stderr)
    return 1


def objects(world):
    out = [{"id": s["id"], "type": "PipeWire:Interface:Node",
            "info": {"state": "suspended" if world.get("suspended") else "running",
                     "props": {"node.name": s["name"], "media.class": "Audio/Sink", "object.serial": s["id"] + 1000}}}
           for s in world["sinks"]]
    for f in world["filters"]:
        params = [x for pair in f["props"] for x in pair]
        out.append({"id": f["node_id"], "type": "PipeWire:Interface:Node",
                    "info": {"state": "suspended" if world.get("suspended") else "running",
                             "props": {"node.name": "DeckyEQ", "deckyeq.owner": f["owner"],
                                       "object.serial": f["node_id"] + 1000},
                             "params": {"Props": [{"volume": 1.0, "mute": False}, {"params": params}]}}})
        out.append({"id": f["node_id"] + 1, "type": "PipeWire:Interface:Node",
                    "info": {"props": {"node.name": "deckyeq.playback", "deckyeq.owner": f["owner"]}}})
        target = next((s for s in world["sinks"] if s["name"] == f["target"]), None)
        if target and world.get("link", True):
            out.append({"id": f["node_id"] + 2, "type": "PipeWire:Interface:Link",
                        "info": {"output-node-id": f["node_id"] + 1, "input-node-id": target["id"]}})
    return out


def pw_dump(args):
    listed = objects(session())
    if args:
        listed = [o for o in listed if str(o["id"]) == args[0]]
        if not listed:
            return 0  # pw-dump prints nothing for an object that is gone
    print(json.dumps(listed, indent=2))
    return 0


def pw_cli(args):
    if len(args) != 4 or args[0] != "set-param" or args[2] != "Props":
        print("Error: unknown command", file=sys.stderr)
        return 1
    session()
    with Locked() as world:
        f = next((f for f in world["filters"] if str(f["node_id"]) == args[1]), None)
        if f is None:
            print(f"remote 0: error id:2 seq:9 res:-2 (No such file or directory): unknown global {args[1]}",
                  file=sys.stderr)
            return 1
        params = json.loads(args[3])["params"]
        current = dict(f["props"])
        for key, value in zip(params[::2], params[1::2]):
            if key in current:
                current[key] = round(float(value), 6)  # pw-dump prints SPA floats with six decimals
        f["props"] = [[k, current[k]] for k, _ in f["props"]]
    return 0


def pipewire(args):
    conf = Path(os.environ.get("PIPEWIRE_CONFIG_DIR", "/nonexistent")) / args[1]
    text = conf.read_text()
    fixed = STAGE.sub(r"\1<plugin>\3", OWNER.sub(r"\g<1>" + "0" * 32 + r"\3", text))
    log(hashlib.sha256(fixed.encode()).hexdigest())
    config = json.loads(text)
    chain = config["context.modules"][-1]["args"]
    owner = chain["capture.props"]["deckyeq.owner"]
    with open(conf, "r+") as f:  # same file, same mode
        f.write(fixed)
        f.truncate()
    props = []
    for node in chain["filter.graph"]["nodes"]:
        props += [[f"{node['name']}:{k}", float(v)] for k, v in node["control"].items()]
    ended = []
    signal.signal(signal.SIGTERM, lambda *_: ended.append(1))
    with Locked() as world:
        if world.get("crash"):
            print("pipewire: could not load the stage", file=sys.stderr)
            return 1
        node_id = world["next_id"]
        world["next_id"] += 10
        target = chain["capture.props"]["filter.smart.target"]["node.name"]
        world["filters"].append({"pid": os.getpid(), "owner": owner, "target": target, "node_id": node_id,
                                 "sink_index": node_id, "props": props,
                                 "volume": world.get("own_volume", [65536, 65536]), "mute": False})
        if world.get("steal_default"):
            world["default"] = "DeckyEQ"
    while not ended:
        time.sleep(0.02)
    with Locked() as world:
        world["filters"] = [f for f in world["filters"] if f["pid"] != os.getpid()]
    return 0


def main():
    args = sys.argv[1:]
    if NAME != "pipewire":
        log()
    if NAME == "pactl":
        return pactl(args)
    if NAME == "pw-dump":
        return pw_dump(args)
    if NAME == "pw-cli":
        return pw_cli(args)
    if NAME == "pipewire":
        return pipewire(args)
    return 127


if __name__ == "__main__":
    sys.exit(main())
