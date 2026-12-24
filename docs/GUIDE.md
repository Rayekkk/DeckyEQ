# DeckyEQ guide

Everything that does not fit in the [README](../README.md). New here? Start with [Installation](../README.md#installation) and [Quick start](../README.md#quick-start).

**Use it:** [Every screen](#using-deckyeq) · [Troubleshooting](#troubleshooting) · [Updates](#updates)<br>
**Go deeper:** [What was tested](#what-was-tested) · [How it works](#how-it-works) · [Reference](#reference) · [Development](#development) · [Credits](#credits)

## Using DeckyEQ

An equalizer makes some parts of the sound louder or quieter: the deep bass, the voices
in the middle, or the bright detail at the top. DeckyEQ does this for everything your
console plays. It uses the audio system already in SteamOS (PipeWire), so there is nothing
extra to install and it does not need root. Your latest edits are kept when you close the
menu or restart Decky.

The screenshots show the Quick Access panel at full size: click one to open it.

### Main screen

The card at the top shows whether EQ is **Live**, which preset plays and on which output.
When you turn on **Enable EQ**, DeckyEQ picks your speakers; if it cannot, choose them under
**Output**.

<a href="screenshots/overview.png"><img src="screenshots/overview.png" alt="DeckyEQ main screen with status card, Enable EQ, Volume boost, Preset and the curve" width="360"></a>

The main screen holds what you use every day:

- **Enable EQ** turns the equalizer on and off.
- **Volume boost** (0 to +12 dB) makes everything louder, for every preset and game. Use it
  when the speakers are too quiet at full volume.
- **Preset** chooses the sound. The curve below it shows what the preset does, and you can
  edit it right there (see [Curve editor](#curve-editor)).
- **Bass** (below 120 Hz) and **Treble** (above 6 kHz) go from -9 to +9 dB.
- **Stereo width** goes from 0% (mono) through 100% (unchanged) to 200% (twice as wide).

While the sound has unsaved changes, **Save** (**Save as new…** for a built-in preset) and
**Discard** appear below the sliders. Under **More**, each row shows a short summary and
opens a page; **B** goes back one page.

<a href="screenshots/tone-more.png"><img src="screenshots/tone-more.png" alt="Tone sliders and the More section with Equalizer, Presets, Output and About" width="360"></a>

### Equalizer

**Equalizer** has one slider per band: 31.5 Hz, 63 Hz, 125 Hz, 250 Hz, 500 Hz, 1 kHz, 2 kHz,
4 kHz, 8 kHz and 16 kHz, each from -12 to +12 dB. Low numbers are bass, the middle is voices,
high numbers are treble. Every preset uses the same ten bands, so the sliders stay the same
whichever preset you pick.

<a href="screenshots/equalizer.png"><img src="screenshots/equalizer.png" alt="Equalizer page with Edit full screen and the ten band sliders" width="360"></a>

- **Input level** raises or lowers the sound before the equalizer. When big boosts need room,
  the line under it says how much DeckyEQ lowered it.
- **Five sliders** shows five sliders instead of ten; each moves two neighbouring bands
  together. Switching never changes your sound, and the choice belongs to this console, not
  to a preset.
- **Reset to flat** returns the bands, bass, treble, stereo width and input level to their
  defaults; **Volume boost** stays.

### Curve editor

The curve shows what all bands and the tone sliders do together. Its dots move only up and
down: drag one with your finger, or move to the curve and press **A**.

| Control | Action |
|---|---|
| A | Start editing |
| D-pad left / right | Choose the band (or pair, with **Five sliders**) |
| D-pad up / down | Change its gain in 0.5 dB steps |
| X | Set it flat |
| LT / RT (full screen, not with **Five sliders**) | Make the band wider or narrower |
| Y (full screen, not with **Five sliders**) | Change its filter type |
| B | Finish editing |

**Edit full screen** on **Equalizer** shows the same curve larger, with the preset list,
**Five sliders**, **Save**, **Discard** and **Done**.

<a href="screenshots/curve-editor.png"><img src="screenshots/curve-editor.png" alt="Full-screen curve editor with the preset list, Five sliders and the ten bands" width="760"></a>

<details>
<summary><b>Filter types and band details</b></summary>

A **bell** lifts or cuts the sound around its frequency, a **low shelf** everything below it
and a **high shelf** everything above it. A wider band affects more of its neighbours. Above
the graph you see the chosen band's frequency and gain, and while editing or in full screen
also its type and Q (its width); with **Five sliders** only the pair and its gain.

A band's frequency cannot be changed. A band slightly off its usual frequency (the Go S
file's 31.25 Hz) moves there when you edit it. A band that DeckyEQ 1.0 moved, or an imported
one, keeps its own frequency and is named by it. In full screen a dashed line marks +6 dB: boosts above it
lower the level (see [How it works](#how-it-works)).

</details>

### Presets

**Presets** shows the chosen preset with **About this preset**, and the actions for it:
**Save**, **Discard**, **Save as new…**, and for your own presets **Rename…** and **Delete**.
You can save up to 64 presets.

<a href="screenshots/presets.png"><img src="screenshots/presets.png" alt="Presets page with the Legion Go 2 preset and its description" width="360"></a>

| Built-in preset | What it does |
|---|---|
| Flat | No change |
| Clear voices | Brings dialogue forward: a little less boom, more presence around 2–4 kHz |
| More bass | A fuller low end where small speakers can still play it, around 100–250 Hz |
| Legion Go S | GAZuOOT's community speaker preset for the Legion Go S, with its +8 dB input boost |
| Legion Go 2 | Speaker tuning for the Legion Go 2, made by ear from the Legion Go S preset; choosing it also sets **Volume boost** to 9 dB, until you choose another preset; in a game's own sound the boost stays as it is |

Built-in presets cannot be overwritten, but you can edit them and keep the result with
**Save as new…**. The **Legion Go S** preset is community tuning, not a measured calibration;
the [preset notes](GO_S_PRESET.md) list its exact settings. If it sounds squashed, lower
**Input level**.

**Show import or export** offers:

- **Import presets…**: adds presets from a DeckyEQ JSON file (up to 256 KiB) in your home folder or
  on a microSD card or USB drive.
  It never overwrites a preset or changes what plays. Files from EasyEffects and Equalizer APO are
  not supported; set their values by hand.
- **Export this sound**: the sound playing now, including unsaved edits.
- **Export your presets**: all the presets you saved.
- **Export this sound to…**: the sound playing now, into a folder you choose, also on a microSD card
  or USB drive.

Exports go to `~/Documents/DeckyEQ/` and never overwrite an existing file.

### Per-game sound

While a game runs, the main screen shows **Own sound for &lt;game&gt;**. Turn it on and the
preset and slider changes you make from then on belong to that game only. When the game
closes, your everyday sound returns; the game's sound comes back the next time it runs.
Edits show as **Kept for this game**: you need no **Save** to keep them. **Save** changes the
preset itself, for everything that uses it. Turn **Own sound** off and the game plays your everyday
sound; its own is kept for when you turn it on again.

**Volume boost** and the output settings stay the same for every game. **Presets → Games with
their own sound** lists the games, each with a **Forget** button. Up to 200 games are kept.
Exports carry presets only, never game sounds.

### Output

**Apply EQ to** chooses the output that gets EQ, normally the speakers. **Speakers only** (on
by default) leaves EQ off when that output plays through headphones, HDMI or Bluetooth.
Turn it off to keep EQ on whatever is plugged into that output. A Bluetooth or USB headset or HDMI is
an output of its own: choose it in **Apply EQ to** as well.

<a href="screenshots/output.png"><img src="screenshots/output.png" alt="Output page with Apply EQ to and Speakers only" width="360"></a>

**Show details** shows Steam's current output and offers **Reconnect EQ**. While EQ is on,
Steam also lists **DeckyEQ** as an output; choosing it switches Steam back to the output EQ
applies to, at the same volume, so there is only one volume to set.

### About

**About** shows the installed version, author and licence, and checks for updates as
described in [Updates](#updates).

**Use Rayek's store** sets Decky's store channel to Rayek's store (`https://decky.rayek.workers.dev`)
after you confirm, so Decky's **Store** tab lists Rayek's plugins and offers their updates. Plugins from
the official store stay installed, but get no update offers while it is selected; switch back in
**Decky Settings → General → Store channel → Default**.

<a href="screenshots/about.png"><img src="screenshots/about.png" alt="About page with version, author, license, Rayek's store and updates" width="360"></a>

## Troubleshooting

| What you see | What to do |
|---|---|
| **Standby** | Steam plays to another output, for example Bluetooth headphones. EQ waits; choose that output under **Output** if you want EQ there. |
| **Bypassed** | **Speakers only** is on and the output is not on its speakers, for example with headphones plugged in. Turn **Speakers only** off to use EQ there. |
| **Waiting for output** | The chosen output is gone. Reconnect it or choose another one under **Output**. |
| **Paused** | Read the reason, check **Output**, then use **Reconnect EQ** under **Show details**. |
| **Unavailable** | A system tool or the audio session is missing; the reason is shown. On the tested stock SteamOS every tool was already there. |
| The sound is too quiet | Raise **Volume boost** or **Input level**. Only EQ boosts above +6 dB lower the level. |
| The sound is squashed or pumps | The limiter is working hard. Lower **Input level** or **Volume boost**; more gain past that point only compresses the sound. |
| Steam lists **DeckyEQ** as an output | Normal while EQ is on. Choosing it switches Steam back to the output EQ applies to, at the same volume. |
| **Own sound for** is missing | It appears only while a game runs. |
| My edits are not in the exported presets | **Export your presets** contains saved presets. Save first, or use **Export this sound**. |
| A file from another equalizer is refused | Import accepts DeckyEQ JSON files only. Set the values from an EasyEffects or Equalizer APO file by hand, then save them as a preset. |
| Update check or download failed | Read the error and retry; GitHub may limit requests for a while. |

**Reporting a problem:** include the plugin version, SteamOS version, console, what the status
card and **Show details** say, and what you did. [CHANGELOG.md](../CHANGELOG.md) lists the changes
in each version.

## Updates

1. Open **About → Check for updates**.
2. Choose **Update to &lt;version&gt;**. The ZIP is checked, saved to your Downloads folder and Decky's
   install window opens.
3. Confirm it. If you closed the window, **Install &lt;version&gt;** opens it again.

DeckyEQ installs nothing without your confirmation. It asks GitHub for a new release when Decky starts,
then once a day, and shows a green banner and Decky's update badge when there is one. If the repository
has no release yet, About says **No public release yet**.

**Check automatically** in About turns these checks off; **Check for updates** still works. **Hide update banner**
removes only the green banner: updates stay in About and in Decky's plugin list. When a newer version is found,
**What's new in &lt;version&gt;** opens its list of changes.

**Update channel** says which versions are offered: **Stable**, the default, only full releases; **Beta** also test
versions such as `2.1.0-pre.1` before their full release. Back on **Stable** you keep the installed version until a
newer full release is out.

### How updates are checked

Only stable releases are offered, on **Beta** also test versions, and only a `DeckyEQ-<version>.zip`
that a GitHub Actions run in this repository uploaded to the release. Before the ZIP is saved,
DeckyEQ checks its SHA-256 digest, size, contents, plugin name and version. The digest proves
the file arrived intact, not who built it; `gh attestation verify DeckyEQ-X.Y.Z.zip --repo Rayekkk/DeckyEQ`
shows that GitHub Actions built it from this repository. A failed download never leaves a
half-written ZIP behind.

### Updating from 1.0

- The **Automatic headroom** switch is gone: headroom is always on and now lowers the level
  only for EQ boosts above +6 dB. Most presets play louder than in 1.0; presets that had the
  switch off may play slightly quieter (the Go S preset by about 0.6 dB).
- A band's frequency can no longer be changed. A band you moved in 1.0 keeps its own
  frequency and is named by it; only its gain (in full screen also its width and type) changes.
- Going back to 1.0 later may fail to read settings that use stereo width or other 1.1-only
  settings. Export your presets first.

[CHANGELOG.md](../CHANGELOG.md) lists everything that changed.

## What was tested

On the Legion Go 2 the audio routing, live changes, the untouched volume and output, the
limiter, behaviour after a crash and the CPU use (none while nothing plays) were measured,
and EQ was checked by ear in Gaming Mode. I tested the rest of the plugin there too, including
sleep and resume, longer listening and per-game sound with a real game.

I listened to version 2.0.0 with music in a game. On the speakers it was as loud with a flat EQ as without EQ, there
was no jump in volume when I turned the sound down and EQ off, and a muted output stayed muted. USB-C headphones took
over the sound and gave it back on their own; EQ waited in **Standby** while they played. A flat EQ keeps the
level and the balance of the sound; only the phase of the lowest notes turns.

The checks of 2026-12-23, on SteamOS 3.9.10, were made without listening: the speakers were muted whenever
something played. The sound levels, the switch to another output and an output that disappears were **simulated**: the
sound went to an empty virtual output, not to headphones. Per-game sound was checked with a real game, and the
speakers' own volume through EQ off and on, sleep and a restart of Decky.

On 2026-12-24 I listened again. With music on the speakers, turning EQ off and on was heard at once and nothing
crackled. USB-C headphones plugged in while music played took over without a jump in volume, with EQ in **Standby**;
after I unplugged them, the speakers played with EQ again.

The 3.5 mm jack, Bluetooth and HDMI have not been checked yet. Of other handhelds, only the Odin 3 was tried. The
[validation record](VALIDATION.md) has the details.

| | Needed | Tested on |
|---|---|---|
| Device | A SteamOS handheld | Lenovo Legion Go 2, Odin 3 (ARM) |
| System | SteamOS 3.7 or newer, the newest stable Decky Loader | SteamOS 3.9.10 and Armada 20261224, Decky Loader 4.0.0 |
| Audio | PipeWire with WirePlumber 0.5 or newer | PipeWire 1.6.8, WirePlumber 0.5.18; on Armada 1.6.12 and 0.5.19 |
| System tools | `pipewire`, `pw-cli`, `pw-dump` and `pactl`, all part of SteamOS | The versions in SteamOS 3.9.10 and Armada 20261224 |
| Internet | Only to check for and download updates | |

Sound levels were measured with and without EQ, and the **Legion Go 2** preset was tuned on the
device. Plugin reloads, updates and PipeWire restarts were tested there too. Automated
tests run on Linux and Windows for every change.

On the Odin 3, the levels behind the filter were measured on a virtual output: presets, volume boost with the limiter,
and stereo width. A game's sound went through the filter to the speakers, and EQ came back after a Decky restart. The
speakers were muted, so I have not listened to it there.

DeckyEQ changes the sound of your console and can make it louder. It is provided as is, without
warranty (see [LICENSE](../LICENSE)); use it at your own risk.

## How it works

DeckyEQ runs its equalizer as a WirePlumber **smart filter** in front of the output you choose.
WirePlumber sends whatever plays to that output through the filter first, so DeckyEQ never
changes the default output, never moves streams and never changes the volume you hear. When Steam plays
to another output, EQ waits. If the filter stops for any reason, playback continues on the
output directly at your volume. Disabling or unloading the plugin stops the filter and keeps
your presets.

After PipeWire's built-in filters, DeckyEQ's own small audio stage (`bin/deckyeq_dsp.so`, on ARM `bin/deckyeq_dsp-aarch64.so`, built
from `native/deckyeq_dsp.c`) applies the input level, the volume boost and the stereo width,
then a two-band limiter. The bass below 150 Hz has its own limiter, so a loud bass note turns
down only the bass, not voices; a second limiter holds the whole signal at -1 dBFS. Below
those levels the limiter changes nothing. Automatic headroom lowers the level only by the part
of an EQ boost above +6 dB; it never takes back your **Input level**, **Volume boost** or
stereo width.

The limiter prevents digital clipping; it does not protect speakers from physical overload at
high volume. DeckyEQ tunes the sound; it does not reproduce Windows or Nahimic processing. When
nothing plays, the filter sleeps with its output and uses no CPU.

The [reference](#reference) covers filter ranges, preset formats, headroom and output recovery in detail.

## Reference

Exact rules, for bug reports and for work on the code.

### Bands and five sliders

Every preset controls the same ten bands, named the same everywhere: 31.5 Hz, 63 Hz,
125 Hz, 250 Hz, 500 Hz, 1 kHz, 2 kHz, 4 kHz, 8 kHz and 16 kHz (five pairs of them with
**Five sliders**). A band's frequency cannot be changed in the panel. A band slightly off its
usual frequency (the Go S file's 31.25 Hz, nearest 31.5 Hz on a log scale) moves there when you
edit it. A band nearer another band's usual frequency than its own (moved in DeckyEQ 1.0, or
imported) keeps its frequency: its slider, dot and reading name it by that frequency, and
editing changes its gain (in full screen also width and type), never its frequency. The Go S preset keeps its original sound: its 31.25 Hz low
shelf and 1 kHz high shelf are bands 1 and 6, and its 0 Hz and 40/48 kHz placeholders,
which do nothing, appear as flat 63 Hz, 4 kHz and 8 kHz bands that become real only when
you give them a gain (a placeholder left flat is not an edit). A shelf at the edge of 20 Hz – 20 kHz
or beyond that acts as a level (a low shelf at 20 kHz or above, a high shelf at 20 Hz or below,
from an old import) keeps its own frequency and name, also at 0 dB; only its gain can be changed.

**Five sliders** is a panel preference of this device (stored in the browser's local
storage, never in a preset or `settings.json`). Each slider, and each dot on the curve,
covers a pair of neighbouring bands (1+2, 3+4, ...); it shows the average gain of the
pair's two bands, rounded to 0.5 dB (halves away from 0), and moving it moves both bands by the same step
(each within ±12 dB; when one stops at the limit, the other makes up the rest, so the pair
shows the gain you chose); **X** on the curve sets both flat. Switching the preference never
changes the sound, and the chosen band becomes its pair (a pair becomes its first band).

### Presets, drafts and files

Slider edits are applied immediately and automatically stored as the current
draft. **Save** commits the draft to that library entry, and to every game's own sound and the everyday sound that
use the preset unedited; sounds edited since stay as they are.
**Save as new…** creates an independent copy; its name field starts with the current
preset's name, and a repeated name gets " (2)". Switching away from an edited
draft asks before replacing it; **Discard** restores the original.
Built-in presets cannot be overwritten, renamed or deleted. Their settings can
be edited live and saved as a new user preset.

Two built-in starting points are simple shapes on the default bands (Q 1.4, all bells):
**Clear voices**, "Brings dialogue forward: a little less boom, more presence around 2–4 kHz."
(125/250 Hz -2 dB, 1 kHz +1, 2/4 kHz +3, 8 kHz +1), and **More bass**, "Fuller low end where
small speakers can still play it, around 100–250 Hz." (63 Hz +2, 125 Hz +5, 250 Hz +3).

**Legion Go S** is available directly in **Preset**. It
reproduces the native filters actually parsed from GAZuOOT's community file,
including its +8 dB input boost and unusual frequency values; the limiter keeps it
from clipping. Reduce **Input level** if it sounds squashed, and save your own
adjusted version.
See [the exact settings and source notes](GO_S_PRESET.md). This is a Go S
community tuning preset, not a measured calibration for Go 2.

**Legion Go 2** is my speaker tuning for the Legion Go 2, made by ear from the
Legion Go S preset: standard bands (31.5 Hz low shelf -3.5 dB, 63 Hz +1.5, 125/250 Hz +4.5,
500 Hz -4, 1 kHz high shelf -4.5, 2 kHz -4, 4 kHz +1.5, 8/16 kHz +1), Bass +2.5 dB, Treble
+1.5 dB, Stereo width 160% and Input level +8 dB. It is the only preset that also sets the
global **Volume boost** (9 dB) when chosen. The next preset you choose brings your own boost back, unless you moved
the slider or used **Save as new…** meanwhile: then the boost is yours and stays. In a game's own sound the preset
leaves the boost alone and a message names the one it is tuned for.

**Export this sound** includes the current draft, even if it has not been
saved to a named preset. **Export your presets** includes the saved user
presets, not the draft. Without saved presets it is refused. Default exports go to
`~/Documents/DeckyEQ/`; a second export with the same name gets a numeric suffix
and never overwrites an existing file. All of these sit under **Show import or export**,
which also offers another export folder.

Import uses Decky's file picker. Place imported files in your home directory,
for example Downloads, or on a microSD card or USB drive (`/run/media`). Only bounded UTF-8 `.json` files there
are accepted, and no links. Maximum file size: 256 KiB. Import validates every entry before
adding anything; it does not overwrite presets or automatically change playback.
Names that collide get a suffix. Files from EasyEffects, APO or other equalizers
are not silently approximated; this version accepts the DeckyEQ schema only.

**Own sound for <game>** appears on the main screen while a game runs (the panel
reads Steam's running app every 2 seconds, also while the QAM is closed). Turned on,
the game gets a copy of the sound playing now, and from then on preset choices and
slider edits apply to that game only. The everyday sound is kept aside and returns when
the game closes; the game's sound returns when it runs again, changed live like a
preset switch. If that switch fails, a message says so and the panel retries; turning
the toggle on again uses the game's saved sound, never overwrites it. Turning the
toggle off goes back to the everyday sound and keeps the game's (`off` in its entry), also for its next runs.
**Forget** under **Presets › Games with their own sound** deletes it. Deleting a preset keeps the sounds of
games that are not running as edited Flat; the sound playing now returns to Flat.
Volume boost, the output and speakers-only bypass are global. Up to 200 games are
kept; they live in `settings.json` (`games`, `scope`, `outside`). After a crash or
reboot DeckyEQ starts with the everyday sound and switches once the panel sees a game.
DeckyEQ 1.0 reads the file without the game sounds, as long as it is under 512 KiB. Exports and imports carry presets only, never game assignments.

`schemas/preset-v2.schema.json` describes the current exchange format. Version 1
files and settings are migrated automatically, retaining all previous values,
saved presets and the active draft. The public DeckyEQ 1.0.0 release uses preset schema version 2; the older
development builds using schema version 1 cannot import the new filter types.
The engine applies
stricter runtime validation as well. Device names, process identifiers, filesystem
paths and runtime preferences are deliberately excluded from shared presets.

### Headroom, limiter and tone

The two tone sliders are additional shelves; their effects add to the ten bands.
The curve shows their combined response, not a measured speaker response.

After the filters, both channels pass DeckyEQ's own stereo stage, a small LADSPA
plugin shipped as `bin/deckyeq_dsp.so` (ARM: `bin/deckyeq_dsp-aarch64.so`; source: `native/deckyeq_dsp.c`). It applies
the **Input level** (minus any automatic headroom) and **Volume boost** (0 to +12 dB),
then **Stereo width** (mid/side: 0% is mono, 100% unchanged, 200% twice the side
signal), all gliding over about 10 ms instead of stepping, and finally a two-band
limiter. A 4th-order Linkwitz-Riley crossover splits off the bass below 150 Hz (the two
bands add up flat; only the phase of the lowest notes turns), and the bass gets its own
limiter 3 dB below the ceiling, so a loud bass note no longer turns down voices and the
rest: with a single limiter a 1 kHz tone ducked by up to 7.8 dB on every bass hit at
+11 dB input, with two bands by under 2.5 dB (the measurement's own floor). A second
limiter on the whole signal then holds every sample at -1 dBFS and catches most peaks
between samples too (its detector looks at the signal 4x oversampled; very bright,
already clipped material can still overshoot between samples by up to about 2.5 dB, so past 0 dBTP). Each limiter looks
1.5 ms ahead, holds for 25 ms so it does not trace each cycle of a low note (half a
cycle at 20 Hz) and releases over 100 ms; together they delay the sound by about 3 ms.
Both always run; below their ceilings they change nothing. Very large boosts limited
this way can sound compressed; automatic headroom prevents that (below). Turning EQ
on starts the filter neutral (flat, 0 dB), then moves it to your settings like any edit: a
lower level before the filters, a higher one only after they are read back; turning it off moves it back to neutral before it ends. WirePlumber linking the filter
in or out of the playback path is therefore inaudible apart from its 3 ms delay.
The volume of the Legion Go 2 speakers is set in hardware after the digital signal,
so a boost that crosses full scale would clip at any volume; the limiter turns such
peaks down smoothly instead. On the device, a +9 dB boosted 70 Hz tone stayed under
the -1 dBFS ceiling with 0.01% THD, where the unlimited signal reached +6.9 dBFS. The
filter graph is therefore stereo: every filter runs once per channel (`band0_l`,
`band0_r`, ...), sharing the same values. Presets and settings store `width` and
`limiter` only when they differ from 100% and on, so DeckyEQ 1.0 still reads
everything that does not use them; files without them get those defaults. DeckyEQ 1.0
refuses a whole settings file in which any preset or the current sound uses them: before
going back to 1.0, set width to 100% everywhere, or export your presets first. (The
`limiter` field of 1.1's earlier builds is still read but no longer used.)

**Volume boost** is a global setting, not part of a preset: the Legion Go 2 plays
quieter under SteamOS than under Windows, whose audio driver adds its own gain and
processing, while SteamOS's hardware mixer tops out at 0 dB. Automatic headroom never
cancels the boost, and the limiter keeps it from clipping. Large boosts on already loud
material are limited hard and can sound compressed. Moving the slider is a live edit
like the EQ sliders; it is saved a second after the last change.

Automatic headroom computes the combined response of all filters (bands and tone
shelves, including resonance from adjustable-Q shelves, at 48 kHz) and lowers the
level only by the part of its peak above +6 dB, so moderate boosts keep full loudness
and the limiter catches their peaks. Boosts in different ranges do not add up (+9 dB
bass and +9 dB treble peak at about +9 dB), while filters stacked on the same frequency
do. A raised **Input level**, the **Volume boost** and stereo widening are never taken
back: they are your deliberate gain, and the limiter keeps them from clipping; a
lowered input level still counts as room. The panel shows the current compensation.
(An earlier 1.1 build also had a mode that made room for every boost, the input level
and widening; it made boosted presets far quieter than no EQ at all and was removed.)
Neither is a loudness normalizer or a guarantee against physical speaker distortion.

Upgrading from 1.0: the Automatic headroom switch is gone and headroom is always automatic.
It now lowers the level only for EQ boosts above 6 dB, so most presets play louder than in 1.0;
presets that had the switch off may play slightly quieter (Go S: about 0.6 dB).
Presets still carry the old `auto_headroom` field for compatibility; it no longer changes the sound.

The runtime lowers the input level before altering filters, writes the filters in
one step (PipeWire resets a filter's state on every write, so steps would only add
clicks), reads them back, and only then raises the input level; the stage glides each level change. The frontend coalesces fast drags; all backend transactions
are serialized. While audio plays, every change is read back from PipeWire before
it is confirmed; a failed or interrupted write makes the next change read the
filter afresh, so a rollback really restores the previous sound. Slider edits
are kept in memory at once and saved to disk about one second after the last
change, and so is a switch to or from a game's own sound. If that save fails, for example
on a full disk, the sound stays and the save is tried again about every 15 seconds. Any
other action saves immediately, and if it cannot, it is undone with a message. Unloading
saves too.

When nothing plays, the filter suspends together with its output and uses no CPU.
A suspended filter keeps reporting its previous controls but stores new ones and
applies them as soon as audio resumes (checked on PipeWire 1.6.8), so edits made
while it is suspended are written without readback and verified by the monitor
once audio flows. The child runs in a clean library environment, without the
loader's bundled libraries.

Each slot contains three native biquads in series; only the selected type has
nonzero gain. The fixed graph has 32 filters per channel (with the two tone
shelves) and the stage. Type changes, also from switching presets, are therefore
live control updates: audio never restarts and never plays without EQ. (One filter
per slot would save about 1% of a core but needs a rebuild for every type change.)
A shelf's Q is capped at 1.4: above it the shelf resonates, so a "cut" boosts near its
corner. Imported presets are capped the same way.
Imported presets keep their frequencies until a band is edited in the panel. PipeWire's single-precision
biquads become unstable below about 6 Hz and just under Nyquist, so values
between 0 and 20 Hz snap to 20 Hz and values between 20 and 24 kHz snap to
20 kHz, including in imported presets and saved settings. Exactly 0 Hz and
24–48 kHz are retained for compatibility with the original Go S file. Their
effect depends on filter type and the session sample rate; a bell at or above
Nyquist has no effect.

### Output switching and cleanup

**Speakers only** is enabled initially. It checks the actual selected
output's active port; a missing/unknown port is bypassed rather than guessed.
Turn it off, and select the headset, USB device or HDMI output, if you deliberately want EQ there. The monitor listens to PulseAudio events (`pactl subscribe`, run with
`LC_ALL=C.UTF-8`): a card change (headphones plugged in) and the first change of the selected
output are handled at once, further changes in a burst about 0.1 seconds after the last one
(a held volume key),
and other changes about 0.15 seconds after a burst settles (at most 1 second); changes
of DeckyEQ's own sink are ignored. Without events it only
re-reads the filter's controls every 15 seconds while EQ is active; if the event
stream is unavailable it falls back to checking every 1.5 seconds.
At boot, until the audio session first answers, the panel shows only
**Connecting to …**. A tool that does not answer (for example `pw-dump` timing out
while a game loads) leaves the filter playing; only a fourth such miss in a row, or a real mismatch, pauses
EQ. If PipeWire restarts under the filter, DeckyEQ builds it again without an error, and
waits quietly if WirePlumber takes a while to link it again. A filter that ends by itself
within 10 seconds of starting shows **The equalizer stopped: …** and is retried with the backoff below.
After a failure, retries wait 8, 16, 32 and then 60 seconds, and a filter that keeps
failing keeps that backoff until it has run for a minute. This is a software polling
guard, not an instantaneous hardware interlock; there can be a short transition
before bypass. `pactl subscribe` and the filter both get a parent-death signal, so
they end with the plugin even if Decky is killed.

Steam's output choice is never overridden, with one exception: if Steam plays to the
**DeckyEQ** node itself, stopping or unloading hands Steam's output back to the selected
output instead of leaving it to WirePlumber, with the volume and mute that were heard.
Unplugging the target, also while the filter is starting, waits for it; reconnecting it
resumes with the saved settings.

Apart from that, turning **Enable EQ** off or unloading the plugin only terminates the
owned filter process, while keeping the preset library.

The plugin never terminates an unrelated process. A pre-existing DeckyEQ sink
that it does not own blocks activation with an explanatory error.

DeckyEQ 1.0 instead held the hardware at 100% behind a virtual output and kept a
recovery journal. A journal left by a 1.0 crash is still settled at startup and
when an output appears: owed volumes are restored when their device and port are
present, a restore the device does not confirm is dropped instead of retried, it
never blocks EQ, and an unreadable journal is
set aside instead of blocking EQ.

## Development

Requires Node.js 24, Python 3.14 (the version Decky Loader 4.0.0 and SteamOS use), rustup,
gcc and gcc-aarch64-linux-gnu (on Windows: WSL with them and python3.14, which `npm run test:backend` and `npm run test:rust` also use
for the Linux tests). The backend is written in Rust (`backend/`); version 1.2.0 was the last
with a Python backend.

```bash
npm ci
npm run typecheck      # frontend types
npm run test:copies    # the files taken from DeckyKit-RS match its tag
npm run test:backend   # native stage and RPC contract tests (on Windows also in WSL)
npm run test:rust      # the backend: format, clippy, tests on Windows and Linux, cargo deny
npm run test:frontend  # UI and lifecycle regressions
npm run build          # compile and check the frontend, build the backend for x86_64 and aarch64
npm run package        # build the native stage, then artifacts/DeckyEQ-<version>.zip
```

`npm run check` runs all of these in order. The ZIP and its SHA-256 sidecar land in
`artifacts/`; install the result through Decky's **Install Plugin from ZIP**. Tests use a
simulated audio backend; device checks are recorded in [VALIDATION.md](VALIDATION.md).
`npm run dev` starts a browser preview of the panel with simulated audio and update responses;
it does not process audio or contact GitHub.

The build checks
the bundle (nothing imported, only shipped sources such
as `src/` in it, so the browser preview never is). The build, check and
package scripts come from [DeckyKit-RS](https://github.com/Rayekkk/DeckyKit-RS), which all my
plugins share. `npm run package` builds the native stage, verifies versions, the CHANGELOG, flags, the files listed
in `package.json` → `decky.files` and that git tracks every file in a listed folder,
then writes a deterministic ZIP and its SHA-256 sidecar to `artifacts/` and reads
the ZIP back byte for byte. It refuses a `dist/` older than `src/`.

Shared limits (band frequencies, value ranges, the boost cap) live in
`deckyeq/limits.json` and are read by the backend, the panel and the native stage's test.
`tests/fixtures/` holds data from the backend that the frontend tests replay: a real
status snapshot and headroom/frequency parity vectors (written by 1.2.0, the last
Python version); the backend's tests check that it still gives exactly these.
`npm run typecheck` checks the tests' types too. `tests/diff/` compares the backend
with 1.2.0 call by call (see its README).

### Code layout

- `backend/src/model.rs`: preset schema, bounds, serialization and library operations.
- `backend/src/storage.rs`: settings on `dk::fs` (atomic, last-good copy) and bounded file exchange.
- `backend/src/graph.rs`: one fixed native PipeWire graph, named live controls and the headroom.
- `backend/src/runtime.rs`: smart filter process ownership and verified control writes.
- `backend/src/service.rs`: serialized transactions, rollback, monitoring and RPC state.
- `backend/src/plugin.rs`: the start and the end of the plugin, never as root.
- `backend/src/main.rs`: the RPC methods.
- `backend/src/names.rs`: which preset and game names are taken, and the file name made from one.
- `backend/src/failure.rs`: the failures the service tells apart, and what the panel shows of an error.
- `main.py`: DeckyKit-RS's shim, which runs the backend program on Decky Loader.
- `src/controller.ts`: one frontend write queue retained across QAM remounts.
- `src/App.tsx`: the panel's pages, preset management and the full-screen editor dialog.
- `src/shared.tsx`: styles, icons, rows and dialogs the pages share.
- `src/editor.tsx`: the curve graph (touch and controller editing).
- `src/pairs.ts`: five-slider pairs and the per-device five-slider preference.
- [DeckyKit-RS](https://github.com/Rayekkk/DeckyKit-RS), one tag for Rust, the panel and CI:
  the crate `deckykit` (files, processes, network, RPC answers, updates, the plugin protocol)
  and `@rayek/deckykit` (the About page, the updater, shared rows and the curve graph).

### Releases

Pushing a tag `X.Y.Z` (no `v`) that matches `plugin.json` and CHANGELOG's top section
runs `.github/workflows/release.yml`, which calls DeckyKit-RS's release workflow:
the build job installs dependencies without their install scripts, runs the full
check without write access, and the publish job attests the ZIP's build
provenance and creates a **draft** release. Publish the draft by hand after the
hardware checks in VALIDATION.md; the in-plugin updater only sees published
releases.

## Credits

- [GAZuOOT's Legion Go S audio preset](https://www.reddit.com/r/LegionGo/comments/1m7632y/legion_go_s_steam_os_audio_fix_pipewire_eq/) - the community preset included as **Legion Go S**
- [PipeWire](https://pipewire.org) and WirePlumber - the audio graph, built-in filters and smart filters
- [Decky Loader](https://github.com/SteamDeckHomebrew/decky-loader) and [Decky UI](https://github.com/SteamDeckHomebrew/decky-frontend-lib) - the plugin platform and native controls

DeckyEQ is an independent project and is not affiliated with Lenovo. Component licenses are
recorded in [NOTICE](../NOTICE). The bundled `@decky/api` is LGPL-2.1; its license and source ship in
the plugin ZIP.
