# The bus

Watching the CAN bus, and learning a test or a setting from another tool. Back to the [README](../README.md).

## The bus

`icarus bus watch --adapter A [--protocol N]` (the OBDLink's monitor mode, silent; the adapter is set up on protocol N,
6 by default: CAN 11-bit at 500 kbit/s, without the protocol search's first request), `--can can0` / `--adapter can0` (a
Linux CAN interface such as a CANable) or `--adapter slcan:/dev/ttyACM0` (an SLCAN adapter: see below),
or the Bus page: every ID with its rate and last bytes, the bytes that just changed lit up (press a pedal or a switch and
watch which byte follows), what each ID is where the vehicle profile knows it (the modules' request and answer IDs,
OBD-II's own, and the IDs a profile's `[bus]` table names; the profile chosen on the Modules page, else the VIN's), and
diagnostic messages between a tool and the modules put in words. Watching only: nothing is sent onto the bus. What another tool does while Icarus watches is learned (next section).

**Heavy-duty vehicles (J1939).** Diesel trucks and buses, motorhomes on a truck chassis, farm and construction equipment
talk SAE J1939 on 29-bit CAN (usually 250 kbit/s). `icarus bus watch --adapter A --protocol A` (an adapter's J1939
protocol), or `--can can0 --j1939` / `--adapter slcan:...#250000 --j1939`, reads it: each module's active faults (DM1, put
back together from the transport protocol when longer than one frame) as SPN and FMI with their meaning, the warning lamps,
and the common engine values (engine speed, coolant temperature, vehicle speed, fuel rate, oil pressure), in °F, mph and psi
with the metric value beside. The layouts follow public descriptions of J1939-21, -71 and -73; SPN names cover a handful of
common ones (others show as their number). `--adapter sim:j1939` is a simulated truck to try it on.

**A CAN database names the bytes.** `--dbc FILE` reads a `.dbc` (a vehicle's from opendbc or a maker's; the file is yours,
never part of Icarus) and, after the ID table, shows each named ID's signals in its last frame, in their units and with
their named values ("DriverDoor open"): Intel and Motorola byte order, signed values, multiplexed signals, 29-bit IDs and
value tables are read; floating-point signals and lines that do not read are listed as left out. On the Bus page, the
same file (CAN database, Open) adds a signals column beside each ID's bytes, updated as they change.

**One device listens while another talks.** In Settings (the gear) each device gets a role: Talk, or Listen only (it is
never sent a request: Icarus refuses to talk through it, and sets it up without even the protocol search). On the Bus page,
"Listen with another device" watches through a listening device (the USB cable on a Y-splitter, say) while the connected
one talks: what Icarus sent stands beside the requests the listener saw, and a request Icarus did not send is another device
or program asking (the OBDLink app, VF Tuner). The capture is kept in the bus-watch format, for `icarus import buslog`. On
the simulator, `sim:listen` is a second adapter on the same simulated bus as `sim`.

SLCAN adapters (Lawicel CANUSB, a CANable with the slcan firmware, many cheap USB-CAN sticks) are watched without
`slcand` or root: `--adapter slcan:/dev/ttyACM0[@baud][#bitrate]` (115200 baud and 500 kbit/s unless given; `#125k`
for a medium-speed bus). Icarus speaks SLCAN on the serial port itself and opens the channel listen-only (`L`), so the
adapter acknowledges nothing; it never opens it in normal mode (`O`) and never sends a frame (the only commands sent are
`C`, `S0`-`S8` and `L`), and an adapter that refuses `L` is not watched through. `icarus learn` takes the same adapters.
They watch only: the `obd` commands refuse them. The Bus and Learning pages take them too: choose "a CAN interface or
SLCAN adapter" and write `slcan:/dev/ttyACM0` (or `can0`). With "the connected adapter" on a CAN interface, the page
watches that interface beside the connection, reading only.

## Learning from another tool

Icarus learns a vehicle's settings, output tests and service routines by watching another tool use them on it: a dealer tool, a shop scan
tool, a phone app that does customizations. A Y-splitter on the OBD port carries both: the other tool on one side, Icarus's
adapter (monitor mode) on the other, or a CAN interface tapped into the bus. Icarus only listens.

```sh
icarus learn --adapter A           # type what you are about to do in the other tool, Enter (a mark), then do it; "stop" ends
icarus learn --can can0 --ask-sarina
```

Or the **Learning** page: Start learning, type what you are about to do and press Mark before each change, Stop and save.

