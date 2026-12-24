<p><img src="docs/banner.png" alt="DeckyEQ: 10-band equalizer for SteamOS" width="100%"></p>

<div align="center">

[![Release](https://img.shields.io/github/v/release/Rayekkk/DeckyEQ?label=release&style=flat-square&logoColor=white&logo=github&color=C2410C)](https://github.com/Rayekkk/DeckyEQ/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/Rayekkk/DeckyEQ/total?label=downloads&style=flat-square&logoColor=white&color=15803D&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCIgZmlsbD0iI2ZmZiI%2BPHBhdGggZD0iTTkgMmg2djhoNWwtOCA4LTgtOGg1ek0zIDIwaDE4djJIM3oiLz48L3N2Zz4%3D)](https://github.com/Rayekkk/DeckyEQ/releases)
[![Last commit](https://img.shields.io/github/last-commit/Rayekkk/DeckyEQ?label=last%20commit&style=flat-square&logoColor=white&logo=git&color=0969DA)](https://github.com/Rayekkk/DeckyEQ/commits/main)
[![License](https://img.shields.io/github/license/Rayekkk/DeckyEQ?label=license&style=flat-square&logoColor=white&logo=opensourceinitiative&color=9A6700)](LICENSE)<br>
[![Tested on](https://img.shields.io/badge/tested_on-Legion_Go_2_%7C_Odin_3-6E40C9?style=flat-square&logoColor=white)](#requirements)
[![SteamOS 3.7 or newer](https://img.shields.io/badge/SteamOS-3.7%2B-0E7490?style=flat-square&logoColor=white&logo=steam)](#requirements)

**A live 10-band equalizer for SteamOS handhelds, in the Steam overlay.** It works on everything your console plays, while you listen. The volume slider, the volume buttons and Steam's output choice keep working as before.

[Features](#features) · [Requirements](#requirements) · [Installation](#installation) · [Quick start](#quick-start) · [Common problems](#common-problems) · [Documentation](#documentation)

</div>

<p><img src="docs/screenshots/curve-editor.png" alt="Full-screen curve editor with the preset list and ten bands" width="100%"></p>

<table>
<tr>
<td align="center" width="25%"><a href="docs/screenshots/overview.png"><img src="docs/screenshots/overview.png" alt="Main screen with status card, Enable EQ, Volume boost, Preset and the curve"></a><br><a href="docs/GUIDE.md#main-screen">Main screen</a></td>
<td align="center" width="25%"><a href="docs/screenshots/equalizer.png"><img src="docs/screenshots/equalizer.png" alt="Equalizer page with the ten band sliders"></a><br><a href="docs/GUIDE.md#equalizer">Equalizer</a></td>
<td align="center" width="25%"><a href="docs/screenshots/tone-more.png"><img src="docs/screenshots/tone-more.png" alt="Bass, Treble and Stereo width sliders"></a><br><a href="docs/GUIDE.md#main-screen">Bass, treble and width</a></td>
<td align="center" width="25%"><a href="docs/screenshots/presets.png"><img src="docs/screenshots/presets.png" alt="Presets page with the Legion Go 2 preset"></a><br><a href="docs/GUIDE.md#presets">Presets</a></td>
</tr>
</table>

## Features

| Feature | What you can do |
|---|---|
| **[Curve editor](docs/GUIDE.md#curve-editor)** | Drag the dots of the curve with your finger or the controller, in the menu or full screen |
| **[Equalizer](docs/GUIDE.md#equalizer)** | Set ten bands from deep bass to treble, or use **Five sliders** that each move two neighbouring bands |
| **[Quick controls](docs/GUIDE.md#main-screen)** | Set **Bass**, **Treble** and **Stereo width**, and raise the level with **Volume boost** by up to 12 dB |
| **[Presets](docs/GUIDE.md#presets)** | Start from five built-in sounds, save up to 64 of your own, and import or export them as files |
| **[Per-game sound](docs/GUIDE.md#per-game-sound)** | Give a game its own sound that comes back whenever it runs |
| **[Output](docs/GUIDE.md#output)** | Choose the output that gets EQ. **Speakers only** leaves headphones, HDMI and Bluetooth untouched |

It uses the audio system already in SteamOS (PipeWire), so there is nothing extra to install, and your edits are kept
when you close the menu or restart Decky.

**Safety:** a limiter always holds the output at -1 dBFS, so a boost turns loud peaks down instead of crackling. It
prevents clipping, not speaker overload at high volume. If the filter stops, playback goes on directly at your volume,
and uninstalling brings the sound back to normal at the same volume.

## Requirements

| Requirement | Details |
|---|---|
| **Device** | A SteamOS handheld. Tested on the **Legion Go 2** and, only by measuring, the **Odin 3** (Armada) |
| **System** | SteamOS 3.7 or newer, in Gaming Mode, tested on 3.9.10; also Armada 20261224 |
| **Plugin loader** | The newest stable [Decky Loader](https://decky.xyz) |
| **Extra packages** | None, and no root access |

Processors: x86_64 and ARM (aarch64). Not checked on a device yet: the 3.5 mm jack, Bluetooth, HDMI, and how the Odin 3 sounds with EQ.

## Installation

### From Rayek's store (recommended)

1. In Gaming Mode, open **Quick Access Menu → Decky → Settings → General**.
2. Set **Store channel** to **Custom** and paste this address:

   ```
   https://decky.rayek.workers.dev
   ```

3. Open Decky's **Store** tab and install **DeckyEQ**.

Plugins from the official store stay installed, but get no update offers while this channel is selected. To go back, set **Store channel** to **Default**.

### From a ZIP file

1. Download `DeckyEQ-<version>.zip` from [Releases](https://github.com/Rayekkk/DeckyEQ/releases/latest).
2. In **Decky → Settings → General**, turn on **Developer mode**.
3. Open **Developer**, choose **Install Plugin from ZIP** and select the file.

### Updating and uninstalling

- **Update:** open **About → Check for updates** in DeckyEQ and choose **Update to &lt;version&gt;**. Nothing is installed without your confirmation.
- **Uninstall:** remove DeckyEQ in **Decky Settings → Plugins**. Your sound goes back to normal at the same volume. Your settings and saved presets stay in `~/homebrew/settings/DeckyEQ/`, exported presets in `~/Documents/DeckyEQ/`.

## Quick start

1. Open DeckyEQ and turn on **Enable EQ**.
2. Pick a **Preset**. On a Legion Go 2, start with **Legion Go 2**; elsewhere try **Clear voices** or **More bass**.
3. Play something you know well and adjust **Bass**, **Treble** or the dots on the curve.
4. Choose **Save** to keep your sound. For a built-in preset it is **Save as new…**.

## Common problems

| What you see | What to do |
|---|---|
| **Standby** | Steam plays to another output. Choose that one under **Output** if you want EQ there |
| **Bypassed** | **Speakers only** is on and headphones are plugged in. Turn it off to use EQ there |
| The sound is too quiet | Raise **Volume boost** or **Input level** |
| The sound is squashed or pumps | Lower **Volume boost** or **Input level** |

More answers are in the [full guide](docs/GUIDE.md#troubleshooting). Still stuck? [Open an issue](https://github.com/Rayekkk/DeckyEQ/issues) with your device, SteamOS version and plugin version.

## Documentation

- [Guide](docs/GUIDE.md): every screen and option, [troubleshooting](docs/GUIDE.md#troubleshooting) and
  [what was tested](docs/GUIDE.md#what-was-tested)
- [Updates](docs/GUIDE.md#updates): how releases are checked, and [updating from 1.0](docs/GUIDE.md#updating-from-10)
- [How it works](docs/GUIDE.md#how-it-works): the smart filter, the limiter and headroom
- [Reference](docs/GUIDE.md#reference): filter ranges, preset files and output recovery; [code layout](docs/GUIDE.md#code-layout)
- [Validation record](docs/VALIDATION.md): device checks and measurements for each version;
  [Legion Go S preset](docs/GO_S_PRESET.md): where the community preset comes from and how it was checked;
  [changelog](CHANGELOG.md)
- [Building from source](docs/GUIDE.md#development)

## AI disclosure

Most of this code was written by AI. What I tested, and what I haven't, is listed under [Requirements](#requirements), and every release is in the [changelog](CHANGELOG.md). I'm an IT engineer, I know what this code does, and I run it on my own hardware. Bugs are on me, not the AI.

## About this project

Released under [GPL-3.0-or-later](LICENSE) with [additional terms](ADDITIONAL-TERMS.md). The logo and banner are not covered by it, see [NOTICE](NOTICE), which also lists the licenses of other code. Thanks to the [people and projects](docs/GUIDE.md#credits) it builds on. Not affiliated with Lenovo.
