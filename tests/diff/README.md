# Backend comparison with DeckyEQ 1.2.0

Each case gives the Python backend of 1.2.0 and the Rust backend the same calls in the same sandbox and compares
their answers, the files they write (bytes and modes: settings, their last good copy, the filter's PipeWire config,
exported presets, the 1.0 restore journal) and the programs they run, with their arguments, the environment that
matters (`LC_ALL`, `PIPEWIRE_CONFIG_*`, `LD_LIBRARY_PATH`) and their order. Run in WSL or Linux, Python 3.14, with
`tools/compare/diff.py` of a DeckyKit-RS checkout next to this repository, from a checkout on a Linux file system (a Windows drive under WSL keeps no file
modes):

```sh
git archive 1.2.0 | tar -x -C ~/eq-1.2.0   # the version in plugin.json and package.json set to the Rust build's
                                           # (2.0.0), and a stand-in ~/eq-1.2.0/bin/deckyeq_dsp.so
python3.14 tests/diff/fixtures.py          # writes the cases into tests/diff/build/
python3.14 ../DeckyKit-RS/tools/compare/diff.py tests/diff/build/main.json --python ~/eq-1.2.0 --rust bin/backend-x86_64
python3.14 tests/diff/masked.py tests/diff/build/main.json --diff ../DeckyKit-RS/tools/compare/diff.py --python ~/eq-1.2.0 --rust bin/backend-x86_64
```

The audio session is `fakeworld.py`, copied into each case's home as `pactl`, `pw-dump`, `pw-cli` and `pipewire`
(see its docstring): two outputs (speakers and a Bluetooth headset), Steam's output, and the filter that `pipewire -c`
starts, with the config's controls, linked to its target. Programs are logged in the order they were started, so tools
run together are compared too. Each case stays under the event monitor's 15 s heartbeat, so its timing never decides
what runs.

- `main`: every method with missing, extra and wrong arguments; every refusal (revisions, actions, payloads, names,
  game ids, paths outside the home, and broken preset files: every kind of broken JSON, deep nesting); EQ turned on (the filter started neutral, then moved to the settings); edits
  that lower the level before the filters change and raise it only after they are read back; presets selected (one
  with a volume boost), reverted, reset, saved, renamed, deleted; exports (one file, the library, another folder);
  a game's own sound switched on, edited, left, forgotten; the output switched to the headset with Speakers only (the
  filter muted and ended at once), to the headset, back to the speakers; Reconnect; an import; EQ off and on; unload.
- `import`, `full`: a bank of two presets imported (a name taken by a built-in made unique); a full library.
- `startup`: EQ left on at start, Steam's output set to DeckyEQ with its own volume at half (one volume: the output
  takes the volume heard, DeckyEQ's goes back to 100%, never louder in between); an edit; unload (Steam's output handed
  back to the speakers), uninstall.
- `legacy`: a DeckyEQ 1.0 restore journal (one volume restored, one output absent and kept) and damaged settings that
  come back from their last good copy.
- `broken`: an unreadable journal (set aside) and settings of a newer version (every change refused).
- `crash`: PipeWire cannot start the filter (the error and its log), Reconnect fails the same way.
- `no-speakers`: only the headset: EQ cannot pick an output until one is chosen.
- `byhand`: settings edited by hand and still whole (another order, `3` and `3.0`, spaces around a name, keys no
  version writes), each kind of change made once: what a change does not touch stays as it was.
- `settings-1.0`, `settings-1.2`: the settings those versions left (a library; in 1.2 also two games' sounds, one of
  them playing; 1.1 wrote the same as 1.2 but for spaces), and EQ turned off.

Left out of the comparison: the backend's log, the random owner of the filter in its config (and in the answers, the
random preset ids), and the stage library's path in the config: the two backends run from different plugin folders
here, so `fakeworld.py` replaces both in the config before it is compared and logs the SHA-256 of the rest. Once a
preset is saved or imported, the settings hold its random id and pass 4096 bytes, so diff.py compares only their
SHA-256 and reports them; `masked.py` compares every file again with the ids left out (identical).

Not in a case (timing decides how often a backend polls, or the outcome needs the real PipeWire): a WirePlumber that
never links the filter (polled for 6 s), an old DeckyEQ sink still present at start (polled for 6 s), the filter's
node vanishing under a running filter (PipeWire restarted), the 15 s heartbeat, audio events, the updater (shared
`dk::update`, compared in DeckyLS's cases). `backend/src/service/session_tests.rs` and `backend/src/runtime/tests.rs`
cover these with fake tools.

Intended difference from 1.2.0, in `main`: an exported preset's file name keeps non-ASCII letters and emoji (1.2.0
replaced every character outside A-Z, a-z, 0-9, _ and - with `-`). Both exports of "Warm 🎧" write `Warm-🎧.json`
(1.2.0: `Warm.json`) and the export of "Głośniki" writes `Głośniki.json` (1.2.0: `G-o-niki.json`), so diff.py reports
the paths in those three answers and the three files under both names, and `masked.py` the same three files (their
bytes are identical).

