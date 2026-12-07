# Tuners and interfaces that ship Windows-only software

What each device is on the wire, what its maker's software does with it, and how Icarus can reach it from Linux. Learned by
reading the makers' installers as data (never running them on the host) and by watching their programs inside a Limbo guest
(Limbo's USB passthrough, 2026-11-08). Clean-room: what is written here is behaviour seen from outside (USB IDs, file types,
exported function names, traffic), never the makers' code; their encrypted files stay encrypted.

## Which makers' programs can run under Wine in a Limbo guest

What decides it is how the program reaches its device. A serial port works (Wine maps `COM` ports to `/dev/ttyUSB*`), and
so can WinUSB or libusb-style access through Wine's own USB layer. A maker's own Windows kernel driver never works: Wine
loads no Windows kernel drivers. So far: SCT's Device Updater uses Jungo WinDriver (no); VF Tuner's WiFlash is a CP210x
serial port (likely yes); COBB's AccessPort Manager uses libusb-win32 or WinUSB (maybe); HP Tuners' MPVI uses FTDI's D2XX
(its kernel driver: no, unless a D2XX shim over Linux's own access is used). Where Wine cannot, a Windows guest can.

## The way in

1. **Read the installer as data** in a quarantine folder: what kind of installer, who signed it, which drivers (their `.inf`
   files name the USB IDs and say which Windows USB stack is used), which libraries.
2. **Run the maker's program only inside Limbo**: a disposable Linux guest with Wine, or a Windows guest when the program
   needs its own kernel driver (Wine loads none), the device passed through by its USB ID (listed in
   `/etc/limbo/host-policy.json` `usb_allow`; approved per session with `sudo limbo passthrough approve`, or for good with
   `usb_standing`, as the SCT X4 is).
3. **Record the conversation on the host**: `sudo limbo capture --seconds N GUEST.json OUT.pcap` writes that device's
   traffic only (nothing else on its USB bus) to a file Wireshark opens; the guest's USB traffic passes through the
   host's USB stack.
4. **Write Icarus's own driver** from what was seen, read-only commands first, each command on an allow-list.

The udev rule `packaging/70-icarus-tuners.rules` lets the person at the computer open these devices (no root), and tells
ModemManager the OpenPort's ttyACM port is not a modem (`ID_MM_DEVICE_IGNORE`), so it never probes the cable with AT
commands. A serial port Icarus opens is its own until it lets go: a second program on the same cable is refused, by name.

## Recognised now (`icarus devices`)

| Device | USB ID | On the wire | Linux | Source |
| --- | --- | --- | --- | --- |
| SCT X4 (7015) "MB103" | `5059:4040` | vendor bulk | raw USB | seen plugged in; SCT's installer |
| SCT / Derive newer devices | `5059:4080` | WinUSB | raw USB | Derive's driver `.inf` |
| COBB AccessPORT 2.0 / 2.0B | `1a84:0120` / `0121` | libusb-win32 or WinUSB | raw USB (COBB's macOS app uses libusb) | AccessPort Manager's driver `.inf` |
| COBB USB to OBD cable (FTDI) | `1a84:0210` | WinUSB | raw USB | same |
| COBB USB to OBD cable (Atmel) | `1a84:0211`, `0213` | WinUSB | raw USB | same |
| COBB USB to OBD cable (SS) | `1a84:0212` | FTDI chip, COBB's ID | raw USB | COBB's FTDI `.inf` |
| HP Tuners MPVI (channels A, B) | `0403:d018` | FTDI FT2232, HP Tuners' ID | raw USB (FTDI's D2XX on Windows; `ftdi_sio` does not know the ID) | HP Tuners' FTDI driver pack 2.08.28 |
| HP Tuners CDV | `0403:d019` | FTDI, HP Tuners' ID | raw USB | same |
| HP Tuners MPVI2, MPVI Pro, MPVI3, MPVI4 | not in the installers | named in VCM Suite / VCM Live | to read when one is plugged in | VCM Suite 2024, VCM Live beta |
| VF Tuner WiFlash | `10c4:ea60` (generic CP210x) | ESP32 behind CP210x serial; Wi-Fi 192.168.4.1 | serial (`cp210x`) | VF Tuner 4.5 |
| Tactrix OpenPort 2.0 | `0403:cc4d` | CDC ACM serial, its own J2534 command language | serial (`cdc_acm`, `/dev/ttyACM*`) | the j2534 library for Linux (BSD); not yet seen here |
| Tactrix OpenPort 1.3 (Mitsubishi, Subaru, Universal) | `0403:cc48`, `0403:cc49`, `0403:cc4a` | FTDI, Tactrix's IDs; K-line, no CAN | serial (`ftdi_sio`, `/dev/ttyUSB*`): recognized; Icarus has no driver for it, and refuses its port when it is named as an adapter | the kernel's `ftdi_sio_ids.h` |
| FTDI and CP210x cables (ELM327, OBDLink SX/EX) | `0403:6001`, `0403:6015`, `10c4:ea60` | serial | serial | standard IDs |
| CH340/CH341 cables (many ELM327 clones) | `1a86:7523`, `1a86:5523` | serial | serial (`ch341`) | the kernel's `ch341.c` |
| PL2303 cables | `067b:2303`, `067b:23a3` (PL2303GC) | serial | serial (`pl2303`) | the kernel's `pl2303.h` |

`icarus devices` lists what of this is plugged in and whether this user may open it, and if not, what to do (the udev
rule in `packaging/70-icarus-tuners.rules` gives the person at the seat each of these but FTDI's own `0403:6001`, a
`0403:6015` that is not an OBDLink, and the CH340/CH341 and PL2303 chips, all on too many other devices; the
icarus-git package installs it, and `bash scripts/install-local.sh --udev` does for a checkout). For those, or with the
rule installed already, a serial port opens to the uucp group: `sudo usermod -aG uucp $USER`, then log in again. A bare
CH340, PL2303, FT232R or CP210x is listed and opened only when I name or pick it (`--adapter /dev/ttyUSB0`): the same
chips are in many devices that are no OBD adapter. It also lists the paired Bluetooth devices whose names name an OBD
adapter, and says which adapters are maker-locked: ThinkDiag/ThinkCar, BlueDriver and Launch's (X431, EasyDiag, golo,
DBScar) are made for their makers' own apps, and Icarus cannot use them. Only a DBScar is known by its paired name (its
serial number, as Launch's manual gives it); a failed connection to one says what it is. It sends nothing to any device.
Of these, Icarus speaks one device's own protocol so far: the OpenPort 2.0's (below).

