# Installing and setting up

Getting Icarus, checking the adapter works, building it from source, and how it is laid out. Back to the [README](../README.md).

A vehicle tuning, learning and diagnostics tool for Linux: engine, transmission and other control modules (ECU, ECM, PCM,
TCM). Part of the Artifex ecosystem (Labyrinth OS, Yggdrasil, Heimdall, Sarina, Daedalus...). Nothing from a real vehicle is
ever in this repository: no VIN, ECU image, calibration or log (the VINs in the tests are made up).

## Install

Icarus is in Agora (Labyrinth OS's app store, under Utilities), or from Labyrinth's package repository:

```sh
sudo pacman -S icarus-git
```

The package (its recipe is Labyrinth_OS `packages/pkgbuilds/icarus-git`) builds this repository, runs `cargo test
--workspace`, and installs `icarus` and `icarus-app` in `/usr/bin`, Icarus in the app menu with its icon, and the tuner
access rules (`packaging/70-icarus-tuners.rules`, in `/usr/lib/udev/rules.d`). Updates come with the system's, through Agora
or pacman.

To try a checkout without the package:

```sh
bash scripts/install-local.sh            # builds, puts icarus and icarus-app in ~/.local/bin, Icarus in the app menu
bash scripts/install-local.sh --remove   # takes that out again (do this before installing the package: ~/.local/bin comes first)
```

## Checking your setup

`icarus doctor` (or Check my setup on the window's Settings page) looks over this computer in one go, so a setup problem
is found before it stops a drive, not one at a time by hand. Each check gets a verdict (`ok`, `note`, `check` or `fix`) and,
when something is to be done, what to do:

| Check | What it looks at |
| --- | --- |
| Adapters | the tuners and cables plugged in (as `icarus devices` lists them) and the serial ports, each yours to open or not |
| Serial ports' group | whether I am in the group that owns them (uucp on Arch), only added and not yet logged in again, or not at all |
| udev rule | `70-icarus-tuners.rules` in `/etc/udev/rules.d` or the package's `/usr/lib/udev/rules.d`, and whether it is this build's |
| Bluetooth | a controller, not blocked (rfkill), bluetoothd running, bluetoothctl there, the controller on |
| Bluetooth adapter | an OBD adapter (an OBDLink MX+ and the like, by its name) paired, trusted, connected now |
| rfcomm | any `/dev/rfcomm` port bound (none is needed: `bt:ADDRESS` reaches the adapter directly) |
| Who has an adapter | a serial port another program has open, named (an Icarus window, a recording...), and the Icarus programs running |
| Notices and tones | notify-send, and a player for a recording's tones (pw-play or paplay with the sound theme, or canberra) |
| Version | the installed icarus-git against this build, this program and the `icarus` on the PATH |
| Units | what the window shows (its Settings, or the locale) |
| Read-Only list | the vehicles switched to Read-Only, by their names (never their VINs), and `ICARUS_READ_ONLY` |
| Files | where the settings, the action log, the garage, the recordings and the reports are |

```sh
icarus doctor                       # everything above; ends with an error when something is to fix
icarus doctor --adapter bt:AA:BB:CC:DD:EE:FF
                                    # and the adapter itself: its ID (ATI), an STN's chip and device line (STI, STDI),
                                    # the serial speed it answered at and the voltage at the port
```

It changes nothing: no sudo, no group changes, no installs, no pairing or binding, and it stops no program. What to do is
advice for me to follow ("sudo usermod -aG uucp $USER, then log in again"). It runs only commands that read
(`bluetoothctl devices Paired`, `info` and `show`, `rfcomm` with nothing after it, `pacman -Q icarus-git`), and gives each
a few seconds. `--adapter` is asked only when given (never `ICARUS_ADAPTER`'s default), speaks only to the adapter (a reset,
then ATI, STI, STDI and ATRV: no protocol is set and nothing goes onto the vehicle's bus), and is refused while a recording
or another program may have that adapter: an `icarus record` on it, another program holding its port, or the recording
lock held at all (the window's Record drive and `icarus obd live --csv` hold it, over Bluetooth and Wi-Fi too; the
simulated vehicle is never kept off). A MAC address shows its maker's half only (`00:04:3E:**:**:**`), a VIN its
serial part masked, an MX+'s serial digits in its name as `*`, and a device's serial number is never read. A program of
another user (ModemManager, gpsd) cannot be seen holding a port, and a port's exclusive mark shows only to a program that
opens it, which the doctor does not.

One thing the doctor changes, and only when I ask for it by name: an adapter's stored protocol.

```sh
icarus doctor --adapter /dev/ttyUSB0 --reset-protocol
                                    # sends ATSP00 and says exactly what the adapter answered
```

It is for after this build too, not only after older ones. Earlier builds set the protocol with `ATSP n` for a bus
watch and on the way back from Ford's MS-CAN, and the ELM327 data sheet says `SP h` saves the protocol "as the new
default", with no automatic search after that. Icarus now tries a protocol with `ATTP` instead, which makes no write of
its own. But with the adapter's memory function on (`AT M1`, or its pin 5 high at power-up; an OBDLink has it on by
default), the data sheet says a tried protocol that proves valid is stored as the new default all the same, and so is a
protocol the automatic search finds. So today's `ATTP6` that gets an answer can leave protocol 6 stored: the search for
a vehicle on OBD over UDS, the way back from MS-CAN, a bus watch and the bench check all try it. A program that does not
set the protocol itself then finds the adapter fixed on 6, with no search for another (Icarus sends `ATSP0` at every
connection, so it is not caught by it); `--reset-protocol` puts the search back.
Icarus never sends `ATM0` to turn memory off: the ELM327 data sheet makes the setting last only until a reset, but the
OBDLink reference does not say whether an OBDLink keeps it, and it must not stay behind for other programs. `ATSP00` is
the data sheet's "erase the Stored Protocol": since the
ELM327's v1.3, `SP 0` sets automatic without writing its memory, and "if you really want to change what is stored in the
internal EEPROM, you must now use the new AT SP 00 command". It is an adapter setting, not a vehicle write: nothing goes
to the vehicle, and none needs to be connected (an OBDLink EX or MX+ still takes its power from the OBD port). An answer
of `OK` means it took it; `?` means the adapter does not know the command (an ELM327 before v1.3, or a clone), and its
stored protocol is as it was. The OBDLink reference (FRPM) says `ATSP00` clears an OBDLink's saved protocol the same
way; that is not yet seen on a real OBDLink, and the answer says so. It is refused, with nothing sent, for anything
but an ELM327 or STN adapter (a CAN interface, an SLCAN adapter, a J2534 cable such as the OpenPort, a capture played back), for a device set to listen only,
in a read-only session (`--read-only`, `ICARUS_READ_ONLY`, a guest session: those are about changes to a vehicle, and
this is the adapter's memory, so keeping to them here is Icarus's own conservative choice), and while a recording or
another program may have the adapter, as for `--adapter` above. The simulated adapter (`--adapter sim`) takes it too, and is said to be a stand-in.

## Build

```sh
cargo test --workspace
cargo build --release      # target/release/icarus
```

Rust (stable), Linux. Dependencies: `roxmltree` (XML) and `libc`. The window's tests drive its pages in-process with
`egui_kittest` (a test-only dependency): they need no display and no GPU.

## Layout

| Crate | What |
| --- | --- |
| `crates/icarus-core` | ROM images (original + edited, diff), definitions (tables, values, switches), formulas, table lookups (linear between breakpoints, the cell in use), the TunerPro `.xdf`, ASAM `.a2l` and EcuFlash and RomRaider `.xml` readers and the `.xdf` writer; module-data definitions, their decoder, the OBDb importer and the capture importers (Bluetooth logs, bus logs); ISO-TP |
| `crates/icarus-obd` | adapters (USB, Bluetooth, Wi-Fi, simulated), the ELM327/STN language, Linux CAN interfaces with Icarus's own ISO-TP, the standard OBD-II services |
| `crates/icarus` | the `icarus` command |
| `crates/icarus-app` | the window (egui, Yggdrasil's look from yggdrasil-ui); a worker thread owns the adapter |

## Version

`VERSION` is Icarus's own version (1.2.0 since 2026-12-30; 1.1.0 came on 2026-12-16 and 1.0.0, its first numbered release, on 2026-11-11); its package is `icarus-git` `VERSION-<build number>`. How the numbers work and how to make a release: [Labyrinth_OS docs/VERSIONING.md](https://github.com/Artifex-Technologies/Labyrinth_OS/blob/main/docs/VERSIONING.md).
