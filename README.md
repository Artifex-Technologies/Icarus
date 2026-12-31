<p align="center"><img src="packaging/icons/128x128/icarus.png" width="112" alt="Icarus icon"></p>

<h1 align="center">Icarus</h1>

<p align="center">Reads what your vehicle's computers know, tells you in plain words what is wrong, and shows how its tune works.<br>
Free, for Linux, with an ordinary OBD-II adapter.</p>

<p align="center">
  <a href="#start-here">Start here</a> ·
  <a href="docs/COMMANDS.md">Every command</a> ·
  <a href="docs/WINDOW.md">The window</a> ·
  <a href="docs/INSTALL.md">Install or build it</a>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MPL--2.0-blue.svg" alt="License"></a>
</p>

<p align="center"><img src="docs/screenshots/live.png" width="860" alt="Live data: engine speed, coolant temperature and fuel trims as cards, each with its last minutes"></p>

I'm building Icarus to learn vehicle electronics hands-on while I build off-road vehicles, and to make it work with any car. The
pictures are of its simulated truck: nothing from a real vehicle is ever in this repository.

## Start here

| You want to | Do this |
| --- | --- |
| Install it | Agora, under Utilities, or `sudo pacman -S icarus-git` on Labyrinth OS ([other ways](docs/INSTALL.md)) |
| Try it with no car | open Icarus and pick the adapter `sim`, a simulated truck |
| Know why the light is on | plug in an adapter, then **Scan my vehicle** on the Vehicle page |
| Look at a friend's car and keep nothing | `icarus obd report --adapter A --guest --out report.html` |
| Check your adapter and setup | `icarus doctor` |

It works with ELM327 and OBDLink adapters (USB, Bluetooth, Wi-Fi), Linux CAN interfaces, and some J2534 cables:
[which cable a job needs](docs/WINDOW.md#which-cable-a-job-needs).

## What it does

- **Trouble codes in plain words.** From every module that answers, with what to check first and how soon.
- **Live data and drives.** Values as cards, recordings, and two drives compared.
- **More than standard OBD-II.** Hybrid batteries, transmissions, tire pressures and more, for many makes, with
  [OBDb](https://github.com/OBDb)'s data.
- **A garage.** Each vehicle's codes, fuel, maintenance, tires and gears, and a switch that makes a vehicle Read-Only.
- **Tests and settings.** Run a part for as long as you hold the button; change a module's setting, with the old value kept.
- **Maps.** Open a tune with its definition, compare it, edit it, and save it as a new file.

<p align="center"><img src="docs/screenshots/modules.png" width="860" alt="Modules: each module with its part number, software and codes in plain words; the engine computer shown"></p>
<p align="center"><sub>Each module's identity and codes, with where to start looking.</sub></p>

<p align="center"><img src="docs/screenshots/tuning.png" width="860" alt="Tuning: live values beside a spark map, the cell in use outlined"></p>
<p align="center"><sub>Live values beside a map, with the cell the engine is using marked.</sub></p>

## What works, and what is not proven yet

- **Reading:** works on real vehicles, so far mostly on one Toyota. Many other makes are written from public sources and tried on
  simulated cars only.
- **Tests and module settings:** the ones Icarus ships are tried on simulated vehicles.
- **Writing a tune to a vehicle:** Icarus does not do it. It comes only after a full backup and a bench computer
  ([the rules](docs/DESIGN.md)).
- **Windows:** nothing to download yet. It builds and passes its tests there; no real adapter has been tried on it.

## What it will not do

- **No emissions deletes:** no recipes, presets or one-click features. A map of emissions equipment warns before an edit is saved.
- **No immobilizer bypass, and no odometer changes.**
- **Nothing is written to an airbag or key module.** Icarus reads what they are, and their codes where they give them.
- **A vehicle set to Read-Only stays so**, whatever page or command asks.

A write to a vehicle is never free of risk, so each one has its own checks and asks first. [The limits in full](docs/LIMITS.md).

## More

| | |
| --- | --- |
| What is wrong with it | [Codes and health](docs/CODES.md), [battery and charging](docs/BATTERY.md) |
| Your vehicles | [The garage](docs/GARAGE.md): folders, Read-Only, guests, fuel, maintenance, tires and gears |
| Recordings | [Drives](docs/DRIVES.md): comparing, a rough dyno, GPS |
| Changing something | [Tests, services and settings](docs/TESTS.md), [maps and tuning files](docs/MAPS.md) |
| Beyond the standard values | [Each module's own values](docs/MODULE-DATA.md), [the bus](docs/BUS.md), [captures](docs/CAPTURES.md) |
| Cables | [Interfaces](docs/INTERFACES.md) |
| For other programs | [Sarina and other assistants](docs/ASSISTANTS.md), [contracts](docs/CONTRACTS.md) |
| How it is built | [Design](docs/DESIGN.md), [recovery](docs/RECOVERY.md), [an EGR test stand](docs/EGR-STAND.md) |
| Whose ideas it uses | [References](docs/REFERENCES.md) |

<details>
<summary><b>The Artifex Ecosystem</b></summary>

| Repository | What it is |
| --- | --- |
| [Labyrinth_OS](https://github.com/Artifex-Technologies/Labyrinth_OS) | privacy- and security-first Linux distribution (CachyOS-based), made for gaming too |
| [LykanOS](https://github.com/Artifex-Technologies/LykanOS) | the security edition, built on the same desktop and tools |
| [Yggdrasil](https://github.com/Artifex-Technologies/Yggdrasil) | the desktop environment both systems use (panel, Settings, Agora, Minos, the compositor) |
| [Sarina](https://github.com/Artifex-Technologies/Sarina) | optional local AI assistant that runs on this computer |
| [Heimdall](https://github.com/Artifex-Technologies/Heimdall) | the security agent: watches the computer, its network and Sarina |
| [Limbo](https://github.com/Artifex-Technologies/Limbo) | disposable sandboxes for apps, Windows programs and untrusted files |
| [Kairos](https://github.com/Artifex-Technologies/Kairos) | frame generation for games (a Vulkan layer) |
| [Argus_App](https://github.com/Artifex-Technologies/Argus_App) | desktop console for the Flipper Zero (a qFlipper fork) |
| [Argus_Firmware](https://github.com/Artifex-Technologies/Argus_Firmware) | Flipper Zero firmware fork |
| [Daedalus_CAD](https://github.com/Artifex-Technologies/Daedalus_CAD) | 3D modelling and CAD (SketchUp-style) |
| [Icarus](https://github.com/Artifex-Technologies/Icarus) | **this repository**: vehicle diagnostics and tuning |

</details>
