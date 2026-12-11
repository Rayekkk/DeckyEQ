<p><img src="docs/banner.png" alt="DeckyEQ: 10-band equalizer for SteamOS" width="100%"></p>

<div align="center">

[![Release](https://img.shields.io/github/v/release/Rayekkk/DeckyEQ?label=release&style=flat-square&logoColor=white&logo=github&color=C2410C)](https://github.com/Rayekkk/DeckyEQ/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/Rayekkk/DeckyEQ/total?label=downloads&style=flat-square&logoColor=white&color=15803D&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCIgZmlsbD0iI2ZmZiI%2BPHBhdGggZD0iTTkgMmg2djhoNWwtOCA4LTgtOGg1ek0zIDIwaDE4djJIM3oiLz48L3N2Zz4%3D)](https://github.com/Rayekkk/DeckyEQ/releases)
[![Last commit](https://img.shields.io/github/last-commit/Rayekkk/DeckyEQ?label=last%20commit&style=flat-square&logoColor=white&logo=git&color=0969DA)](https://github.com/Rayekkk/DeckyEQ/commits/main)
[![License](https://img.shields.io/github/license/Rayekkk/DeckyEQ?label=license&style=flat-square&logoColor=white&logo=opensourceinitiative&color=9A6700)](LICENSE)<br>
[![Tested on](https://img.shields.io/badge/tested_on-Legion_Go_2-6E40C9?style=flat-square&logoColor=white&logo=lenovo)](#requirements)
[![SteamOS 3.7 or newer](https://img.shields.io/badge/SteamOS-3.7%2B-0E7490?style=flat-square&logoColor=white&logo=steam)](#requirements)

**A live 10-band equalizer for SteamOS handhelds, in the Steam overlay.** It works on everything your console plays, while you listen. The volume slider, the volume buttons and Steam's output choice keep working as before.

[Features](#features) · [Requirements](#requirements) · [Installation](#installation) · [Quick start](#quick-start) · [Common problems](#common-problems) · **[Full guide](docs/GUIDE.md)**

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

- **[Curve editor](docs/GUIDE.md#curve-editor):** drag the dots with your finger or the controller, in the menu or full screen.
- **[Ten bands or five sliders](docs/GUIDE.md#equalizer):** from deep bass to treble, as detailed as you like.
- **[Quick controls](docs/GUIDE.md#main-screen):** bass, treble, stereo width and a volume boost of up to 12 dB.
- **[Presets](docs/GUIDE.md#presets):** five built in, up to 64 of your own, with import and export.
- **[A sound per game](docs/GUIDE.md#per-game-sound):** it comes back whenever that game runs.
- **[Speakers only](docs/GUIDE.md#output):** leaves headphones, HDMI and Bluetooth untouched.

A limiter always guards the output, so a boost turns loud peaks down smoothly instead of crackling.

## Requirements

| Requirement | Details |
|---|---|
| **Device** | A SteamOS handheld. Tested on the **Legion Go 2** only |
| **System** | SteamOS 3.7 or newer, in Gaming Mode |
| **Plugin loader** | [Decky Loader](https://decky.xyz) |
| **Extra packages** | None, and no root access |

Not checked on the device yet: headphones and Bluetooth.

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
- **Uninstall:** remove DeckyEQ in **Decky Settings → Plugins**. Your sound goes back to normal at the same volume. Exported presets in `~/Documents/DeckyEQ/` stay.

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

## AI disclosure

Most of this code was written by AI. What I tested, and what I haven't, is listed under [Requirements](#requirements), and every release is in the [changelog](CHANGELOG.md). I'm an IT engineer, I know what this code does, and I run it on my own hardware. Bugs are on me, not the AI.

## About this project

Released under the [BSD 3-Clause](LICENSE) license. Thanks to the [people and projects](docs/GUIDE.md#credits) it builds on. Not affiliated with Lenovo.