Also intended:

- `main`: a call the panel never sends (a wrong number of arguments, an unknown action, a value missing or of a wrong
  type) gets `Unexpected error. Details are in the Decky log.` without a state and changes nothing. 1.2.0 named
  Python's exception class there, or refused in words of its own (`Unknown DeckyEQ action.`, `Invalid enable
  setting.`), and took a few: a number as a game's id, no id as the selected preset. The other way round, `null` as the
  `boost` of an edit or the `id` of a rename, delete or revert, which 1.2.0 refused, is taken as none given; the panel
  sends neither.
- `main`: a preset file that is no JSON is refused with the same `Invalid preset JSON: `, but the reason after it is
  serde's (`trailing comma at line 1 column 43`), not Python's. Nesting deeper than 64 levels is refused too, and a
  number too large for a float (`1e999`) is such a reason, where 1.2.0 read it as infinity and refused what it was for.
- `main`: choosing Legion Go 2 answers with a message about its Volume boost. Not in a case: another preset brings the
  user's own boost back (kept as `boost_before` in the settings), and in a game's own sound the boost stays; 1.2.0 left
  it at 9 dB for everything. The preset's description says the latter; the cases leave those words out.
- Not in a case: Save also gives the new version to the game and everyday sounds that play the preset unedited; 1.2.0
  left them on the old one.
- Not in a case: turning a game's own sound off keeps it (`off` in the game's entry); 1.2.0 deleted it.
- `main`: a path outside the home folder is refused in new words, because microSD cards and USB drives (`/run/media`)
  are taken too.
- `byhand`: keys DeckyEQ does not know stay in the settings, beside the settings, in a preset and in a game; 1.2.0
  dropped them at the first change. In `outside`, the everyday sound kept while a game's plays, they are still dropped.
  A number below 0.0001 is written `0.00001` instead of `1e-05`, in the settings and in the filter's controls: the same
  number.
- `legacy`: the notice about recovered settings ends with the first change in the panel; 1.2.0 kept it until Decky
  restarted. The answer to `enable` has `null` as its `warning`.
- Not in a case: a switch to or from a game's own sound is saved about a second later, like a slider edit, and stays
  when that save fails; 1.2.0 saved it at once and undid it. The monitor tries a failed save of either again about
  every 15 s; 1.2.0 waited for the next change or the unload.
- Not in a case: an export of all presets while there are none is refused; 1.2.0 wrote a file with Flat.
- Not in a case: an export of Flat, Clear voices or More bass as they are
  writes a band's `type` before its `frequency`; 1.2.0 wrote it last there and first elsewhere. The values are the same.

Every other answer and file is identical.

Known differences from 1.2.0, not in the cases:

- Integers beyond 64 bits in a preset file are read as floats (every number DeckyEQ reads must be far smaller, so the
  answer is the same); a lone surrogate (`"\ud800"`) in a preset file is broken JSON (1.2.0 refused it as a name).
- Two preset names are the same when their lower case is: `Straße` and `STRASSE` are two names now, and so are names
  that differ only in a ligature (`ﬁ`), `ŉ`, `ſ`, a final `ς`, a Greek iota below or a Cherokee letter's case. 1.2.0
  folded these too. Presets already saved are not touched.
- Names, files and numbers of every other kind are read as before: which characters a name may have was compared for
  every Unicode character.
- The audio tools' JSON nested deeper than 128 levels, with `NaN` or `Infinity` in it, is "invalid data"; 1.2.0 read it. An answer that is JSON but no
  list of sinks is "invalid data" too, and entries that are no sinks are skipped; 1.2.0 failed with an unexpected error.
- Settings are written on another thread and the sound's lock is free meanwhile; 1.2.0 stopped until the card was done.
- The filter's config is written without a flush to the card: it is written anew for every start.
- `pw-dump` objects whose `info` or `params` are not maps are skipped; 1.2.0 failed with an unexpected error.
- The filter runs in its own process group; 1.2.0 started it in its own session (no terminal either way).
- An unexpected error has no name in the panel, also as the reason EQ paused; the log has it. After one in the middle
  of a change the previous settings and sound come back (`backend/src/service/attempts.rs`).
- `python3` is no longer one of the required tools: 1.2.0 ran on it, the Rust backend never does, so a system with
  the four audio tools and no `python3` is supported (1.2.0 called it unsupported). The cases put `python3` on the
  path (`/usr/bin`), so they do not show it.