- **What is learned.** A write the module accepted (UDS `2E` answered `6E`, KWP2000 `3B` answered `7B`) becomes a
  `[[setting]]`, with the value the tool read just before (`22`/`21`) as "was" and the written one as "set", the bits
  the write changed as its `mask` (so a setting packed into an identifier with others is changed alone; a later write of
  other bits of the same identifier is learned as a setting of its own; a first write that changed nothing takes the bits
  of the next write that does, and one with no read before it stays a whole-value setting), and whether the tool opened
  the extended session first. An output control the module takes (UDS `2F ... 03` answered `6F`, KWP2000 `30 .. 07`
  answered `70`) becomes a `[[test]]`, and a routine the tool starts and the module says it started (`31 01` answered
  `71 01`; up to 8 bytes of parameters) a `[[service]]` entry with those parameters (once per module and routine), with
  the extended session and waiting for its result. A request the module answers "response pending" (`7F .. 78`) waits
  for the answer after it. An answer is paired with its request by the module's answer ID as the profiles give it (VW's
  cluster asks on 714 and answers on 77E; the entry gets `rx = 0x77E`), else the request ID + 8; a request to every
  module (7DF) answered on 7E8-7EF is learned for that module (7E0-7E7). A mark names the next one learned; one change per mark works best. All are unchecked, with
  the most cautious conditions (a learned routine: engine off, parked, 30 s at most, over a cable); the airbag modules and immobilizer,
  key and odometer settings are never learned, nor is a write of the VIN or a module's serial number.
- **What is never learned from: the key modules, and anything after security access.** Nothing to or from an
  immobilizer, smart-key, certification, power-source or steering-lock module (a profile's `[[module]]` with
  `kind = "immobilizer"`, `"smart-key"`, `"certification"`, `"power-source"` or `"steering-lock"`: fenced by address,
  whatever the tool or a mark calls it) is learned, and its messages are not written
  into the session. On any module, a write, routine or output test the tool sends after unlocking the module with
  security access (`27`) is noted and never learned, since it may need access Icarus never uses, until the module says it
  is back in its default session; so is the module's answer to it, and a write sent before the unlock whose answer had not
  come yet is dropped at the unlock.
- **Modules behind a gateway** (Toyota's body modules at 750). Each frame there starts with the address byte of the module
  it is for or from; `learn`, the Learning page and `bus watch` read it, so each module is put in words and learned on its
  own (`750.40` is the main body) and its entries carry the byte (`ext = 0x40`). The key modules' fence goes by that byte
  too: the main body is learned while the smart key beside it is not. A module there that neither the make's profile nor a
  module-data file names could be a key module, so one note says so and nothing else of it is kept; give its module-data
  file a `kind` once you know what it is. Such an entry is added to the make's side file
  (`toyota.more`), and what it sends carries the module's byte, under the same rules as anywhere: only to a module the
  make's profile names at that byte (a `[[module]]` with its `tx`, `ext` and `name`), never to a key module. Tried on the
  simulated vehicle only. On a make with an ordinary module at the
  same ID, its frames read without the byte and it is learned as before.
- **What is not learned, but noted.** Only these are noted, each in words: security access (the tool unlocking a module), a routine's stop (`31 02`) and its results (`31 03`), a
  routine start on an airbag module, a routine start with more than 8 bytes of parameters (too long to learn), writes of
  the VIN or a serial number, writes too long for a setting, memory writes and programming, output controls of another
  kind than short-term adjustment, writes, output tests and routine starts the module refused (`7F`, with its reason),
  and output tests and routine starts that got no answer (none within 6 s of the request or of the module's last
  "response pending": UDS's 5 s and a second for the adapter's buffering; or none by the end of the watch). A watch
  that ends because the adapter was lost still saves the session, saying so.
- **The session** is saved in the vehicle's `Logs` folder as `learning-DATE-TIME.md`: the module names from Icarus's
  profile, the marks, what was learned, what was noted, and every diagnostic message in words (but a key module's). No
  VIN and no module serial number: where a message carries one (`09 02`, `22 F190`, `22 F18C`, KWP2000's `1A 90` and
  `1A 89`, and the writes `2E F190`, `2E F18C`, `3B 90`), its bytes are masked (`2A`) and the line says so, as in the Bus
  page's log.
- **Naming and adding.** On the Learning page each learned setting gets a name and names for its values ("was"/"set"
  become "on"/"off"), and one button adds it to the vehicle's file (`~/.config/icarus/vehicles/MAKE.toml`); the Module settings
  and Tests pages then offer it, and a learned output test is named and added the same way. Each entry added names the session it was
  learned in as its `source`, kept in `MAKE.more` beside the file (below), and `icarus learn` prints it. A learned routine is shown
  by its module, routine ID and parameters, named after what it does (a relearn, a reset) and added the same way, as an
  unchecked `[[service]]` entry that keeps the learner's conditions (engine off, parked, 30 s at most, the extended
  session, over a cable); the Tests page then offers it under Service routines. `icarus learn` lists each routine it
  learned (module, ID, parameters, name, and its entry), as the session file does under "Service routines learned".
  A routine is not added on an airbag module, a key module, or, where the make's profile names no airbag module, a
  module of unknown kind (it could be the airbag module): refused before anything is written.
- **Sarina**, only when Sarina is installed (Sarina's own `sarina` program, not just Labyrinth's `labyrinth-ask-sarina`,
  which every Labyrinth system has; without Sarina the page says nothing about Sarina): Ask Sarina on a session (or
  `--ask-sarina`) has Sarina read the file
  (`labyrinth-ask-sarina`, read-only) and say what each setting most likely is, names for it and its values, and what the
  tool did that Icarus could not learn. Sarina's answer is a suggestion; the names are mine to give. Sarina can also open
  the sessions through `icarus mcp` (`learning_sessions`).