Each adapter whose lines Icarus knows (the OBDLink MX+ and EX, ELM327 cables over USB, Bluetooth and Wi-Fi, the OpenPort
2.0 and 1.3, the Mongoose, a SocketCAN interface, an SLCAN adapter) has a capability record (`devices::Capability`):
`icarus devices` says it beside each device plugged in (a bare USB-serial chip only when its product string names an
OBD adapter: the same chips are in many other devices), and `icarus cables [VEHICLE]` sets it against what each job needs
on a vehicle, "capable" or "not capable" with why. The OBDLink pages list the MX+'s protocols as every legislated OBD-II
protocol plus MS-CAN and GM's single-wire CAN, and the EX's as HS-CAN, MS-CAN, ISO 9141-2, ISO 14230-4 and SAE J1850 PWM
and VPW, over USB 2.0; neither page names J2534, a boot pin or programming voltage. The tuners (SCT, COBB, HP Tuners)
have no record: their lines are not learned.

## SCT X4 (7015) — Ford

| | |
| --- | --- |
| USB | `5059:4040` "SCT LLC SCT MB103": one vendor-specific interface, three bulk endpoints (0x81 in, 0x02 out, 0x83 in), no mass storage |
| Linux | no driver binds; raw USB (libusb/usbfs) only |
| Maker's software | SCT Device Updater: a WiX bundle; the app is a packed .NET program (needs .NET 4.8); drivers: Derive's WinUSB driver for `5059:4080` (newer devices) and an older InstallShield-packed driver for the X4 |
| Under Wine | the Device Updater (with .NET 4.8) runs under Wine in a Linux guest but never sees the device: it reaches the X4 through **Jungo WinDriver 10.1.1** (`wdapi_dotnet1011.dll` over WinDriver's own kernel driver), and Wine cannot load Windows kernel drivers (no USB traffic at all, 2026-11-08) |
| In a Windows guest | works (2026-11-08, Limbo's Windows 11 guest, the X4 passed through). SCT's bundle installs the X4's Jungo driver (the device shows as "iTSXDEVICE", working), then stops at Derive's driver package for newer devices (its certificate step fails), so `SCTDeviceUpdater.msi` goes on by itself. The program needs administrator rights, asks to download Derive's driver (not needed for the X4: No), and then reads the device information and pulls the device's files ("Get Stock File from Device" saves an encrypted `.bef` backup) |

What the X4 says, seen from outside (`sudo limbo capture`, the device's traffic only, while the Device Updater read the
device information and its files):

- **Two bulk endpoints:** commands out on 0x02, answers in on 0x81 (0x83 unused, no control requests).
- **Commands** are 20 bytes: the marker `c7 55 16 aa`, a 16-bit sequence number, a 16-bit flag (which way data goes), a
  16-bit command code, 6 bytes of parameters, a 32-bit data length. Data follows in that direction, and every exchange
  ends with a 16-byte status from the device: the marker `aa 17 55 82`, the same sequence number, a status and a length.
- **A challenge-response before each operation:** command 0x62 returns 64 bytes that differ every time, 0x32 (parameter
  0x1234) returns 64 more, and with 0xC2 the program sends 64 bytes computed from them.
- **Device information** (codes 0x54, 0x5A, 0x5B, 0x60, 0x61, 0x64, 0x80, 0x81, 0x84, 0x85): 64-byte answers, encrypted.
- **Files:** 0x10 sends a path in plain text (`\FOLDER\NAME.EXT`), 0x77 returns a listing in plain text (entries
  separated by `|<>|`), 0x00 reads the next 4,096-byte chunk (the last one shorter). The contents are encrypted on the
  device itself, with an 8-byte block cipher block by block (runs of the same 8 bytes where the plain text repeats).

**So Icarus cannot talk to the X4 itself:** every operation needs SCT's secret for the challenge-response, and the
device information and files are encrypted with SCT's keys. Watching cannot reveal the secret (the challenge is new every
time), and taking SCT's program apart to find it is outside this clean-room work. The X4 stays usable through SCT's own
program in a Limbo Windows guest. The recording and the device's files stay outside this repository.

## VF Tuner (OVT) — Toyota and Lexus

| | |
| --- | --- |
| Software | VF Tuner 4.5 (VF Tuner LLC): unsigned Inno Setup 6.4 installer; a C++Builder program |
| Interface | `esp32.dll`, a **SAE J2534 PassThru** library (`PassThruOpen`, `PassThruConnect`, `PassThruReadMsgs`, `PassThruWriteMsgs`, `PassThruIoctl`, `PassThruStartMsgFilter`, `PassThruSetProgrammingVoltage`, ...): the "WiFlash" device is an ESP32 behind a Silicon Labs CP210x USB-serial chip (the installer ships the CP210x driver) |
| Linux | the CP210x needs no driver (`cp210x`, `/dev/ttyUSB*`); what `esp32.dll` says over that serial line is to be learned by watching it with the device in hand |
| Data | definitions, trouble codes and checksums are encrypted (`BinDefs.enc`, `DTCDefs.enc`, `Nsum.enc`): not opened. Bundled profiles: six Tundra calibrations (`89663-0CS..`). `Logger.ini` lists SAE J1979 PIDs by its own names |

Because VF Tuner talks J2534, a J2534 layer in Icarus (the API on top of each device's own transport) also reaches the
common J2534 cables. Icarus has that layer (`crates/icarus-obd/src/passthru.rs`), and two cables have drivers of their own
(below): the Tactrix OpenPort 2.0 and the Drewtech Mongoose Pro.

## Tactrix OpenPort 2.0 (J2534)

| | |
| --- | --- |
| USB | `0403:cc4d` "Tactrix OpenPort 2.0": a CDC ACM device, so Linux's own `cdc_acm` driver makes it `/dev/ttyACM*` |
| Language | short text commands (`ati`, `ata`, `ato6 0 500000 0`, `att6 ...`, `atf6 ...`, `atr 16`) answered with `ar...` lines, and binary `ar` packets for what it receives: the table is at the top of `crates/icarus-obd/src/openport.rs` |
| Source | NikolaKozina's and Dale Schultz's j2534 library for Linux and macOS (github.com/NikolaKozina/j2534; [REFERENCES.md](REFERENCES.md)), read for the command words and the packet layout; nothing copied: the driver is Icarus's own code, over the serial port instead of libusb |
| In Icarus | `--adapter openport` (the first one plugged in) or `openport:/dev/ttyACM0`: OBD-II and each module over ISO 15765 at 500 kbit/s, with the battery voltage at pin 16. The commands that ask the vehicle take it (`icarus obd`, `scan`, `module`, `live`); the window does not yet. Bus watching and the raw-CAN link exist in the library (`openport::sniff`, `openport::can_link`) but have no command-line or window route yet (`connect::watch` does not parse an `openport` spec) |
| More (ICA-132, ICA-133) | pass and block filters (`atf` types 1 and 2; raw CAN starts two catch-all pass filters, one with CAN_29BIT_ID set, since J2534-1 matches a 29-bit frame only against a filter that says so), the cable's timestamps kept in each message (an older stamp steps back, never a wrap forward), Tactrix's voltage errors 0x77 and 0x78 named, frames lost to a full inbox counted and reported (`take_dropped`). A 29-bit ID of 0x7FF or below shows as an 11-bit frame (the packet's 29-bit status is not carried). ISO 15765 is tried on 11-bit then 29-bit CAN at 500 kbit/s (250 only when named, never guessed); a vehicle silent on both still connects on 11-bit, and its requests fail one by one. Raw CAN (`openport::can_link`): Icarus's own ISO-TP over the cable in normal mode, 29-bit IDs and the gateway address byte included. Bus watching (`openport::sniff`, `connect::watch_openport`): the cable's sniff mode, receive only, at the bit rate the vehicle's profile gives; a refused sniff flag stops the watch and normal mode is never the fallback |
| Tried | against a stand-in cable in the tests, in front of the simulated car; not yet with a cable in hand. `atk` (end a filter), `ats` and `atg` (configuration) are guessed line shapes: no source was read for them, so the driver refuses them before any byte goes out (`openport::OpenPort::guarded`; `PassThruLink::set_flow_control_rates` and loopback fail with it) and only the tests' stand-in switches them on, until the clone confirms them (ICA-95). The 29-bit catch-all filter and the 0x77/0x78 numbers are unverified against a cable too (the numbers are as the can-opener project's copy of Tactrix's header has them, not read from Tactrix's own distribution); the bench check that sniff mode sends no acknowledgment waits for the clone (ICA-95) |

That library's notes say to take the SD card out of the cable before using it. `--adapter sim:j2534` is the simulated car
behind a simulated J2534 device, to try the same path without a cable.

## Drewtech Mongoose Pro (J2534)

| | |
| --- | --- |
| USB | a virtual serial port at 115200 baud; its USB IDs are to be read when one is plugged in, so `icarus devices` does not list it yet |
| Language | framed binary packets (a length, the length XOR 0x51E6, the command, a sequence number the reply carries back): the layout is at the top of `crates/icarus-obd/src/mongoose.rs`. On that protocol the cable is a raw CAN device: frames go out one at a time and what it receives is pushed, once a pass filter is set |
| Source | roffe/gocan's native driver for the Mongoose Pro GM II (github.com/roffe/gocan; [REFERENCES.md](REFERENCES.md)), which decoded the protocol from the cable's Windows library; nothing copied: Icarus's driver is its own code |
| In Icarus | `--adapter mongoose:/dev/ttyACM0` (the port Linux made for it): Icarus's own ISO-TP over the cable's raw CAN at 500 kbit/s (`canlink::CanLink`, as for a SocketCAN interface), so OBD-II and each module are reached the same way. 11-bit CAN only: how the cable marks a 29-bit frame is not learned yet. It does not measure the battery for Icarus, but refuses to open without voltage on pin 16 |
| Tried | against a stand-in cable in the tests, in front of the simulated car frame by frame; not with a cable in hand. Only the GM II is known to speak this; the Toyota Mongoose that Techstream uses (and the Ford and Honda ones) are expected to, unchecked |

## Silicon Labs CP210x driver (`cp210.exe`)

A third-party WinRAR self-extractor (a Russian SFX template) around Silicon Labs' signed CP210x VCP installers (old and
Windows 10 versions), started by an unsigned `start.exe` that only picks one by the Windows version (no network use seen).
Its `.inf` names `10C4:EA60`, `EA63`, `EA70`. Not needed on Linux at all.

## COBB AccessPORT

AccessPort Manager (Windows: an NSIS installer with `APDriverInstall.exe`; macOS: an app with a bundled libusb). The
Windows drivers are libusb-win32 (`AP_20.inf`) and WinUSB (`accessport.inf`, class "COBB Devices") for vendor `1a84`, and an
FTDI driver for the "SS" cable (`1a84:0212`). That the macOS app reaches the devices through libusb means raw USB is all they
need: the same route Linux has.

## HP Tuners

VCM Suite and VCM Live (WiX `.msi` installers; the drivers come separately): the MPVI and CDV are FTDI chips under HP Tuners'
product IDs (`0403:d018` with channels A and B, `0403:d019`), reached through FTDI's D2XX library. The programs also name the
MPVI2 ("MPVI2 PL A"), MPVI Pro, MPVI3 and MPVI4, whose IDs are not in these installers: `icarus devices` will show their IDs
when one is plugged in (as an unknown device of a known maker only if the maker's vendor ID is known).

## FORScan (Ford, Mazda, Lincoln)

FORScan 2.3.71 (an Inno Setup 5.5.7 installer; the program is packed): no hardware or drivers of its own. It works through
ELM327 adapters, the OBDLink family (it carries their firmware updates: SX/EX on STN2230/2231, MX+ on STN2255/2256) and the
vLinker FS, and through J2534 cables. Icarus already speaks the ELM327/STN language (the OBDLink MX+ included) and now has a
J2534 layer, so the adapters FORScan uses are Icarus's adapters too; a vLinker FS will show its USB ID in `icarus devices`.
Ford's medium-speed CAN (pins 3 and 11), where FORScan finds older Fords' body modules, is reached the way the OBDLink does
it: Icarus switches the STN chip to that bus (`STP53`) for a module marked `bus = "ms-can"` and back (`ATTP6`, which
makes no write of its own; with the adapter's memory function on, protocol 6 is stored as its default once it answers)
afterwards, and sends requests longer than a frame with `STPX`. These commands are in one table
(`elm::STN_UNVERIFIED`) and have not yet been checked on a real OBDLink. Earlier builds went back with `ATSP6`, which the ELM327 data sheet has saving protocol
6 as the adapter's default with no automatic search; `icarus doctor --adapter A --reset-protocol` sends `ATSP00` to set the
stored protocol back to automatic (the OBDLink reference, FRPM, says an OBDLink takes it the same way; not yet seen on
a real one, so the answer is shown as the adapter gives it).

## Techstream (Toyota)

Toyota supplies Techstream through a TIS subscription, for any SAE J2534 cable. A "TechStream 12.20.024-v2" `.ova` (a 2018
Windows XP virtual machine packaged by a third party, "Getco") is a repack of it, not Toyota's: it was not opened or run (an
unlicensed, unpatched Windows with modified software of unknown origin). Nothing in it is needed: Techstream reaches the
vehicle through a J2534 cable, which Icarus's J2534 layer is for, and Toyota's modules speak UDS and KWP2000, which Icarus has.

