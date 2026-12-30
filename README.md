<p align="center"><img src="packaging/icons/128x128/icarus.png" width="128" alt="Icarus icon"></p>

# Icarus

[![License](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](LICENSE)

A vehicle tuning, learning and diagnostics tool for Linux: engine, transmission and other control modules (ECU, ECM, PCM,
TCM). I'm building it to learn vehicle electronics hands-on while I build off-road vehicles.

Part of the Artifex ecosystem (Labyrinth OS, Yggdrasil, Heimdall, Sarina, Daedalus...). Nothing from a real
vehicle is ever in this repository: no VIN, ECU image, calibration or log (the VINs in the tests are made up).

## Screenshots

On the simulated truck (`sim`) and a made-up demo engine; nothing from a real vehicle.

| | |
|:--|:--|
| ![Vehicle](docs/screenshots/vehicle.png) **Vehicle**: identity, codes explained with look-up and parts links, freeze frame, readiness | ![Modules](docs/screenshots/modules.png) **Modules**: every module's identity and codes, dealer-tool style |
| ![Live data](docs/screenshots/live.png) **Live data**: a card for each value, with its last minutes and its limits | ![Tests](docs/screenshots/tests.png) **Tests**: actuator tests, hold to run |
| ![Bus](docs/screenshots/bus.png) **Bus**: every ID and changing byte; another tool's tests learned | ![Maps](docs/screenshots/maps.png) **Maps**: a fuel table, cells another image changed outlined |
| ![Tools](docs/screenshots/tools.png) **Tools**: tires and gears, speedometer check | ![Tuning](docs/screenshots/tuning.png) **Tuning**: live values beside the map in use, its cell marked |

Maps shows, compares and edits tables (fuel, spark, limits): click a cell, type a value or step it, and save the result as a
new file (never over the original), its checksums corrected where they are known. Writing an image to an ECU comes only after
the rules in [docs/DESIGN.md](docs/DESIGN.md), on a bench ECU first.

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

## Trouble codes

Every code comes explained: what it means (standard codes in Icarus's own words, the maker's own codes from the vehicle
profile's `[codes]` table), what the letter and digits say, where to start for the common ones, the parts usually involved,
and, for all 9,533 standard codes, [OBDex](https://github.com/foerbsnavi/OBDex)'s depth (CC0, built in, no network):
what the module checks and when it sets the code, the causes from likely to rare, the symptoms, whether it lights the
check-engine lamp or can limit power, how hard the repair is, and related codes. Then links: a web search for the code on this vehicle, and searches for each part plus RockAuto's catalog for the vehicle.
Name a vehicle once (`icarus garage VIN "2017 Toyota Tacoma 3.5L V6"`, or the field on the Vehicle page) so the links name
the model. Searches go to DuckDuckGo unless `ICARUS_SEARCH` is a URL with `{q}`.

```sh
icarus dtc P0304 C1241 --vehicle "2017 Toyota Tacoma 3.5L V6"   # no vehicle needed
icarus obd codes --adapter A                                     # the vehicle's codes, explained, and the freeze frame
icarus obd report --adapter A --scan                             # everything in ~/Documents/Icarus/reports/*.md
```

The freeze frame (service 02) is what the engine was doing when the code set: speed, load, temperatures, fuel trims.

A module's own freeze frames are read too (UDS snapshot records): `19 03` lists the records a module keeps and
`19 04 <code> FF` gives each code's, and a report with `--scan` and the Modules page show them beside the code. Nothing
in the answer says how long each identifier's data is, so a record is split only by lengths the vehicle's module-data
set really knows, and only one thing there is a length: the sample answer of a `22` definition for that identifier
(what the module sent for it). A definition without a sample, which is every imported set's (OBDb's among them), gives
only the least bytes its values need, and the identifier may be longer: its values are decoded (US units first), and
the rest of the answer stays raw, unless the identifier uses exactly what is left. From the first identifier no
definition has, the rest is raw too. Each time the reason is said beside the raw bytes; nothing is split by a guess.
Only the codes a module shows are asked for (eight at most), with read-only requests, and module data's gates hold: an
airbag or occupant module, an immobilizer, smart-key or certification module, and a module of unknown kind where it
could be the airbag module get no snapshot request. KWP2000's freeze-frame service (12) is not read yet; `icarus mcp`
gives no snapshot to an assistant.

**Codes recently cleared?** A clear wipes the codes, the freeze frame and the monitors' results, which is what a seller
hiding a fault wants, so before I trust an empty code list on a used vehicle or a friend's, `icarus obd info`, the
report, the Vehicle page and `vehicle_check` answer that question as far as the vehicle can. The engine computer counts
three things since its codes were last cleared, all standard values: distance (PID 31), warm-ups (PID 30) and engine
run time (PID 4E). Disconnecting the battery, or fitting another engine computer, sets the same counters back to zero,
and nothing read here tells the three apart, so the verdict never states a clear as a fact. Any one counter under its
threshold (my own: under 100 miles, under 10 warm-ups, under 3 hours of engine running) says "counters recently reset:
codes cleared, the battery disconnected, or the engine computer replaced", a reason to ask and not proof; all at or
over say "no sign of a recent clear"; a vehicle that gives none says "cannot tell". Distances are in miles first, a
counter stopped at its top value (65,535 km, 255 warm-ups) is said as "at least", and an engine time under ten hours is
not rounded ("2 h 50 min"). With the verdict come the monitors that have not run since, and the check-engine light's
own distance and time (PIDs 21 and 4D) when they are above zero with the light off: the fault stopped by itself and
nothing was cleared since.

**Misfire summary.** A report and the window's Scan my vehicle put three things together: Mode 06's misfire counts for
each cylinder (this or the last drive cycle, and the average of the last ten), the misfire codes P0300-P0312 stored and
pending, and each bank's long-term fuel trim. A count is judged by itself, not by its limit: the limit is where the
engine computer sets a code, and a cylinder counting under it is misfiring all the same. It names the cylinders and how
sure: sure when a cylinder's own code and its counts agree, likely when both counts are above zero with no code yet,
possible when only one count is, when the counts are tiny (1 or 2: worth watching, not calling), or when a code is set
with nothing counted now. Each line gives the counts and how many that is in a word (barely any, a few, many, a great
many: my own steps, since what one count stands for differs by maker), so a count of 1 and a count of 500 do not read
alike. A bank adding or taking away 10 % or more is said as pointing at a lean or a rich misfire. With no misfire tests
in Mode 06 (an older vehicle) it says "not enough to tell", and when Mode 06 could not be read at all (the vehicle did
not answer service 06) it says that; any misfire code is listed as what there is. It reuses the health check's reading of Mode 06;
ranking the causes comes later.

Every reading of a vehicle's codes (`obd codes`, connecting in the window) is kept in its folder
(`Logs/codes-history.tsv`), and the Vehicle page's Code history (or `icarus garage history VIN`) says when each code was
first and last seen, and since when it is gone (cleared, or its monitor passed).

On-board test results (`icarus obd selftests`, Mode 06; CAN vehicles, and J1850, ISO 9141-2 and KWP2000 K-line ones in their
older one-result-a-message form, unverified on a real vehicle): each emissions monitor's last measurement against
its limits (a catalyst near its limit fails soon) and misfire counts per cylinder; pass or fail compares raw numbers, real
units only where the scaling is certain.

`icarus obd info`, the report and the Vehicle page also give three smaller things SAE J1979 defines (I checked the
values against Wikipedia's table of OBD-II PIDs, not against the standard's own text): the OBD standard the vehicle was
built to meet (PID 1C: OBD-II as CARB defines it, EPA OBD, EOBD, JOBD, heavy-duty OBD, WWH-OBD and so on; a value the
table leaves reserved or does not have is shown as its number, not guessed); each monitor's state this drive cycle
(PID 41) beside its state since the codes were cleared (PID 01), so a monitor the engine computer has switched off
until the next drive is told from one still waiting for its conditions; and the monitors' in-use performance counters
(service 09 PID 08, or 0B on a diesel): the ignition cycles counted, the drives that met the conditions for monitoring,
and for each monitor (the catalyst, the oxygen sensors, EGR/VVT, secondary air, the evaporative system...) how often it
ran to a result and how often the driving conditions set for it were counted, with their ratio. The two are counted by
different rules, so the first can be the larger and the ratio above 1. A module that sends 28 counters has four pairs
past the ones the public table names: they are shown by their place ("counters 21 and 22"), not given a monitor's name.

**Vehicles on OBD over UDS** (SAE J1979-2, ISO 27145). Newer vehicles answer OBD-II's questions with UDS's reading
services: nothing answers `01 00`, so the adapter's search finds no vehicle, and they answer `22 F400` instead. When
that happens on connecting for `icarus obd info`, `codes` or `live`, Icarus asks `22 F400` on CAN (11-bit, then
29-bit IDs, each protocol only tried with `ATTP`, never set with `ATSP`; an adapter with its memory function on still
stores a tried protocol that answers as its default), asks `01 00` once more to be sure
(a vehicle that answers it now is an OBD-II one whose engine computer was still starting), and reads the vehicle that
way: `icarus obd live` reads each value as `22 F4xx` with the same formulas as service 01, `icarus obd info` the
VIN and each module's calibration IDs, CVNs and name as `22 F802`, `F804`, `F806` and `F80A`, the check-engine light
from the codes that ask for it and readiness by group (`19 56`), and `icarus obd codes` the stored and pending codes
(`19 42`) and the permanent ones (`19 55`), each code with its failure type beside it; a module that refuses one of
these reads is said, never taken for one with no codes. Every request is a read, through the same read-only checks as
every other. A vehicle that answers `01 00` is read as before. Everything else (the window, `icarus record`, `icarus
mcp`, reports, the health check, the rest of `icarus obd`) reads OBD-II's own services and does not connect to such a
vehicle: it says no vehicle answered and that the three commands above read a newer one, rather than report it as one
with no codes. I wrote this from public descriptions of J1979-2 and ISO 27145 as I remember them, not from the
documents (they are sold, and I have not read them), and tried it on the simulated vehicle only (`--adapter
sim:j1979-2`): the readiness groups' numbers and names especially are from memory. Not read this way: the freeze frame
(a code's snapshot records), Mode 06 and the in-use counters; nor does Icarus clear such a vehicle's codes (the clear
J1979-2 has is not on `obd clear`'s list).

## EGR diagnosis (ICA-96)

`icarus obd egr --adapter A` (or the EGR card on the Live data page) reads the EGR system and says what it finds: commanded
against actual opening (service 01 PIDs 2C and 2D, or 69 on newer diesels: commanded, actual and error of valves A and B),
the EGR temperature (6B, judged against coolant only as information unless the valve also falls short of its command, since the sensor may sit after the cooler; a
reading at an end of its range says the sensor is unplugged or shorted), the engine computer's own EGR test results
(Mode 06, MIDs 31-34) as passing, close to a limit, or failed, and each stored, pending or permanent EGR code (P0400-P0409,
P0487-P0490, P2141, P2142, P2413, P2457) in plain words with what the computer checks to set it and where to look first.
The limits (10 points between commanded and actual, the last tenth of a test's range) are my rules of thumb: the computer's
monitor decides pass or fail. The error lines are not judged with the valve commanded closed. A part that cannot be read becomes a line of its own and the rest is still shown; "no listed EGR code" covers only the codes named here. The PID 69 and 6B layouts are from memory of SAE J1979 and tried only on `sim:diesel` (they are left out of multi-PID batches).
Reads only: Icarus builds no EGR delete, bypass or monitor suppression, and no EGR valve test.

`icarus obd egr --stand` (no adapter) prints, and [docs/EGR-STAND.md](docs/EGR-STAND.md) holds, a checklist for running a
factory engine computer on an engine stand: the power, immobilizer, other modules' CAN messages, sensors, signals, EGR
wiring and plumbing it expects, so the EGR works there instead of being held closed.

### A Subaru's own values (SSM)

```
icarus obd ssm                      # what the engine computer gives now, beside OBD-II's reading where it has the same one
icarus obd ssm --csv ssm.csv        # recorded until Ctrl+C (or --secs 60)
```

A Subaru's engine computer gives more over Subaru's own protocol, SSM, than over OBD-II: knock correction, learned ignition
timing, boost, wastegate duty, each cam's advance, fuel learning. It says itself which of them it has, and Icarus asks only
those. It asks only when the VIN is a Subaru's, only reads one listed value at a time (SSM can also write and read memory;
Icarus has neither, and the read-only floor refuses them), and works in a guest session. It asks over
CAN first; a computer that does not answer there is asked on the K-line (pin 7, 4800 baud, no wake-up), which needs an ELM327
or OBDLink adapter, and the adapter is set back after. Tested on the simulated Subaru (`--adapter sim:subaru`), not yet on a
real one, and the K-line commands not yet on a real adapter.

## Health check

`icarus obd health --adapter A` (or the Health check card on the Vehicle page) answers "how does everything look?" in one
go, each part beside this vehicle's own earlier checks: the failed codes (OBD-II's stored, pending and permanent, and each
of the profile's modules' own, a code marked only "not tested" left out), the readiness monitors not yet run, the misfire
counts (Mode 06's per cylinder, and the module data's misfire counts where the vehicle's set has them: only those
values' requests are sent, and a misfire's engine speed, load or margin is not a count), and the total fuel trim (short +
long) per bank at a warm idle, and at a cruise (30 mph or more, steady within 5 mph) when the check runs while I drive,
with the gap between the banks (bank 1 minus bank 2, compared signed, so +3 to -3 is a move of 6). The trims are a short
sample of a few seconds, kept only with the engine warm (coolant 158 °F or more) and the fuel system in closed loop (rows
in open loop, warm-up, enrichment or fuel cut, are left out and counted). Every module's codes are read first, so a check
takes about as long as a module scan; the status line says where it is. Drift is said in words: a total trim or the
bank-to-bank gap that moved 5 points or more since
the earliest of the last ten checks is drift ("bank 2 total trim (warm idle) moved from -2 to +4 since 2026-11-21: 6
points leaner-correcting"), less is steady; a new code, a monitor no longer complete and misfires up by 5 or more are
said too. It only reads (nothing cleared, nothing written to the vehicle). Each check is one line in the vehicle's folder,
`Logs/health-history.jsonl` (one JSON object a line: `when`, `codes`, `monitors_incomplete`, `monitors_complete`,
`misfires` as `{name, count}`, `trims` as `{bank, at: "warm-idle"|"cruise", short, long, samples}`, in percent); with no
VIN, or a blank one (every bench ECU would share it), the check is shown, not kept.

Clearing (`icarus obd clear [--module ID]`, or Clear codes in the window) asks first, needs the engine off, and saves a
report before it erases anything: the freeze frame goes with the codes, and every readiness monitor starts over. Only the
clearing requests go out (OBD-II `04`, UDS `14 FF FF FF`, KWP2000 `14 FF 00`); permanent codes stay until their monitor
passes. Every clear is in `~/.local/state/icarus/actions.log`.

## NHTSA

`icarus vin VIN` says the model, engine, body and driven wheels with no network, from a table made of NHTSA's public data,
each only where the VIN settles it. `icarus vin VIN --nhtsa` (or "Fill in from NHTSA" next to the vehicle's name) asks NHTSA's public vPIC database for the
model, engine, trim and drive; it sends the VIN to NHTSA, so only when asked. `icarus recalls "2017 Toyota Tacoma"` (or the
Recalls card) lists the recalls on record for that year, make and model, sending only those three; whether one vehicle is
affected and still open is a VIN check at nhtsa.gov/recalls (the button opens it).

## Battery and charging

`icarus obd charging --battery agm` (or the Battery and charging card): the voltage the engine computer sees for about 20
seconds, judged for the battery fitted. Engine running: whether the alternator charges it well (an AGM wants about
14.4-14.8 V to finish a charge; under 13 V is not charging, over about 14.8 V overcharges). Engine off after sitting: about
how charged it is. A vehicle with battery management (BMW, VW/Audi, Mercedes, many newer Fords and Rams) also stores the
battery type, set by "battery registration": a per-make configuration change for later.

The verdict says where its voltage came from: "Measured by the engine computer (PID 42)", or, where the vehicle does not
offer that value, "Measured by the adapter at the OBD port (ATRV)". An adapter's own reading can be off (a clone's by
about 1.5 V), so a verdict from it that is not good, or would be another within 0.3 V, says to check with a multimeter
on the battery before acting on it.

A cranking test: `icarus obd charging --crank --battery agm [--maker-min 9.6] [--seconds 30]`, or Start the test in the
same card. With the engine off for 2 seconds (it checks engine speed and takes the median of the voltage meanwhile as
the resting voltage), it tells me to start the engine, then reads only the battery voltage (the adapter's ATRV, or a
J2534 cable's battery reading) as fast as the adapter answers until the voltage reaches the charging level (13.2 V for
an AGM, 13.0 V for a flooded battery) or 30 seconds pass. Icarus sends nothing to start the engine. It reports the lowest
reading, the drop from resting and how many reads a second the adapter gave, judged by the battery maker's lowest
cranking voltage when I give it, else by rules of thumb for a 12 V battery near 70 °F: under 9.6 V weak, 9.6 to 10 V
borderline, 10 V or more healthy. A starter pulls any battery down more than a volt, so an engine that started with a
smaller dip is "not caught" (the adapter was too slow to see the bottom), never healthy; a dip read at fewer than 4
reads a second (counted through the dip, not the whole wait) is "too slow to judge", and one with a read unanswered in
it is "not caught" (an adapter that stops answering under the starter's load suggests a deep dip; a read missed just
before the first low reading counts, one followed by a reading at rest does not), unless it is weak anyway. The test is refused while a recording is on (the window's Record drive, or another program's), since it reads
the voltage as fast as the adapter answers. The engine counts as started on two readings in a row at
the charging level and at least 0.2 V above resting (more than ATRV's 0.1 V step). No start within the time ends the
test with nothing judged. A key off that answers CAN ERROR or UNABLE TO CONNECT counts as no answer (the engine off); a
resting voltage at the charging level with the key on is the battery's surface charge, and the test asks me to wait or
to switch the headlights on for a minute first. On the command line, the VIN is read (09 02) before the test, so the
result can be kept under the vehicle. Each result goes into `cranking.toml` in the vehicle's folder (written whole with the
folder locked); none for the simulated vehicle, a replayed capture, a blank VIN or a guest session.

Before a write, the battery is the adapter's reading at that moment. Changing a setting and running a service routine
are refused under 12.0 V, and when the adapter cannot measure it. From 12.0 V to under 12.4 V they go ahead with a note
that a charger on the battery is safer (and that a multimeter settles a reading that close); at 12.4 V or more nothing
is said. The note comes before the yes: on the command line before the prompt, in the window in the confirmation (the
battery is measured as the confirmation opens). It is words only: it refuses nothing and lets nothing through, and the
write measures again and decides by itself.

## Vehicle folders

Every vehicle connected (with a VIN) gets a folder in `~/Documents/Icarus/Vehicles/`, named after the name it was given
(else its VIN; renaming the vehicle renames the folder): **OEM tunes**, **Custom tunes**, **Definitions**, **Reports**
(the vehicle's reports go here) and **Logs**, and its maintenance log (`maintenance.toml`, below). A stock image imported as OEM is copied in read-only and never replaced: it is
the way back. Beside them, once made: `fuel.toml` (the fuel log, below), `fuel-correction.toml` (the fuel estimate
against the pump, with the fuel log) and `experiments.toml` (A/B experiments). A vehicle
connected as a guest gets no folder ("Guest mode", below).

## The Read-Only switch

Each vehicle has a Read-Only switch on the Garage page (or `icarus garage read-only VIN on|off`), off by default. On, Icarus
still reads everything (codes, live data, module values, reports, recordings) and refuses to clear codes, run actuator
tests or change settings on that vehicle, before anything is sent. Each write reads
the VIN from the vehicle on the port at that moment, so the switch follows the vehicle; while any vehicle is switched, one
whose VIN cannot be read, or is blank (filler such as 17 zeros), is refused too. Under the write features, the adapter link itself refuses any request that would
change a switched vehicle, whichever part of Icarus sends it: only reads (OBD-II 01-0A, KWP2000 and UDS 18, 19, 1A, 21,
22; GMLAN's A9 81 with its status byte), tester present and the requests that hand control back (the default session, an output returned to its module) go,
so a test already running can always be ended. The Vehicle page's Writes line shows the connected vehicle's switch. The list is
`~/.config/icarus/read-only.toml`, on this computer only. The extended session that session reads open (`10 03`, below
under module data) counts as a change here, so a switched vehicle never gets one, whatever asks for it.

The switch follows the VIN, and a spare ECM on the bench gives its donor's VIN, not mine. For that, and for a friend's
vehicle, there is a read-only session: `--read-only` on any command (`icarus obd info --adapter /dev/ttyUSB0 --read-only`),
`icarus-app --read-only`, or `ICARUS_READ_ONLY=1` in the environment (any value but empty, 0, no, false or off). For the
whole run Icarus clears, tests and changes nothing on any vehicle, whatever VIN it gives and whatever the switch says;
every read works as usual. `obd clear`, `test`, `service`, `setting` and `setting-undo` are refused before the adapter is
opened, every other write path and the adapter link itself refuse with "session read-only" before anything is sent, and
`obd info` and the Vehicle page's Writes line say the session is read-only; in the window a refused clear, routine or
setting says why on its error line. Nothing turns it off until the run ends. A window already open takes `--read-only`
(or `ICARUS_READ_ONLY=1`) from a later start, wherever it is on that start's line, stays read-only and answers that it is;
when it does not answer so (an Icarus from before this), the later start says the window may still change a vehicle and
ends with an error, and I close that window and start again. A start whose line does not parse says so itself (exit 2)
and hands nothing to the open window.

### Guest mode: a friend's vehicle

Looking at a friend's vehicle would otherwise leave a trail on my computer: a folder under Vehicles, its codes'
history, reports, recordings. `--guest` on any command (`icarus obd codes --adapter /dev/ttyUSB0 --guest`),
`icarus-app --guest`, or the **Guest** switch beside Connect in the window, makes the session a guest's:

- **Nothing of the vehicle is written**: no vehicle folder, no code history, no health history, no record of what its
  modules answered, no module-data state, no recording, no fuel or maintenance log, no experiment, no name, details or
  tires, no as-built file, nothing learned (no test, setting, routine or session), no entry in the Read-Only list, and
  the adapter is not remembered as the one to start with. A listening device's capture (Settings) is not written: none
  is started, and one being written when Guest goes on is stopped, and the window says so and where the capture from
  before is. A report is **shown** instead of saved (`obd report` prints it; the window shows it in the Report card
  with a Copy button); `obd report --out FILE` and `obd live --csv FILE` still write the file I name by hand. A
  recording (`icarus record`, Record drive) and a learning session (`icarus learn`) are refused.
- **Nothing on the vehicle is changed**: the session is read-only exactly as with `--read-only`, so a clear, an
  actuator test, a setting and a service routine are refused before anything is sent ("session read-only: this is a
  guest session"), by every write path and by the adapter link itself.
- **The vehicle is named to nobody**: Fill in from NHTSA is off (it would send the VIN to NHTSA), and
  `icarus vin VIN --nhtsa --guest` is refused.

Every read works as usual: codes, modules, live data, module data, the health check (shown beside nothing, not kept).
Guest mode only adds a refusal: it lifts no check, no fence, no caution, and it does not turn a Read-Only switch or a
`--read-only` session off. What it leaves in the action log (`~/.local/state/icarus/actions.log`) is two kinds of fixed
line with nothing of the vehicle in them: that there was a guest session and what was a guest's ("a connection in the
window", "icarus obd codes", "the open window was handed --guest"), and "write refused: guest session" for each write
it refused. No VIN, no module, no name, no adapter address; nothing else is logged while it is on. Icarus's own
settings (Basic or Advanced, which devices only listen, the watch lists) are not the vehicle's and are saved as always;
a GPS source chosen in a guest session holds for that session only and is not kept, so no later recording (the
service's included) opens it.

What it does not do:

- **It is the whole session's, not one vehicle's.** While Guest is on, nothing is saved for any vehicle, mine
  included: a fill-up, a service or a name I enter for my own truck on the Garage page is refused too, and the
  refusal says so. I turn Guest off (disconnected) first.
- **It covers one process.** The window's switch is the window's; `--guest` is that command's. Another Icarus running
  beside it keeps what it always keeps: the `icarus-record` service (stop it, or unplug its adapter, before a friend's
  vehicle), an `icarus mcp` started without `--guest`, an `icarus obd ...` in a terminal without the flag.
- **It does not undo what was kept before it was on.** The window connects to the adapter it used last by itself when
  it starts, before the switch can be reached, and keeps that vehicle like any other. Ticking Guest afterwards says so,
  with the folder, so I can delete it by hand. For a friend's vehicle I start the window with `icarus-app --guest`.

`--guest` holds until Icarus is closed. The window's switch is chosen before connecting and cannot change while
connected (a connection is a guest's to its end); off again after disconnecting, the next connection is kept like any
other. A window already open that is handed `--guest` by a later start becomes a guest (and read-only) for the rest of
its run, writes the session's line in the action log then, and answers that it is one; when it does not answer so (an
Icarus from before guest mode) the later start ends with an error, as for `--read-only`.

A spare ECM on the bench with a blank VIN gives no make, and the airbag caution (a module the make's profile does not
name could be the airbag module) would then refuse every module write to it. So a bench connection can be given its make:
`--make toyota` on `obd clear`, `test`, `service`, `setting` and `setting-undo` (and the lists `tests`, `services`,
`settings`), or Bench make in the window's connection row (chosen before pressing Connect). It is a profile's own name,
never guessed, and it fails closed: it is kept only when the VIN reads blank as the connection opens (none, all 0s,
spaces or F's, or not 17 characters), and only for that connection: disconnecting empties the field, and a reconnect, an
automatic connection or another vehicle starts without it. A well-formed VIN refuses it: one that names another make
(the mismatch said), and one that names no profile (a friend's car of a make Icarus has no profile for keeps the
caution). At each write the VIN is read again: still blank (or unreadable, on that blank connection) takes the bench
make; anything else is refused. Every confirmation says the make it follows, the Vehicle page's "Make for writes" line
too, and the action log keeps it ("make chosen by me: toyota, VIN blank"). It only picks the profile the caution follows:
the airbag list (Toyota's 780 stays refused) and the key modules' fence hold whatever it says. It is kept on ELM327 and
OBDLink connections; on the other links a bench ECU's module writes stay refused. With any vehicle's Read-Only switch on,
a blank VIN is refused by the switch too (it cannot tell the bench ECU from that vehicle), so the switch goes off for
bench work.

A clear, a service routine or a setting change confirmed in the window belongs to the connection it was confirmed on: its
dialog closes when the adapter disconnects, connects again or fails, and a yes that reaches the vehicle side after the
adapter connected again (perhaps to another vehicle) is refused with nothing sent.

## Comparing drives

```sh
icarus logs compare drive-A.csv drive-B.csv [drive-C.csv...] [--min-rows 10]
```

Two recordings or more at matching conditions, so a change of fuel or tune shows without sorting rows by hand: only the
rows where the engine is warm (coolant 176 °F, 80 °C, or more), in closed loop (commanded lambda 0.98 to 1.02) and running,
grouped by air flow (each bank's total fuel trim, short + long term) and by engine speed and load (timing advance), each
recording's column headed by its file name and the adapter it names, with each group's row count and the difference from
the first recording. A group under the minimum count is marked thin and never summarized, and no difference is given
beside it. The recordings may hold different columns in a different order; each is found by its name. A recording is a
path, or a file name in `~/Documents/Icarus/logs` or a vehicle's Logs folder. The Logs page's Compare view shows the same.
Each recording is shown with the fuel it ran on, worked out from the fuel log (below) as it is now: "87 E10 tank, blend 88 E8",
and with the calibration it names ("calibration MAIN-ID (CVN 0A1B2C3D)").

```sh
icarus logs compare --by-fuel [drive-A.csv drive-B.csv...] [--vin VIN] [--min-rows 10]
```

The same with the drives pooled by their estimated blend ("91 E0", "88 E8": octane and ethanol to the nearest whole),
the highest octane first, each group's rows added together: the recordings given, else the vehicle's (`--vin`, or the one
vehicle with a folder): its Logs folder and the shared `~/Documents/Icarus/logs`, a drive whose `# vehicle:` line names
another vehicle left out, as the maintenance log's before-and-after does. A recording whose blend is not known (recorded with no fuel log, or on the first tank logged, mostly unknown) is
left out and named.

```sh
icarus logs compare --by-calibration [drive-A.csv drive-B.csv...] [--vin VIN] [--min-rows 10]
icarus garage calibrations [VIN]
```

The same with the drives pooled by the calibration each ran, so a tune (one flashed by another tool too) or a dealer's
reflash is compared before and after without sorting files: the calibration whose first drive began earliest is the one
the others are measured against. When Icarus connects (the window, `icarus record`) it reads each module's calibration
IDs and calibration verification numbers (CVNs: a checksum of the calibration that changes with any edit; OBD-II service
09), once for that connection, and does two things with them. A recording made on that connection names them in a
`# calibration:` line at the start of each part file, never the VIN:

```text
# calibration: 7E8 MAIN-ID (CVN 0A1B2C3D), SUB-ID (CVN 4E5F6071); 7E9 TRANS-ID (CVN 8293A4B5)
```

Each module by the ID it answers from, its calibration IDs in its own order, each with the CVN at the same place in its
list (an engine module may give two, a main and a sub calibration); a vehicle that gives none gets no line, never a
guess. And the vehicle's folder keeps every set its modules have reported in `calibrations.toml`, which
`icarus garage calibrations` lists:

```toml
[[calibration]]
first_seen = "2026-11-29 14:30:05"   # local time, when Icarus first connected to it
last_seen = "2026-11-30 08:10:41"    # and last
name = "stock"                       # optional, mine: written by hand

[[calibration.module]]
module = "7E8"
ids = ["MAIN-ID", "SUB-ID"]
cvns = ["0A1B2C3D", "4E5F6071"]
```

A read can come back in part: an adapter that gives up on a slow answer says the same "no data" as a module with nothing
to say, so one read may lack a module or the CVNs. Each of the two requests is asked once more when the first try gives
nothing, and what was read is compared with the folder: a calibration is new only when a value it gives *differs* from
the set last seen (another ID, another CVN). A read that is only a part of a known set (a module or a number missing,
nothing different) moves that set's `last_seen` and adds nothing; the recording's line then says what was not read:

```text
# calibration: 7E8 MAIN-ID (CVN not read), SUB-ID (CVN not read); 7E9 (not read)
```

and that drive is listed and pooled with the whole set it is a part of (where it could be a part of two sets that differ,
the same ID under two CVNs, it keeps a group of its own: which one it ran is not known). A whole read after a first
read in part fills that entry in. A set that differs is added, or found again when the vehicle is back on an earlier one,
and the window's status line (or `icarus record`) says the calibration changed and what it was, each time: stock, a
tune, stock again says so twice. Keys of my own are kept when Icarus saves, and a file that does not read is reported
and left as it is. `logs compare` shows each drive's calibration beside its fuel, and the Logs page lists the recordings
under the calibration each ran (newest first; the ones recorded before the line existed under "Calibration not
recorded"). A recording that names no calibration is left out of `--by-calibration` and named.

### Full-throttle stretches

```sh
icarus logs wot drive.csv [--vin VIN] [--pedal 90] [--throttle 70] [--margin 0.03]
icarus garage pedal 62     # what this vehicle's pedal reads when it counts as floored, in place of 90; "off" forgets it
```

Each full-throttle stretch of a drive, with the lambda the engine computer aimed for (commanded lambda) beside what each
bank's front wide-band sensor measured, as lambda and as an AFR (lambda x 14.7), engine speed and road speed (mph first)
from its start to its end, the pedal and the throttle during it, and the leanest moment against the command. At full
throttle the engine runs on its tables, richer than 1.00 on purpose; measured lambda above the commanded one there means
the fuel delivered fell short of what the tables asked for.

- **A stretch** is the rows in a row with the accelerator pedal at 90 % or more, or the throttle position at 70 % or
  more, for a second or longer (90 % unless the vehicle has its own figure, `icarus garage pedal`; a gap of more than 2 s between rows ends one). Either counts: the engine computer may
  hold the throttle plate short of wide open with the pedal on the floor, and a pedal sensor need not read 90 % there
  (the value is a share of the sensor's 5 V). Each stretch says the throttle the engine computer gave and the pedal;
  a drive with no stretch says the highest of each, so the bar can be set (`--pedal 75` for one look, `icarus garage pedal 62` for the vehicle, kept in its
  `gearing.toml`; the Logs page and `dyno log` go by it too; `--vin` for an old recording
  that names no vehicle). A recording without a pedal
  column is looked at by the throttle alone, and says so.
- **The rules count rows**, so they hold at two rows a second (what I record at) as at ten. The first two rows of a
  stretch are not judged (the mixture and the sensor are catching up with the pedal). A bank is flagged **LEAN** only
  when its measured lambda is 0.03 or more above the commanded one in three judged rows in a row (half a second or
  longer from the first to the last), and the verdict says how many rows and how long; one odd row, or two, never flags
  a stretch. A bank with fewer than three judged rows says "too few rows to judge" and is never called lean.
- **Fuel cut** (the rev or speed limiter) is counted apart and never called lean, as the drive summary does for
  coasting: a row where commanded lambda reads under 0.6 (some engines report a value like 0.48 while the injectors are
  off) or a sensor reads 1.5 or more. The rows within a second either side of a cut row are not judged either (the
  sensor is climbing into the cut or coming back out of it), and none of them count in the commanded mean and richest.
  Rows left out this way do not break a run of lean rows: a bank lean before a limiter cut and after it is one run,
  and its verdict says how many rows around the cut were left out between them.

The numbers are general ones for a gasoline engine, not this vehicle's own limits. The Logs page lists the same under a
recording's summary, a lean stretch in red.

### Derived values

```sh
icarus logs derived drive.csv [--vin VIN]
icarus obd live --adapter A 0C 0D 0B 33 44 34 06 07 --derived
```

Values tuning reads that the vehicle does not give by themselves, worked out from the ones it does:

| Value | From |
| --- | --- |
| Manifold vacuum, inHg | barometric pressure less manifold pressure (33 and 0B), x 0.2953; barometric pressure, read every minute in a recording, is carried up to two minutes |
| AFR (lambda x 14.7) | lambda on gasoline's scale, as a wide-band gauge shows it: commanded (44) and each bank's front sensor (24 or 34, 28 or 38). A scale for lambda, not the fuel's own ratio (E10 is chemically correct near 14.1): every place it is shown names it "AFR (lambda x 14.7)" and says so once |
| Total fuel trim per bank | short term + long term (06+07, 08+09), in every reading |
| Gear in use | the transmission's own gear value where a recording holds it; else by ratio: engine speed against road speed corrected for the tires, the axle ratio and the transmission's ratios ("Tires and gears", Gear ratios) |

`logs derived` gives a recording's vacuum, AFR and total trim ranges and the time spent in each gear (for the
recording's own vehicle, by its `# vehicle:` line, or `--vin`); `obd live --derived` adds a column for each one the values
asked for give; the Live data page shows them in a card above the values chosen, and the Logs page charts them beside
the recording's own values. In a recording, manifold pressure is read in turn, not in every row: the vacuum summary says
how often it came (about one every few seconds), and a short pull may hold no reading. Fuel-cut rows (commanded lambda
under 0.6, or a sensor at 1.5 or more) and the rows a second either side of them are left out of the AFR ranges and
counted: that is neither a rich nor a lean mixture.

### What an edit would do on a recorded drive (ICA-150)

```sh
icarus replay --def FILE.xdf --stock STOCK.bin --edited EDITED.bin --log drive.csv --map "Ignition timing" \
    --x "engine speed" --y "engine load" [--limiter "Rev limit"]
```

A table-level preview, not an engine simulation: the drive's operating points are run through one map as the stock image
has it and as the edited image has it, and what looks risky is flagged: edited cells the drive never visited, points past
the axes (the table holds its edge value there), large changes (over 10 % of the table's range), jumps between neighbors
the edit made, a limiter raised past any engine speed logged, and edited cells whose points were open-loop,
knock-correcting or at high load (80 % or more). `--x` and `--y` map the recording's columns to the axes explicitly; the
unit in brackets at the end of a column's name must be the axis's unit, or it is refused (nothing is converted quietly).
A column with no unit in its name, or an axis with no unit in the definition, is mapped but listed as "not checked"; a few
spellings of a unit (`rev/min` for `rpm`, `°F` for `degF`, `percent` for `%`) count as the same. The engine speed, load,
knock and fuel system columns are found by their exact name first, and one in another unit (`Knock sensor [V]`) is passed
over. Files are read only. On the Maps page, a table's "Drive overlay" does the same for the last recording (up to 32 MiB):
each cell shows its points, flagged cells are outlined red and say why when pointed at. It is not the same in every way:
the overlay does not check a limiter (that is `--limiter` on the command only), and its "stock" is the image's original
bytes as opened, not a stock file you choose (the command takes `--stock`).

On the Maps page, a table's "Live trace" (ICA-145) puts a green cursor on the cell the engine is working in, with a short
fading trail of the cells before it, while the window is connected and reading live values (Start on Tuning or on Live data). An axis
follows the live value of its unit: engine speed for rpm, engine load for %, road speed, intake pressure or coolant
temperature; the nearest breakpoint is the cell. Engine speed and road speed follow by unit alone; a %, temperature or
kPa axis follows only when the table's title names it (load, coolant or ECT, MAP or manifold), since those units are
shared by throttle, duty cycle and compensation tables, and the page says when no value follows. A reading the vehicle
stopped answering for more than 2 seconds is dropped (the page waits for live values). It only displays readings; nothing is written to a vehicle.

### A drive on a table's own axes

```sh
icarus logs histogram drive.csv IMAGE.bin FILE.xdf "Volumetric efficiency (fuel)" --x "engine speed" --y "engine load" \
    [--value "total fuel trim, bank 1"] [--min-hits 10] [--clamp]
```

Where a drive spent its time on one map or curve of a definition, on that table's own breakpoints as the image has them
(a definition is a TunerPro `.xdf` or an ASAM `.a2l`, as for `icarus show`). `--x` names the recording's column that goes
along the table's columns and `--y` the one along its rows: a name, or enough of one to fit a single column. A curve
has one axis and takes one of them. The recording's column and the table's axis have to be the same quantity in the same
unit; Icarus does not convert between them. The first lines give the column's name with its unit beside the axis's
first and last breakpoint and the unit the definition gives the axis (or say it gives none), so a mismatch shows.

- **Each reading is counted once**, in the cell whose breakpoints it is nearest to on each axis (exactly halfway goes to
  the later one). The first table is the count in every cell.
- **`--value`** adds a second table: that column's mean in each cell. Any column of the recording can be named, and the
  derived ones too (`"total fuel trim, bank 1"`, short + long term). A cell is left blank unless `--min-hits` readings
  (10 unless you say) had the value: a cell a drive touched twice says little.
- **Left out and counted**, each in the line above the tables: readings while the engine warms up (coolant under
  158 °F), in fuel cut while coasting, and with the engine at 400 rpm or under (key on, cranking, a stall), by the
  rules the drive summary uses for its trims, so the same recording gives the same warming-up and fuel-cut numbers in
  both (a reading can be in more than one of the three); readings with no number for an axis (never counted at 0); and
  readings past the first or last breakpoint of an axis. `--clamp` counts those last ones in the edge cells instead;
  they are still said. Whether the edge cell is the one an engine computer uses past its last breakpoint depends on the
  engine computer, and no definition says.

### What an A/B question still needs

```sh
icarus logs experiment "91 vs 87" "91 E0" "87 E10" [--min-seconds 60] [--vin VIN]
icarus logs experiment "91 vs 87"       # run it again
icarus logs experiment                  # the ones kept
```

Each side is a fuel tag (matched on each recording's estimated blend, within 0.5 octane and 2 points of ethanol; "87"
alone takes any ethanol) or recordings separated by commas (`drive-a.csv,drive-b.csv`). For each engine speed and load
group of the timing table, at the conditions compared (warm, closed loop, running), it adds up how many seconds of driving
each side has (each row counts for the time to the next one, a second at most) and says what is still missing: "20 s more
at 60-80 % load, 1,800-2,600 rpm, on 87 E10 (has 40 s)". A group needs both sides once both have reached it (10 rows each,
enough for compare to show a value) or one side has the minimum there; a group only one side touched briefly is listed as
seen, not needed. Done when every group that needs it has the minimum (60 s unless `--min-seconds`) on both sides. The
experiment is kept in the vehicle's folder, `experiments.toml`:

```toml
["91 vs 87"]
a = "91 E0"
b = "87 E10"
min_seconds = 60.0
```

### Observed maps: what the stock tune does, from my drives

```sh
icarus logs observed                          # every recording of my vehicle, as compare --by-fuel scans them
icarus logs observed --vin VIN                # another vehicle's (with recordings named, --vin is refused)
icarus logs observed drive-A.csv drive-B.csv  # or the ones I name (each drive once)
icarus logs observed --by-fuel                # a side a blend, side by side, with the differences
icarus logs observed --min-count 20 --csv ~/maps   # a stricter minimum, and each table as a CSV file
```

Without reading the engine computer's software, this works out what the tune does from what it reported while I drove.
Nothing is sent to the vehicle; only recordings are read. The tables, each cell the median of its readings and how many:
ignition timing (PID 0E; Toyota's "Ignition advance (7E0 21 03)" only when no recording has PID 0E) and knock retard
("Knock feedback value" and "Knock correction, learned value") by engine speed and load; the intake and exhaust cam
timing of bank 1 (the VVT target angles and the change angles); commanded lambda (where it goes rich is power
enrichment) and each bank's wide-band lambda; the throttle commanded for each pedal position and engine speed (the
drive-by-wire map); the shift points (road speed at each upshift, downshift and on/off lock-up change by the same pedal's
bands, corrected by the vehicle's saved tires, else as reported and said so); and the speed limiter and rev limit as
`logs limits` finds them. Only rows with the engine warm and running count, and the engine maps leave out fuel cut and
the second either side of it, and the second after the pedal is let up. Shift points are grouped by how far the pedal is
above its rest, since a pedal sensor does not rest at 0. Columns are found by their names and PIDs, and each table reads one column over every
recording: a value kept in two columns (PID 4C and PID 11, PID 49 and Toyota's own pedal, which rest at different
readings) is never mixed, and a recording that holds only the other is named as not pooled. A table whose columns no
recording holds is skipped and said so. The Logs page has the same tables under Observed maps, the medians colored as a
map; it reads each recording once, beside the window, and groups them by blend again without reading them again.

These are **observed behavior, not the calibration itself**: a table holds only the conditions I drove, a median is what
the engine computer did there with every correction it was making at the time, and a cell with fewer readings than the
minimum (10, `--min-count`; 3 for a group of shifts) is left blank with its count shown, because so few readings are not
trustworthy. A thin cell is a place to drive more, not a value. `--csv DIR` writes into a new folder in DIR named for
now (`observed-2026-12-08_201500`), never over files written before, and is refused inside a git repository (a relative
DIR judged from the folder I run it in): tables worked out from a real vehicle's drives stay out of repositories, as the
drives do.

### Events: a lock, a door, the gear

```sh
icarus logs events drive-A.csv          # the first 40; --all lists every one
icarus logs events doors.csv            # an icarus obd data --every 500 --csv doors.csv recording
```

Each change of a state-like value in a recording, with its time, the speed in mph, engine speed and the other state-like
values at that moment: "0:42 driver door: closed -> open (speed 0 mph, engine 700 rpm, door lock unlocked)". A value
is state-like when its column names no unit and its readings are words (a module value with named states: locked,
open, 4H, D) or whole numbers that are not a counter (a 0/1 A/C clutch bit, a gear number), at most 8 different ones. A
counter is a value named for counting ("count", "counter", "cycles"), such as a misfire count. A gear read once on the way
from one to a third is listed, a value two modules give is listed once, and beside each change stand only the values that
changed in the recording. A column whose name ends in a unit
in brackets is never one, the empty `[]` included: every standard value is written that way, so engine speed, a
temperature or the warm-ups since the codes were cleared never are. A state counts only once it holds for two reads of
that value in a row, the first state too, so a read glitch (closed, open, closed), even on the very first read, is no
event; how many were passed over is said. The same list stands under a recording's summary on the Logs page and in `icarus mcp`'s `drive_logs`,
also for a file of module values alone, which has no trims or speed to summarize.

### What limited the vehicle

```sh
icarus logs limits drive-A.csv
```

Each stretch of a recording where the pedal was held open and the engine computer held the engine back, as what it
looks like, with when it was, the speed in mph and the readings that say so: "at 12:05 for 6.0 s: looks like the vehicle
speed limiter: 93 mph (150 km/h) as the vehicle reports it, this recording's highest, at 4500 rpm; pedal 85 %, throttle
20 %, held back in 12 of 12 readings". A verdict is always "looks like": one recording shows what happened, not why.
The same lines stand under a recording's summary on the Logs page and in `icarus mcp`'s `drive_logs`, with the rules and
their numbers in a line after them ("Judged by ...").

Nothing is named without a sign of the engine being held back, all with the pedal 30 points or more above its rest
reading in the same recording: the throttle held back (its rise above its own rest reading a third of the pedal's or
less), a cut (timing falling 4° or more between two readings with the pedal no further down, or a front wide-band
sensor at lambda 1.5 or more or commanded lambda under 0.6: fuel cut, as `logs wot` counts it), and, for the rev
limit, engine speed falling 100 rpm or more and coming back. A flat
speed or a flat engine speed alone is all the engine had on that grade, and is never named. What the signs are taken for:

- **the rev limit**: at this recording's highest engine speed (5,000 rpm or more), flat, over four readings and a second
  or more. A pull that passes through on its way to a shift, a slow climb that ends with a lift and a grade held at
  high engine speed are not it;
- **the vehicle speed limiter**: at this recording's highest road speed (within 5 mph, so a limiter that hunts is one
  stretch; 31 mph or more), over two readings and a second or more. A limiter caps the speed, so the same signs at a
  lower speed are not it;
- **the throttle held back** anywhere else, over three readings and 2 s or more: traction or stability control, torque
  management, a fault mode. The recording does not say which.

A recording's rows may be a twentieth of a second apart or more than a second, so every rule asks for a count of
readings as well as a time, and when nothing is found the line says how long a limit would have had to last to show at
that recording's pace ("none found lasting 2.4 s or more (a row every 1.20 s; ...; a shorter touch would not show)"):
a shorter touch falls between the rows, and that is not the same as none. A recording without an accelerator pedal
column says that it cannot tell; one with a pedal but no throttle, timing or lambda column says the speed limiter
could not be judged. The speed is the one the vehicle reports (PID 0D), which the dash needle may not match. A diesel's
rev limit under 5,000 rpm is not named. For recordings of closed-course or otherwise lawful runs.

### The reported speed's error over a whole drive

```sh
icarus logs speedo drive-A.csv          # a recording made with GPS (the GPS setting, or icarus record --gps SOURCE)
```

`icarus gps speed` (below) compares while I hold a steady speed. This takes a whole drive recorded with GPS instead,
speeding up and slowing down included: it fits the speed the vehicle reports (PID 0D: what the engine computer shifts
and limits by; the dash needle is driven separately and may differ) = k x GPS speed a moment earlier, by least squares
over every GPS fix above 19 mph, trying each lag from -0.5 to 1.5 s in steps of 10 ms and keeping the one that leaves
the least. It says the error in percent, what the vehicle reports at a true 65 mph, the factor from the reported speed
to the real one (what `icarus tires` works out from the sizes and gears), how long the vehicle's reading trails GPS, and
the spread left after the fit in mph. A recording repeats a GPS fix in its rows until the next one comes, so only a row
whose fix changed counts, and when that fix came is known only to within a row: the lag is said with how far off it may
be (half a row: 25 ms at 20 rows a second, half a second through an adapter that gives a row a second), while the error
itself holds to a few tenths of a point even then. Fewer than 30 fixes above 19 mph give a message and no figure; one
steady speed gives the error but no lag, and says so. The Logs page and `drive_logs` show the same line for a recording
with GPS.

### Trip figures

Under a recording's summary on the Logs page and in `icarus mcp`'s `drive_logs`: how far, how much fuel, mpg, how long
idling and its share of the engine's running time, the stops and the longest, the average and top mph, and the hardest
acceleration and braking (the largest rise and fall of the speed over 3 s, in mph a second). Most of them are
estimates, and every line says so and what it rests on:

- **How fast it was recorded** is in the rows themselves: rows a second and how many numbers each holds on average, for
  older recordings too. Live data shows its readings a second while it reads.
- **Distance** is the speed the vehicle reports integrated over the drive, multiplied by the factor for the tires saved
  for it (`icarus garage tires`): the reading is right only on the tires and axle ratio it left the factory with. A
  recording made with GPS has the distance between its fixes beside it.
- **Fuel** is the engine computer's own fuel rate (PID 5E) where the recording holds it, else mass air flow / (the
  air/fuel ratio x commanded lambda), with nothing counted in fuel cut or with the engine off. The ratio and the weight
  of a gallon are the blend's the drive ran on, from the fuel log (below): gasoline is 14.7:1 and about 6.2 lb a gallon,
  ethanol 9.0:1 and about 6.6 lb; the ratio is mixed by ethanol's share of the mass and the weight of a gallon by its
  share of the volume; with no blend known it is gasoline, and the line
  says so. Without commanded lambda it is taken as 1, which reads low under load, and the line says that too. The
  vehicle's correction from the pump (the fuel log, below) is applied when it has one, else the line says why not.
- **A stop** is the vehicle at a stand (under 1 mph) for two readings or more after it reached 5 mph; the stand a drive
  starts from is not one.

The speed is read at the wheels, so wheelspin and a locked wheel read in it, and so does a reading gone wrong: a reading
that would mean more than 1.2 g speeding up or 1.5 g slowing down from the one before is left out of every speed figure
and counted in a line of its own. Rows more than 5 s apart (the adapter dropped) are not read across, and the time left
out is said; a row whose time is not a number or goes back is left out and counted.

### Acceleration and braking times

Also under a recording's summary on the Logs page and in `drive_logs`, found by themselves: 0-60, 30-60, 40-70 and
50-70 mph, 60-0 with the stopping distance in feet, and the 1/8 and 1/4 mile from a stand with the speed at the line.
For each, the best and the last ("1/4 mile: best 15.5 s at 104 mph (at 312 s; 2.0 rows a second, up to 0.55 s apart:
good to about ±0.28 s)"):

- A launch is the speed leaving a stand of more than one row, a rolling run the speed rising through its lower mark, a
  stop from 60 the speed falling through 60 to a stand of more than one row.
- A run ends unfinished when the speed gains less than 2 mph over the last 3 s (loses less, on the way down), which a
  pause for a shift does not, and a run from a stand may take 30 s at most, a rolling run or a stop 20 s: a pull-away
  that settles at a cruise is no 0-60 and no quarter mile.
- A time a vehicle cannot make is no run: past 1.2 g on average speeding up, a 60-0 under about 1.8 s or in under about
  80 ft (1.5 g), a quarter mile under about 8.3 s; nor is a run with fewer than two rows inside it. One whose rows are
  half its time apart or more is listed as read from too few rows and never called the best.
- A run whose speed fell back more than 1.5 mph on the way (more than two of the reading's 1 km/h steps, so a shift's
  one-step blip is not it) is still timed and marked **split**, and never called the best: with only split runs the
  line says "no clean run". One that falls back under its lower mark is no run. A recording of GPS alone has its runs
  too.
- The speed is GPS speed when the recording has it, else the vehicle's own corrected by its saved tire factor: a
  vehicle's reading is off when its tires or gears are not stock. The vehicle's speed is read at the wheels, so
  wheelspin and a locked wheel read in it: readings that break from the ones around them past 1.2 g speeding up or
  1.5 g slowing down (one reading, or a dropout of several) are left out and counted.
- Each crossing is read on a straight line between two rows, so each time is given to a tenth of a second with the
  rows (or GPS fixes) a second behind it and the widest spacing between them: the time is good to about half that.
- Road grade is not taken into account: a run uphill reads slow, downhill fast. For closed-course runs.

## The fuel log

```sh
icarus fuel add --grade 87 --ethanol 10 --gallons 14.2 [--odometer 84210] [--date "2026-11-20 14:05"] [--note TEXT] [--vin VIN] [--tank 21.1] [--before "91 E0"]
icarus fuel list [--vin VIN]
```

Each vehicle's fill-ups, in `fuel.toml` in its folder (the Garage page's Fuel log card adds and lists them too). The file
is plain and meant to be edited by hand when I like:

```toml
tank_gallons = 21.1        # what the tank holds; a 2016-2023 Tacoma's 21.1 is used without it

[[fill]]
date = "2026-11-20 14:05"  # local time; a date alone counts as the start of that day
grade = 91                 # octane as the pump shows it (AKI)
ethanol = 0                # percent by volume (E10 is 10)
gallons = 14.2
odometer = 84210           # miles, optional
note = "after the E15 tank" # optional
before = "91 E0"           # optional, the first fill-up only: what was in the tank before it
```

A key the file does not know (a typo such as `ethonal`) is an error, said, and the file is left as it is; nothing is ever
written over a log that does not read. The window and `icarus fuel add` add a fill-up to the file as it is on disk at that
moment, the vehicle's folder locked meanwhile, so one added by the other or by hand is kept.

Each fill-up is taken to fill the tank: what was left (the tank's size less the gallons added) keeps the blend before it,
and the gallons added mix in by volume, octane and ethanol alike (a linear estimate). Before the first fill-up logged the
leftover is not known, and that is said, not guessed: the estimate is over the part of the tank that is known, with the
unknown share beside it, and no blend is named while more than 10 % of the tank is unknown. When I know what was in the
tank before the first fill-up I log, `--before "91 E0"` (the Fuel log card's "In the tank before", shown only then) says
so: the leftover is taken as that blend, and the line says it was taken as stated. For a vehicle that is not a
2016-2023 Tacoma, the first `fuel add` asks for `--tank GALLONS` once and keeps it. With `--vin` left out, the one vehicle
with a folder is meant. A drive recorded (the window's Record drive or `icarus record`) on a vehicle with a fuel log names
the tank it ran on (the last fill-up at or before its start) and the estimated blend in its first lines:

```
# fuel: tank 87 E10; filled 2026-11-10 17:30, 15 gal; blend 88 E7 (estimated 88.2 AKI, 7.1 % ethanol)
```

The line is worked out as each part file begins, so a fill-up logged during a stop for fuel (the engine off, then on
again: a new part) names the tank the next part runs on. Reading a recording (`logs compare`, `--by-fuel`, an experiment,
the Logs page's Compare) works the tank out again from the fuel log as it is then, by the recording's `# vehicle:` line
(or the vehicle's Logs folder it is in) and its `# began:` time, so a fill-up logged at home after the drive counts; the
`# fuel:` line it was recorded with is used only when that cannot be done (no vehicle line, no fuel log). A fill-up logged
with a date and no time names no tank for the drives of that day: it is not known whether they were before or after it,
and that is said. When every recording is scanned (`--by-fuel` with no files, a tag side of an experiment), one that does
not read or holds no rows is skipped and named, and each drive is read once (a `-redecoded` copy in place of its original).

**The fuel estimate against the pump.** Since each fill-up fills the tank, its gallons are the fuel used since the one
before, and the pump's gallons over what the drives recorded between two fill-ups estimated (Trip figures, above) is
that tank's ratio. A ratio says something only when the recordings hold all the fuel the tank gave, so a tank counts
toward the correction only when:

- both fill-ups give the odometer (`--odometer`), the second above the first, and the miles the recordings read (by
  the speed as the vehicle reads it, as its odometer counts) are 90 % to 110 % of the miles between them;
- every drive in it has an estimate, all from one source (air flow with commanded lambda, air flow without it, or the
  fuel rate), with no more than 2 % of their time lost to gaps between rows;
- every drive in it says it is this vehicle's (an older recording in the shared folder with no `# vehicle:` line could
  be another vehicle's while others are in the garage);
- no drive began on the day of a fill-up logged with no time, and none ran on past the second fill-up's time;
- its ratio is within 0.8 to 1.25 (outside that, a fill-up did not fill the tank or a drive was not recorded).

A tank that misses one is listed with why and moves nothing. What it cannot see: the 90 % to 110 % window lets a
counting tank's recordings miss up to about a tenth of its miles, so a tank can be off by up to about 10 %; and fuel
burned while nothing was recorded and the vehicle did not move (a warm-up, a remote start) moves no odometer, so it
reads as the estimate being low. `fuel add` without `--date` logs the fill-up as now, and says so: a fill-up logged
later than it was made puts the drives in between on the wrong tank.

The correction is worked out apart for each source (they are off in different ways), the counting tanks' ratios
weighted by the gallons each estimated; with no counting tank an estimate stays as it is (x1.000), and its line says
what it takes. A tank counts only while its two fill-ups are in a row in the fuel log as it is now, with the gallons and
odometer readings it was worked out from, so a fill-up added late between two, taken out, or edited by hand ends the
tank at once. `fuel add`, `fuel list` and the Fuel log card (which does it beside the window, as a fill-up is added and
when the card opens) work out the tanks that do not count yet, reading only the recordings that began in them, so
fill-ups logged earlier and recordings copied in later are picked up. The tanks are kept in `fuel-correction.toml` in
the vehicle's folder (written whole, with the folder locked, as the fuel log is); a counting tank stays there after its
recordings are deleted. `fuel list` and the Fuel log card show the corrections and each tank, and the Logs page picks up
a new one, and a tire change, by itself.

## A rough dyno (ICA-122)

```
icarus dyno setup [--vin VIN] --weight LB --area SQFT --cd CD [--crr 0.012] [--rotating PCT] [--limit RPM]
icarus dyno pull --adapter A [--vin VIN] [--label TEXT] [--gps SOURCE] [--seconds N] [--no-limit]
icarus dyno log FILE [--vin VIN] [--label TEXT] [--prefer-gps] [--nosave]
icarus dyno list [--vin VIN]
icarus dyno compare BEFORE AFTER [--vin VIN]
```

Did a change gain power? A pull from a steady low speed in one gear, up the rev range, gives wheel horsepower and torque
against rpm from how fast the vehicle accelerates (mass, air drag and rolling resistance: standard physics). It is an
estimate, and every result says so; its use is comparing runs of the same road, load and weather, never a number to quote.
**Pull only on a closed course, and never run past the rev limiter** (setting my engine's limit with `--limit` makes the
recorder stop 300 rpm short of it and leaves points near it out; it cannot stop the driver, who lifts). `pull` refuses to
start with no limit saved unless I say `--no-limit`, and then warns. `--seconds` is held to 1 to 300. A speed from GPS or from
the vehicle is used for the whole pull, never mixed. The test pulls are simulated with the same force model the analysis
uses, so they check the arithmetic, not the physics: repeat real runs agreeing within their bands is still to be shown.
`log` takes a pull where the throttle reads 70 % or the pedal 90 %, or the vehicle's own pedal figure (`icarus garage
pedal`); with none found it says whether the engine speed never climbed that way or it did short of full throttle.

- The vehicle's weight with driver and fuel, frontal area, drag coefficient and rolling resistance are entered once and kept
  per vehicle in `dyno.toml` in its folder (the Tools page's Rough dyno card enters them too).
- `pull` asks only for engine speed and road speed (and reads intake air temperature and barometric pressure once), as fast
  as the link answers; with `--gps` the road speed is GPS speed. With the gear ratios and tires entered (`icarus garage
  gears`, ICA-119) and one gear holding through the pull, speed is worked out from engine speed, which is finer than PID 0D's
  1 km/h steps; otherwise the vehicle's own reading is used and the error band says what that costs.
- Power is corrected for air with an SAE J1349-style factor (99 kPa, 77 F; humidity is not read, and it assumes a naturally
  aspirated engine); without both readings it is not corrected, and says so.
- Each run states an error band: 5 % for the entered mass, drag and inertia, added in quadrature to what the speed's steps do
  to the acceleration. Runs are kept under the vehicle's `Dyno` folder; `compare` (and the card, which overlays two runs on
  one graph) says whether the change is larger than the two bands together, and when it is not, that no difference was shown.
- `log` finds the pulls in a drive recording (engine speed climbing 1,000 rpm or more at 200 rpm a second or faster, at full
  throttle when the log has it) and works each one the same way.

## Live values to RealDash (ICA-245)

```
icarus realdash serve --adapter A [--bind ADDR[:PORT]] [--every MS] [--count N]
icarus realdash xml [--out FILE]
```

Serves the live values (engine speed, speed, coolant and intake air temperature, throttle, load, manifold pressure, air flow,
timing, voltage, barometric pressure, fuel level, fuel trims, oil temperature, pedal) over TCP as RealDash CAN frames (the 0x44
frame, ids 3200 to 3203, four 16-bit values each), for RealDash on a phone or tablet or a Pi dash. `xml` writes the channel
file RealDash loads. The format is from RealDash's own protocol description (janimm/RealDash-extras, Unlicense; nothing
copied; the channel file's attributes are the ones its description-file page documents). It binds only the address I name
(127.0.0.1 without `--bind`; `0.0.0.0` only if I type it) and serves at most 8 dashboards, each with its own writer, so one
that stops reading is dropped without slowing the rest. Read-only towards the vehicle: only the ordinary service 01 reads go
out (for the PIDs the vehicle says it offers), and whatever the dashboard sends back is thrown away. `--every` is at least
20 ms; a few failed reads in a row are ridden out (the last values keep going, and RealDash shows a frame offline after 3 s
without one), and serving stops after 5. A value never answered shows as 0 in a frame that has others, and a frame with
none yet is not sent.

## Maintenance log

```sh
icarus garage service [VIN] add KIND [--miles N] [--date 2026-11-29[ 14:30]] [--note TEXT]
icarus garage service [VIN] list
icarus garage service [VIN] interval KIND [--miles N] [--months M]     # KIND off: no interval
icarus garage service [VIN] due [--miles N]
icarus garage service [VIN] compare KIND|DATE [--drives 3] [--min-rows 10]
icarus garage service [VIN] odometer [--adapter A]
```

Each vehicle keeps the services done in `maintenance.toml` in its folder, a plain file I can read and edit by hand. The
VIN may be left out while the garage holds one vehicle. Kinds: `oil` (oil and filter), `spark-plugs`, `air-filter`,
`fluids`, `brakes`, `tire-rotation`, `sensor`, `fuel` (a fuel change) and `other` (which needs a `--note`); a few plain
words are taken too ("spark plugs", "plugs", "oil and filter"). The date and time are now unless given (the window's
card fills in now too); the time places the drives of that day before or after it, and logging a service says how many of
that day's drives began after it ("1 drive on 2026-11-29 began after 14:30: it counts as after it"). The file:

```toml
[intervals.oil]          # whichever comes first
miles = 5000
months = 6

[[service]]
kind = "spark-plugs"
date = "2026-11-29 14:30" # or "2026-11-29"
miles = 84213             # the odometer then, in miles (optional)
note = "NGK"              # optional; other needs one
shop = "my driveway"      # a key of my own: kept
```

Keys of my own, anywhere in it, are kept when Icarus saves; comments are not (the file's first lines say so). Each save is
written whole into a new file and renamed over the old one, and the window and the command line take turns on it (a lock
beside it), so neither loses the other's change.

`due` gives each kind with an interval against the odometer now (`--miles`, else the highest one logged or the Garage
page's miles, said which) and today's date: overdue, due soon (within 500 miles or 30 days), ok, or none logged yet. The
odometer is always typed in. A reading the vehicle gives is only offered for me to confirm: `odometer` lists the newest
recording's odometer column (standard value A6, or the module-data set's odometer, in km or mi; a value of unknown unit is
never offered) and, with `--adapter`, reads the vehicle's own (A6 and the set's odometer value, from the vehicle whose VIN
it is only); `add` without `--miles` asks about the newest recording's reading at a terminal and only says it otherwise.
Icarus reads an odometer and never changes one.

`compare` runs the drive comparison (Comparing drives, above) around a service: the last 3 recordings before it pooled
as "Before spark plugs" (every row counted once, so a long drive weighs more than a short one) against the first 3 after
it as "After spark plugs", with misfire counts before and after when the recordings carry them (a module-data value whose
name says misfire count; how much each rose over the drives that carry it, and how long those drives were). A count
that falls back during a drive is one that starts again, so no total is given for it: the readings above zero of every
drive that carries it are listed among how many readings there were, with in how many of those drives it falls back.
A side says how many of its drives carry a count when not all do ("2 of 3 drives"). A count the vehicle never answered
is listed as not recorded, not as 0. When a
recording began is read from its `# began:` line (the recorder writes one in every part, so a part recorded after a stop
for the plugs counts after them), else from the stamp in a first part's name (`drive-2026-11-27_183005.csv`), else from
when the file was last written less its last row's time. Only the drives chosen are read whole. A drive is counted once:
the same file in two folders once, and a drive decoded again (`icarus record redecode`, `-redecoded.csv`) in place of its
original. A side with fewer rows at matching conditions than the minimum is said plainly, and a service with no time
leaves its own day's drives out, said too. It reads the vehicle's own Logs folder and `~/Documents/Icarus/logs`: a
recording's `# vehicle:` line (the name of the vehicle's garage folder, never the VIN; written for a named vehicle) leaves
another vehicle's drives out, a `# stand-in:` line (written when the drive was recorded on the simulated vehicle or a
replayed capture) leaves it out of every vehicle's, and when older recordings without the line are counted while other vehicles are in the
garage, it says so (an odometer offered from one says so too). KIND is the latest service of that kind; DATE the
services that day.

The Garage page's **Maintenance** card does the same for the vehicle shown: what is due (colored by how soon), a service
logged with its date, odometer and note (with **Use this reading** beside a reading offered: live A6 or the Modules page's
odometer from the connected vehicle when it is this one, else the newest recording's), each kind's interval, the services
logged, and **Before and after** on each one with the Compare view's tables under the service's name. What reads the
recordings runs beside the window, which never waits on them.

## Tires and gears

```sh
icarus tires P265/65R17 LT285/70R17 --gear 3.91 --installed 4.88
```

Taller tires: how far off the speedometer and odometer are (both cases: speed measured at the wheels, or at the
transmission output, where a regear counts too), what the stock and installed axle ratios act like, and which ratios bring
the stock feel back.

Saved for a vehicle (the Tools page's Save for this vehicle, or `icarus garage tires VIN P265/65R17 LT285/70R17 --at
transmission --gear 3.91 --installed 4.88`), its speed is shown corrected beside its own reading: on the Live data page,
and as a column of its own in `icarus obd live`. Tire sizes are nominal: with the real speed over the vehicle's reading known
from GPS or a measured mile, `--measured 1.05` uses that figure instead (it has to be within 5 % of the sizes' own, and goes
when another size is saved). The settings are in `~/.config/icarus/tires.toml`, by VIN.

### Gear ratios

```sh
icarus garage gears [VIN] 3.54 2.06 1.40 1.00 0.71 [--axle 3.91] [--tire 265/70R17] [--revs-per-mile 640]
icarus garage gears [VIN]         # what is entered, and each gear's engine speed at 60 mph
icarus garage gears [VIN] off     # forget it
```

The gear by ratio is worked out only from ratios I enter from the vehicle's service manual, never guessed: each forward
gear's ratio, first gear first (the Tools page's Transmission ratios field saves them too), kept in `gearing.toml` in the
vehicle's folder:

```toml
transmission = [3.54, 2.06, 1.4, 1.0, 0.71]   # first gear first
axle = 3.91             # left out: the axle ratio saved with the tires (the installed one after a regear)
tire = "265/70R17"      # left out: the installed tire saved with the tires
revs_per_mile = 640     # optional: the tire maker's figure, in place of the one worked out from the size
```

What the ratio can and cannot say. Engine speed over road speed (the vehicle's reading corrected as
`icarus garage tires` saved it) gives the ratio between the engine and the driveshaft at that moment. With the torque
converter locked that is the gear's own ratio, and it holds: a gear is named by ratio only where the ratio seen stays
within 2 % of one gear's (less where two gears sit closer than that) for three rows in a row. Stopped, under 5 mph, in
neutral, between gears, or with the converter unlocked and the slip moving with the load, no gear is named ("between
gears or converter slipping", with the ratio seen). But a higher gear whose converter slips *steadily* by about the step
between two ratios reads exactly as the lower gear locked (sixth 0.59 slipping 22 % is 0.72, fifth's ratio): the ratio
alone cannot tell the two apart, and every place a gear by ratio is shown says so.

The transmission's own gear value settles it. A recording that holds it (a module value whose name is a gear, whole
numbers within the gears entered; the recorder reads "gear" every sweep by default) gives the gear in use from that,
named with the column it came from, and the gear by ratio is shown beside it only as a cross-check, with the rows where
the two differ counted ("the transmission's in 6, ANOTHER in 6"). Live data and `obd live` read the standard values
only, so there the gear is by ratio, named once the ratio has held for three readings.

What is missing (no ratios, no axle ratio, no tire) is said with how to enter it. With a tire in `gearing.toml` but no
tires saved with `icarus garage tires`, the speed reading is used as it is, and `garage gears` and every summary say
so: on other tires or another axle ratio than it left the factory with, the reading is off and no gear will match. When
no gear is named at all while moving, the summary says to check the ratios and the tire's revolutions per mile
(`garage gears` shows each gear's engine speed at 60 mph to hold against the tachometer). Ratios out of order or a
number no vehicle has are refused, keys of my own are kept when Icarus saves, and a file that does not read is reported
and left as it is.

## GPS

Any GPS receiver that speaks NMEA 0183 (nearly all do): a USB one (`/dev/ttyACM0`, 9600 baud unless `@baud` is given), a
Bluetooth one (`bt:MAC`), a phone app that shares its GPS over the network (`tcp:HOST:PORT`), my phone on the USB
tether (`phone`, or `phone:PORT`), or my phone on the tether connecting or sending to this laptop over TCP or UDP
(`listen`, or `listen:PORT`); `sim` stands in. `ICARUS_GPS` sets the default.

```sh
icarus gps --gps /dev/ttyACM0                    # the fix, each satellite's signal, and what they say about the receiver
icarus gps --gps phone                           # the same from my phone on the USB tether
icarus gps --gps listen                          # the same, waiting for my phone to send over the tether (TCP or UDP)
icarus record --gps listen                       # a drive with positions from my phone, for this run
icarus gps speed --gps /dev/ttyACM0 --adapter A  # GPS speed against the vehicle's own, once a second, then the error
```

**My phone as the GPS, over the USB tether.** The phone needs USB tethering on (its cable plugged into the computer) and
an app that shares its GPS as NMEA 0183 sentences over the network (a TCP server on the phone); I have not tried any such
app with Icarus yet. With tethering on, the phone is this computer's gateway on a USB network interface, so `phone` finds
it by itself: it reads the routing table (`/proc/net/route`), takes the gateway of an interface whose driver is a phone
tether's (an iPhone's `ipheth`; `rndis_host`, `cdc_ncm` or `cdc_ether` for an Android phone), never a router's default
route, says which interface, driver and address it chose, and reads the stream from there on port 10110 (the port
registered for NMEA 0183 data), or the port the app uses (`phone:PORT`). When nothing answers it says why in plain words:
the phone answered but nothing takes connections on that port (no GPS-sharing app running, or the app on another port),
nothing answered at all (the phone not tethered, or no app running), or no tether interface with a gateway ("not
tethered"). Icarus only reads the stream: it sends the phone nothing. A GPS at `tcp:HOST:PORT` that does not answer is
said as a GPS (is the device sharing its GPS reachable, on that port?).

**My phone connecting to the laptop (`listen`).** My iPhone's GPS apps work only as a client: they connect to a host
and port over TCP, or send UDP datagrams to one. So `listen` waits for either, both at once on the same port; I never
have to choose. Icarus finds the iPhone's USB tether (the `ipheth` driver only: a dock or a USB Ethernet adapter is
never listened on), then listens on the laptop's own address there, port 10110 (or `listen:PORT`), over TCP and UDP,
with both sockets tied to that interface. It never listens on any other interface. The app's setup: client mode (TCP)
or UDP output, the laptop's tether address (shown on the Tools page), port 10110. On the Tools page, the choice is
"Phone connects to this laptop (USB tether)". Icarus takes only the phone itself (the tether's gateway): an iPhone's
hotspot puts its Wi-Fi and Bluetooth clients on the same network, and their connections and datagrams are dropped
unread. It holds one TCP connection at a time and only reads; over UDP, a datagram may hold one line or several, and
one over 2 KiB is dropped whole. It takes NMEA lines only (`$` or `!`, at most 256 bytes, checksums of exactly two hex
digits). With nothing valid for 5 s, it drops the connection (or stops counting the phone as sending) and waits again.
With no tether, it says so and looks again every 5 s, so it starts listening once the phone is plugged in. The Tools
page, `icarus gps` and a recording say whether it is waiting, connected (TCP), receiving from the phone (UDP), or has a
fix. If a recording already listens on the port, the Tools page says so; if only one protocol can be listened on (the
port taken for the other), it keeps that one and says which is missing. Icarus sends the phone nothing, over either
protocol, and never touches the firewall: letting the phone in is my own step, a rule for each protocol (incoming TCP
10110 and incoming UDP 10110 on the tether, from the tether's network only).

`icarus gps` diagnoses the receiver and its antenna: no sentences (wrong device or baud rate), garbled ones (a loose cable),
no satellites heard after a minute (the antenna disconnected, its cable damaged, or no view of the sky), only weak signals
(under 25 dB-Hz: the antenna or its cable), a 2D fix, poor precision. `icarus gps speed` is the speedometer check without
typing: a steady percentage off is a tire size or axle ratio change (`icarus tires` says which), and a vehicle that reports
no speed while GPS has it moving has lost its speed signal. The window has both on the Tools page (GPS: Listen 10 s, then
Use in the speedometer check). Positions are shown only with `--position`, and written only into a recording made with
GPS on purpose: `icarus obd live ... --csv FILE --gps SOURCE`, or a recording with the GPS setting on, add latitude,
longitude, GPS speed and elevation columns (empty while there is no fresh fix; elevation in meters, as every value in
the file is metric, and shown in feet where US units are chosen). Nothing is sent anywhere.
A vehicle that gives its barometric pressure gets one more column, "Elevation from barometric pressure (estimated)": it is
rough. The pressure comes in whole kilopascals, so it moves in steps of about 300 feet, and it carries the day's weather
(on my truck up to 270 feet off on average over a drive, 760 at worst): fit for a mountain pass, not for a grade.

**Measured acceleration from my phone.** `icarus record --accel phyphox` records the phone's accelerometer with a drive, for
part loads, ride and braking. The app is phyphox (free, iPhone and Android): open "Acceleration with g", switch on "Allow
remote access" in its menu and press play. I have not tried it with a real phone yet; it is built from phyphox's own
documentation and tested on a made-up phone.

```sh
icarus accel --mount x=right,y=forward,z=up      # at rest first: about 9.81 m/s² in all, and whether the mounting fits
icarus record --accel phyphox --mount x=right,y=forward,z=up
icarus record --accel phyphox:192.0.2.10:8080    # by its address (an iPhone's port is 80, an Android phone's 8080)
```

`phyphox` alone finds the phone on the USB tether, as `--gps phone` does. Every sample goes into a file of its own,
`Acceleration/<drive>-accel.csv` beside the drive: `time_s` on the drive's clock (good to some hundredths of a second) and
x, y, z in m/s² with gravity in them, with the source, the rate and the mounting named above. The axes are the phone's: x to
its right edge, y to its top, z out of the screen. Keep phyphox on the phone's screen while it records. A value the phone does
not give is left out, never written as zero, and a drive without acceleration says so. Icarus only reads: it never starts or
stops the phone's measurement. The connection is plain HTTP without a password (phyphox has none), so use the USB tether or my
own network. None of the adapters Icarus knows documents an acceleration sensor of its own.

**Recording with GPS is a setting.** The Tools page's GPS source and Live data's "with GPS positions" are kept (in
`~/.config/icarus/recording.toml`), and every recording follows them: the window's Record drive and `icarus record`, by
hand or as the service. `icarus record --gps SOURCE` uses another source for one run, and `--gps none` records without
GPS for one run; a source given to the window for one run (`icarus-app --gps SOURCE`, `ICARUS_GPS`) is used and not kept
unless I change it on the Tools page. Each recording says at its start whether it has positions (the window's recording
lines and a notice, `icarus record`'s start lines) and writes it in its `# gps:` line: the GPS and whether it had a fix as
the part began, that the GPS chosen did not open, that the recording settings did not read (with a notice), or that none
was chosen. A GPS that is missing or has no fix never holds a drive up: the drive is recorded without positions, and says
so. A GPS chosen in a guest session holds for that session only and is not kept, so no later recording opens it.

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
  file a `kind` once you know what it is. Such entries stay in the saved session: Icarus sends no test, setting or routine
  to a module behind a gateway yet, and adding one to the make's file is refused. On a make with an ordinary module at the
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

## Actuator tests (bidirectional controls)

Like the bidirectional controls of shop scan tools: Icarus asks a module to drive one output for a short while (throttle
to a set opening, cooling fan, fuel pump, a valve, the ABS pump) so the part can be checked.

```sh
icarus obd tests --adapter A                                   # the tests known for this vehicle
icarus obd test throttle --adapter A --value 30 --seconds 3    # asks "yes", runs, hands control back
```

In the window (Tests page) a test runs only while its button is held. The fence is in code (`crates/icarus-obd/src/
actuator.rs`): only output control goes out (UDS `2F`, KWP2000 `30`, the session and tester present they need); never
security access, routines, coding, clearing or programming; never airbag or occupant-detection modules, nor an
immobilizer, smart-key or certification module (`crates/icarus-obd/src/fence.rs`: by its address, whatever the test is
called); where the vehicle's profile names no airbag module (Nissan, GM, Stellantis... today), never a module the profile
does not name, which could be it (checked when the profiles load and again, by the VIN, before the test starts; settings,
service routines and clearing codes follow the same rule); conditions (engine off or running, vehicle stopped) checked before and every second during a test; at least
11.5 V; a time limit of at most 30 s; control handed back on every way out (release, time, condition, error, Ctrl+C,
closed window), and by the module itself if Icarus dies (its diagnostic session times out); every start and stop in
`~/.local/state/icarus/actions.log`.

The tests are data: `[[test]]` entries in a vehicle profile (module, protocol, output ID, on/off or percent, conditions,
time limit, warning, a live value to watch). Their IDs are each maker's own, so a profile carries only IDs from a source,
marked `checked = false` until seen working; none are in the built-in profiles yet. `sim:off` (the simulated vehicle,
ignition on and engine off) has five to try: fan, throttle, fuel pump, EVAP vent valve, ABS pump.

## Service functions (relearns, resets, TPMS, coding)

A maker's routines a module runs (UDS routine control, `31`): throttle, idle and steering-angle relearns, oil life and
battery resets, TPMS sensor IDs, injector coding. Each is a `[[service]]` entry in the vehicle's profile (module, routine
ID, its parameters, whether it needs the extended session, whether to wait for its result, its conditions, `wired` for
coding). None are built in for a real make: a routine ID is each maker's own, and an unverified one could start anything,
so they come from the maker's service information or from watching another tool run one on my own vehicle (`icarus learn`
and the Learning page turn a routine the tool starts into an unchecked entry; the Learning page adds it to the vehicle's file).

```sh
icarus obd services --adapter A                                   # the vehicle's routines, and what each needs
icarus obd service "Throttle relearn (simulated)" --adapter sim:off --yes   # runs one (without --yes: says what it would do)
```

Running one checks first: the definition (never an airbag module, nor a key module by its address), the Read-Only
switch, a cable for coding, the battery
at 12 V or more (under 12.4 V it runs with a note that a charger is safer: "Battery and charging"), its conditions (engine off, parked...). Only the session (10 01/03), tester present and that routine's
own start, stop and result requests go out; its result is asked for until the module gives it or the time limit stops it;
the default session comes back whatever happened, and every run is in `~/.local/state/icarus/actions.log`. `sim:off` has
two to try.

## Basic, Advanced and Tuning

The window starts at **Basic**: the vehicle, its modules' codes, live data, logs, the garage and the tools, for diagnosing and troubleshooting. On the Vehicle page, **Scan my vehicle** is one button from connecting to every module's trouble codes, each in plain words with how soon it needs attention (serious, check soon, can wait) and what to check first, most urgent first: a starting point, not a diagnosis. Under the codes it says which cylinders misfire and how sure (the misfire summary), or that the vehicle does not give enough to tell. The gear at the bottom of the side bar opens Icarus's own settings: **Advanced** adds the pages that control modules (Tests, Module settings, Learning, Bus), and **Tuning**, shown only while Advanced is on and turned on only after a yes, adds Tasks and Maps; inside it, the Maps page's **Expert** level shows the maps a definition leaves without a category too (kept with the levels). The same page holds the **units** (Imperial, Metric, both side by side, or as the system has it: Live data then shows "190 °F 88 °C"), the **theme** (the desktop's, dark or light), and what Icarus works with: the adapters and protocols, and the tuners and interfaces it recognizes by their USB IDs (the table in docs/INTERFACES.md). The choices are kept per computer in `~/.config/icarus/window.toml`. The levels only show and hide pages: every change to a vehicle keeps its own checks, and a vehicle set to Read-Only in the Garage stays read-only at every level. The command line has everything. `icarus-app --page settings` opens the gear's page, `--page module` the Module settings page.

## What each vehicle answered

Every request Icarus sends to a single module, and what came back (data, a refusal and its reason, or no answer), is kept in
the vehicle's record: `record.json` in its garage folder (the simulated vehicle's in Icarus's state folder), one entry per
module and request with how often it was asked, when, and through which adapter. The window keeps it as it reads; the
command line after each command that asked single modules (it reads the VIN once to know the vehicle). What a vehicle
refuses, and why, is data a later connection learns from: a read it refused for good (service not supported, sub-function
not supported, an identifier that does not exist there) is not asked again, and the same refusal comes back without asking;
a busy or conditional refusal is asked again, and nothing about security access, tests, clearing or writing is ever
skipped. `--fresh` (or the Modules page's every-request-ID scan) asks everything again. A module reflashed or replaced
may have what it refused before, so it is asked again once, by itself: when the calibration read at connect (the window,
`icarus record`) is another than the one last seen, the refusals of the modules whose calibration changed are asked
again; and when a module's identity (its part, software or hardware number) answers otherwise than the record last saw,
the module's refusals are asked again from there on. For that the record keeps each identity answer as a checksum, never
the value; a value that changes again on the next read (a counter, a time stamp) changes by itself, and is not taken
for a new module until it reads the same twice in a row. What a module still refuses is spared again from the next
connection. An older Icarus that rewrites `record.json` (a fallback build) keeps none of this: the checksums and the
marks of what is to be asked again are dropped, so a module changed before that is not asked again unless its
calibration or identity changes again (`--fresh` asks everything). It stays on this computer: nothing of it goes into this
repository.

## Module settings

What dealer tools call customizations: a feature a module keeps switched on or off, or a value it keeps (a chime, a lock
behavior, a light). Icarus learns them by watching such a tool change one on my own vehicle (previous section), and then
changes them itself, on the Module settings page (asks first, with the value now and the one chosen) or:

```sh
icarus obd settings --adapter A                                # the settings known for this vehicle, and each one's value now
icarus obd setting "seat belt chime" off --adapter A           # asks "yes", keeps the value before, writes, reads it back
icarus obd setting-undo "seat belt chime" --adapter A          # back to what it was before its last change
```

An undo takes the setting's own last change from the log: the line with its name, module, identifier and mask, never a
change of another setting on the same identifier. A setting never changed (or renamed since) has none: "no change of NAME".
An undo goes ahead only while the module still holds what that change left (its own bits): a log names no VIN, and some
are shared (a bench label's, and the simulated vehicle's and replayed captures', which a vehicle without a readable VIN
uses too), so another module's old value is never written to this one ("the module now holds X, not the Y this change
left: not undone"). A log in that shared folder is never undone on a real vehicle.

The fence is in code (`crates/icarus-obd/src/settings.rs`): only reading and writing one data identifier goes out (UDS
`22`/`2E`, KWP2000 `21`/`3B`, the session they need and tester present); never security access, routines or programming;
never airbag or occupant-detection modules, immobilizer or key settings, or odometer values, and nothing at all (not even
a read) in an immobilizer, smart-key or certification module, by its address. A change needs a wired adapter
(not Bluetooth or Wi-Fi), the battery at 12 V or more (under 12.4 V it goes ahead with a note that a charger is safer), and its conditions (by default engine off and parked). The value
there before is read and written to the vehicle's `Logs/settings-changes.tsv` before anything is written; the new value is
read back, and if the module did not take it, the old one is written back. Only named values from the profile can be
written: a value never seen on the vehicle goes into its profile first, by hand. A change in the extended session ends
with `10 01` whatever happened (unless the module refused `10 03`), and if the module does not go back, Icarus says so
loudly: it leaves the session by itself a few seconds later. A change made with that warning is said as made ("Changed,
but: WARNING ..."), with the way back, and `icarus obd setting` then ends in an error. `10 03` and `10 01` count only
with their own session echoed, and a Ctrl+C during a change only marks the run, so the module is put back before the
program ends (a second Ctrl+C ends it at once). A numeric setting takes a number within
the range its profile entry gives, and nothing outside it. Every change is in
`~/.local/state/icarus/actions.log`.

Settings are data too: `[[setting]]` entries (module, protocol, identifier, named values, whether the module needs the
extended session, conditions). A module may pack several settings into one identifier, each in its own bits: such a
setting has a `mask` (`mask = [0x0C]`, as long as its values). Its change writes the value read just before with only
those bits replaced, its read-back and put-back look only at them, and its undo puts back only them (the change log keeps
the mask), so changing or undoing one never puts another back. None are in the built-in profiles: each maker's are its
own, and each module's differ by model and year, so they come from watching a tool on my own vehicle.

A setting can be a number instead of named values: `number = { bytes = 2, min = 30, max = 180, scale = 1, unit = "km/h" }`
in place of `values` (one or the other, never both). The number is unsigned and big-endian, and stands for the stored
number times `scale`, in `unit`. With a `mask`, the number sits in the mask's bits and the other bits stay as they are.
It reads back in its unit, in mph or °F where the unit converts and US units are the custom here. I type it with a unit
(`icarus obd setting "speed warning" 45mph`, or `72kph`, `72F`); where the unit converts, a bare number is refused, since
it could be read either way ("name the unit"), and where it does not (seconds, a count) a bare number is taken. Icarus
writes the stored number nearest it, and refuses it, before anything is sent, when that is outside min..max. An undo puts
back the exact bytes the change log kept, even a module's own value outside the range (00 00 for "off"). It goes through
the same checks, change log, read-back and undo as any setting. Odometer and immobilizer values are never changed this
way either: nor a number named for a distance, a total or a trip, nor a distance (km, mi, m, ft, yd, spelled out or
scaled, as in "0.1km") of 3 bytes or more or reaching 10,000, nor a number of 3 bytes or more in no unit or one Icarus
does not know (a "K factor"). A stored number stays at or below 2^53, where it is exact.

A numeric setting goes in the built-in profiles or in my `MAKE.more` beside `MAKE.toml`, never in `MAKE.toml` itself: an
older Icarus would refuse that whole file (and the key modules it fences with it). One written there by hand is left out,
with a message saying it goes in `MAKE.more`.

`sim:off` has seven to try: the cluster's seat belt chime (UDS), the ABS module's buzzer (KWP2000), the cluster's auto
door lock and interior light fade, which share one identifier, and three numbers: the speed warning (km/h), the cabin
temperature at start (°C) and the dome lamp delay, which sits in the bits the lock and the fade leave free.

## Module data (each module's own values)

What a dealer tool shows as a module's data list (Techstream, DDT2000): transmission fluid temperature, knock correction,
wheel speeds... values the standard OBD-II list does not have. Icarus reads them, for any make, from definition files: each
says which read-only request to send a module and what the bytes of its answer mean. Icarus ships no third-party data; you
import a file you downloaded. The window reads them too (Modules page: Module data, "Read module data"), and so can Sarina
or another assistant (`icarus mcp`'s `module_data`), with the same set chosen the same way and the same gates:

```sh
icarus import obdb ~/Downloads/Toyota-Tacoma/signalsets/v3/default.json   # an OBDb signal set (github.com/OBDb)
icarus data get Subaru Forester                 # OBDb's set for a make and model, downloaded and imported (or --adapter A)
icarus import abrp ~/Downloads/ev-obd-pids/hkmc/Ioniq5.json --model "Ioniq 5"  # an EV's PID list (A Better Routeplanner)
icarus data                                     # the sets you have; icarus data SET --module 701 lists one module's values
icarus obd data 701 --adapter A                 # the transmission's values now (US units where those are the custom)
icarus obd data 700 701 --adapter A --every 1000 --csv drive.csv   # watch them, paced, into a CSV
icarus obd data --raw --adapter A                # each answer's bytes too, to work out an odd value later
icarus obd data --check 701 VALUE_ID --note "matched the gauge" --adapter A   # mark a value as right on this vehicle
```

A downloaded set often covers several engines and years, so a value can be read with another engine's layout and still look
like any other number. Icarus holds each against what the vehicle itself says by standard requests: the fuel it burns, the
distance since its codes were cleared, the engine computer's odometer where it gives one, and its coldest standard
temperature. One that cannot be true is still shown, with `looks wrong` and the reason, and an odometer marked so is not
offered to the maintenance log. A value without the mark is not thereby right; `--check` is for that, and a value I have
checked is not marked.

An import goes to `~/.config/icarus/data/SET/` (a `set.toml` and one TOML file per module, which can also be written by hand
and checked with `icarus data check FILE.toml`). The set is chosen by the VIN's make, the model year and the model (the
vehicle's name from `icarus garage`, else the model its VIN names: Icarus knows the common Subaru, Toyota and Hyundai ones
offline, from NHTSA's public decoder; a set's model, such as OBDb's "F 150", must appear in it as whole words), or `--set`:
when one of them is not known, no set is guessed. A set for the whole make (one with no model, such as github.com/OBDb/Subaru)
is used when no set names the vehicle's model. `icarus data get --all` keeps every set of OBDb's as downloaded, in
`~/.local/share/icarus/obdb`: a vehicle with no set of its own then uses the one that fits, without the internet, and a
guest's too, as nothing is written. The window offers to get a vehicle's set when it has none; `--model WORDS` on an import says which model a set is for. What each request did on a vehicle (answered, refused as not there, too
short) and the values checked on it are kept in its folder, `Definitions/module-data.toml`; a vehicle whose VIN could not
be read keeps them for the run only. Each entry is kept by the module's request ID and, behind a gateway, its address
byte, so the modules behind one gateway (Toyota's 750) each keep their own; a module behind one is named with its byte
(`icarus obd data --check 750.2A VALUE_ID`). Those entries (`ext = 0x2A`) go in `Definitions/module-data-gateway.toml`
beside the main file, which keeps the form an older Icarus reads: a fallback build still reads the vehicle's module
data, without the modules behind a gateway. A main file from before reads as it did, every entry a module without one.

A check stands for the value as it was when I made it: named as something else, or with its bytes or scaling laid out anew,
it is not checked until I check it again. What it was is kept beside the state, in `Definitions/module-data-checks.toml`; a
check from before that file stands.

A set can hold several files for one module (the same request ID, address byte and answer ID: `700.toml`,
`700_708.toml`), its variants, each for another version of the module. Only one of them is read: the one whose identity
fingerprint matches what the module itself says. A file's `[module]` lists its fingerprints, any of which may match:

```toml
identity = [{ part = "89663-ICARUS" }, { soft = "ICARUS-SW-0001", version = "2.0" }]
```

with `part` (22 F187), `soft` (F188), `version` (F189), `supplier` (F18A), `hardware` (F191) and `system` (F197), each
compared without regard to letter case, with any run of spaces taken as one; a value that is not printable text is
compared as Icarus shows it, its bytes in hex with a space between (`"01 0A FF"`). `diag` (a KWP2000 diagnostic version)
is kept but never matched, since Icarus reads no KWP2000 identification. To know which, Icarus asks the module the
identity reads a scan makes (without the VIN), once, and only of a module the gates would let data requests reach: never
one any file in the set calls an airbag or key module, one of unknown kind where the make's profile names no airbag
module, a second module on one request ID, or one Icarus cannot reach. A module whose identity cannot be read is asked
about, and the others are picked all the same.

Which file is read, in order: the one I choose now (the Modules page's button for each file, or `icarus obd data
--variant 700=700_708.toml`), whatever the module's identity says, kept for the vehicle; a file I chose before against
the one file the identity matched (said as "chosen for this vehicle over its identity"; `obd data` says when a choice
goes against it); then the one file the identity matches; then the file kept for the vehicle, where the identity matched
none of them or the kept one is among those it matched. Otherwise none is read, the Modules page asks, and a recording
says at its start which modules it leaves out and why. The choice is kept in the vehicle's folder, in
`Definitions/module-data-variants.toml` (a file of its own, so the other two stay as an older Icarus reads them). A
guest session, the simulated vehicle, a replayed capture or a vehicle whose VIN could not be read keeps it for that
connection only (on the command line, for that run).

OBDb's signal sets are CC BY-SA 4.0: Icarus reads your copy and shows "signal data: OBDb (github.com/OBDb), CC BY-SA 4.0"
wherever those values appear; none of OBDb's data is in this repository.
Where my truck showed OBDb wrong, the import puts it right and lists what it changed and why: a unit, or for some of the
Tacoma's engine requests the layout itself (injection volume and timing, the misfire values, the engine computer's own
pedal reading, the low fuel pressure target). A set imported before keeps its old values until it is imported again with
`--replace`. If OBDb changes such a request, it is imported as OBDb has it, and the import says so.

A Better Routeplanner's EV PID lists ([ev-obd-pids](https://github.com/Iternio-Planning-AB/ev-obd-pids), Apache-2.0)
give electric and hybrid vehicles' battery values: charge, health, current, voltage, temperatures. Their equations are in
Torque Pro's style; Icarus works out what each one is by evaluating it (a scaled number from consecutive bytes, signed or
not, or one bit, or a yes/no test over one byte such as `(A==1)||(A==2)`, kept as yes or no for every raw value) and
keeps only those, so nothing is guessed. Yes/no tests over several bytes, raw CAN frames and 29-bit modules (VW, Renault,
Honda, so far) are listed as left out with the reason. Modules at 7E0-7E7 (OBD-II's powertrain
addresses) are read; any other address follows the airbag rule in the gates below. `icarus import ddt ECU.xml` reads a DDT2000 ECU file
you have (Renault, Dacia, Nissan; Renault's material, never shipped with Icarus): only its reading requests (`22`, `21`,
`1A`, with no data sent and no access rules) and their values come in, each marked unverified; K-line modules and anything
that writes are listed as left out. DBC bus files are read by `icarus bus watch --dbc` and the Bus page.

The fence is in code (`crates/icarus-obd/src/moddata.rs`), checked when a set is loaded and again before every request:
services 21 and 22 only, built by Icarus from the identifier (files carry no raw bytes; a file may also name `1A`,
identification, which is kept for a later build and never sent today); never on 7DF or any answer ID; airbag and occupant
modules identity only, and so immobilizer, smart-key, certification, power-source and steering-lock modules (by their file's `kind` or name, or an
address a vehicle profile or another set's file gives that kind, 29-bit IDs included), and on a make whose profile names
no airbag module (GM, Nissan, Stellantis... today; Honda's names only its 29-bit one) or names some models' only (BMW), a module of unknown kind
gets nothing either, and on 29-bit CAN or K-line a module of unknown kind gets nothing on any make; nor, on any make, does
a module behind a gateway (Toyota's 750) that nothing names, which could be the smart key, until its file gives it a kind;
a request that needs a diagnostic session is sent only inside the extended session (`10 03`), which Icarus opens only for
these reads, only when I have switched session reads on for that vehicle (`icarus garage session-reads VIN on`, off by
default), and never on a Read-Only vehicle or in a guest session; never the programming session (`10 02`) or any other.
The VIN on the port is checked first, tester present keeps the module in the session while it is read, the module is put
back in its default session (`10 01`) afterward and on any error (if that fails, Icarus says so: the module leaves the
session by itself a few seconds later), a module that refuses `10 03` has those reads skipped with a note, and every
session is in the action log. `icarus obd data` does this on its first pass, and a Ctrl+C then puts the module back
(`10 01`) before the program ends (a second Ctrl+C ends it at once); a module behind a gateway (an address byte) gets
no session reads yet. The window, recordings and `icarus mcp` open no session. At least 50 ms between any two sends, a busy module
slowed, a refused request, one that keeps failing or a silent module dropped. Modules behind a gateway that answer
with their own address byte first (Toyota's 750: tire pressure 2A, as OBDb's Tacoma set has it) are read through the
adapter's extended addressing, and so are BMW's and Mini's, all asked on 6F1 by their own address and answering with the
tester's (F1) first (tested on the simulated BMW, `--adapter sim:bmw`, not yet on a real one); K-line is listed as
not reachable yet. A module on 29-bit CAN (Honda, VW, Volvo, GM, some Dodge) is read when its set or the make's profile says
what it is and its address is shaped like one module's; on a vehicle whose OBD-II is on 11-bit CAN the adapter switches to
29-bit IDs for it and back. `--adapter sim` has a set of
its own (made-up identifiers on 700, 701 and 7E0) to try it on.

## Learning module data from a capture

Another tool that already knows the vehicle shows which identifiers each module answers. Icarus reads a recording of it
at work: a phone's Bluetooth log of an app talking to its adapter (`idevicebtlogger` on Linux, with Apple's Bluetooth
logging profile on the iPhone), or a bus log taken through a Y-splitter (`icarus bus watch --raw`, `candump`):

```sh
idevicebtlogger -f pcap obdlink.pcap                     # while the app runs on the vehicle; Ctrl+C stops
icarus import btlog obdlink.pcap --make toyota --transcript obdlink.csv
icarus import buslog drive.log --make toyota             # a bus log; either name reads either kind of file
icarus data obdlink --sample                             # each identifier and the answers seen
icarus data name obdlink 7E0 RAW_22_1234 --name "Coolant temperature" --byte 1 --bits 8 --add -40 --unit °C
```

A value of an imported set (OBDb's, say) can be given a name of my own too, `--name` only: it is kept beside the set's
files, and importing the set again keeps it. `icarus data --find 1017` looks in every set, by a value's name or by the
request's number.

It gives a transcript (CSV: time, module, request, answer, to match against a screen recording of the app) and a
module-data set: every identifier a module answered on a data read (`22`, `21`) becomes a request with one unnamed
placeholder value over its answer's bytes, not verified, with the answers seen as samples. Identity reads (`1A`, and the
VIN's and the serial number's `22 F190` and `22 F18C`) are listed as seen, not imported (identity comes in a later build).
Writes, tests, routines,
clearing and security access the tool did are listed as seen, never imported; the gates of `icarus obd data` apply (airbag
and key modules identity only, never 7DF or an answer ID). **Privacy:** only the OBD conversation is kept. Bluetooth addresses,
device names, link keys and every other Bluetooth channel are never written to any output, adapter commands are counted
but not kept, VINs (in answers and in requests, also split over several messages) are masked in the transcript and
the set unless `--keep-vin`, and modules' serial numbers (`22 F18C`, `1A 89`) are masked always. How to capture, what is
read and how
to name a value afterwards: [docs/CAPTURES.md](docs/CAPTURES.md).

**Suggested names.** `icarus obd suggest [MODULE...] --adapter A [--set SET] [--seconds 60]` reads the standard values
(engine speed, load, temperatures, throttle, voltage...) and the set's requests in turn, through the same gates and pacing
as `icarus obd data`, then compares every byte and pair of bytes no value names (a capture's placeholders) with each
standard value. Each is read six ways, and the suggestion says which: `u8`, `s8` (signed: timing that goes negative at
idle), and a pair as `u16` or `s16`, high byte first or low byte first. One that rises and falls with a standard value
(Pearson's r 0.98 or more over 20 reads or more) is suggested as it, with the scale and how strong the guess is (strong,
fair or weak: weak when it only went one way or rests on fewer than 40 reads); a fitted scale within 3 % of a common
factor is shown as that factor with the fit beside it. On the simulated vehicle revved up and down (`--adapter
sim:revving`): `700 22 1F06, bytes 1-2 (u16, high byte first): follows engine speed (r 1.000 over 231 reads, strong):
engine speed = raw x 0.5 (fitted 0.4992) + 3.681 rpm`.

A value that hardly moved is not matched by how it moves, since a few steps of a slow value fit nearly anything: under
600 rpm, 9.3 mph (15 km/h), 10.8 °F (6 °C) or 2.2 psi (15 kPa) between its 10th and 90th percentile, it is listed as not
moving enough (at idle, engine speed on the simulated vehicle is). What else is tried:

- **By a J1979 scaling.** A byte or pair that the standard's own scaling of a value turns into it (A-40 for coolant,
  A*100/255 for load or throttle, A/2-64 for timing, (A*256+B)/4 for engine speed and the like, each tried only against
  its own value; I wrote them from memory of the standard) is suggested "by a J1979 scaling", even when the value
  hardly moved, but only on evidence: the scaled byte follows the value within each run (r 0.9 or more), changes when
  it changes, and is off by at most half a step (or 2 % of its range) and half of what guessing the value constant is
  off by. Coolant rising 5.4 °F (3 °C) in a byte kept as A-40 is found that way; a byte of noise that sits at 0 while the
  vehicle is stopped, or at 80 while coolant sits at 190 °F (88 °C), is not. Coolant is still listed as not moving enough: a
  scaling never takes a value off that list.
- **Per-cylinder sets.** Four, six, eight, ten or twelve neighboring fields of one kind (pairs counted two bytes at a
  time), each following one value with an offset of its own (r 0.9 or more each), their scales within 10 % of each
  other and their offsets no further apart than the value moves, are one guessed set, one value a cylinder perhaps
  (timing or knock retard by cylinder). A field that follows another value closely is never taken into a set, and a
  run of seven or more gives its best stretch of the longest such length. A three- or five-cylinder engine gets no set:
  a run of three or five is as likely a few unrelated values side by side. A set is said as a guess, never as what it
  is.
- **Byte classes.** The bytes nothing matched are said as constant, a counter, a few bits (a mask of the bits that ever
  changed) or analog, which says where to look next. `icarus data SET --sample` gives the same classes over a request's
  sample answers (three or more).

Each run's timed reads go into the vehicle's Logs folder (`suggest-DATE.txt`, the transcript's columns), and only for a
vehicle: not for the simulated vehicle, a replayed capture, a blank VIN or a guest session. Identity reads (the VIN, a
serial number, part numbers: `22 F180`-`F1FF`, `1A`) are neither compared nor kept. `icarus obd suggest [MODULE...]
--from FILE... [--set SET]` compares those files again, or a capture's transcript CSV (`--transcript` of `icarus import`),
with no adapter: several short runs pool their reads, so two runs too short alone can find a value together. Each run is
compared only with itself (its own averages taken out), so a byte that was 20 one day and 30 the next, while coolant was
140 °F (60 °C) one day and 194 °F (90 °C) the next, follows nothing; and nothing is drawn across a gap of more than 3 s between two reads. It
reads only the files named (a text file of 32 MiB at most); a module ID among them (`7E0`, `750.2A`) is a module to
compare, and `--set` names the bytes a set already covers. A pair kept low byte first is named with `icarus data name
... --bits 16 --low-byte-first` (`--high-byte-first` and `--unsigned` name it back).

Values that change with something done (a door, the brake pedal, the lights) are named by **marks**: while it reads, type
what you are doing as you do it ("brake pressed", Enter; Enter alone counts "mark 1", "mark 2"). A bit (or a byte, when
several of its bits change) that changed within 2 s before to 5 s after every mark of a name, at most twice a mark, and at
no other time, is suggested as that: `700 22 1F07, byte 1 bit 0: changed with "brake pressed" (2 of 2, 0 to 1), "brake
released" (2 of 2, 1 to 0) and at no other time` on the simulated vehicle. Do each thing twice or more, with time between;
bytes already matched to a standard value or a set are left out. Every suggestion is a guess to check (then `icarus data
name` it); nothing becomes a named value until I name it.

## Editing maps and checksums

```sh
icarus set IMAGE.bin FILE.xdf "Volumetric efficiency (fuel)" 88 --row 9 --col 10   # a table cell (rows and columns from 0)
icarus set IMAGE.bin FILE.xdf "Rev limit" 7200                                     # a single value
icarus set IMAGE.bin FILE.xdf "Cooling fan on at idle" off                         # a switch
icarus checksums IMAGE.bin FILE.checksums.toml                                      # are the checksums right?
```

Many cells at once: a block of a table by its rows and columns (from 0, both ends included; the whole table when
neither is given), or the values of a tab-separated file with its axes.

```sh
icarus set IMAGE.bin FILE.xdf "Spark" --rows 4-9 --cols 2-6 --add 1.5      # 1.5 added to each cell
icarus set IMAGE.bin FILE.xdf "Spark" --rows 4-9 --scale 95%               # 95 % of each value
icarus set IMAGE.bin FILE.xdf "Spark" 20 --rows 0-3 --cols 0-1             # 20 in every cell of the block
icarus set IMAGE.bin FILE.xdf "Spark" --rows 4-9 --cols 2-6 --smooth       # smoothed
icarus set IMAGE.bin FILE.xdf "Spark" --rows 4 --interpolate h             # row 4 a straight line between its ends
icarus show IMAGE.bin FILE.xdf "Spark" --tsv --rows 4-9 > spark.tsv         # the block as text, with its axes
icarus set IMAGE.bin FILE.xdf "Spark" --from spark.tsv                     # ...and back, where its axes say
icarus set IMAGE.bin FILE.xdf "Boost target" 175 --axis x --col 1   # a stored breakpoint (--axis y --row N): tables sharing its bytes are named first, written once, breakpoints must keep rising
```

Each cell goes through the same edit as a single one (the definition's limits, the refusals below, the nearest value
the cell can store). Every edit, a single cell's too, stores only what its cell can hold: a value past what the cell's
type can store is refused rather than held at its end (300 in a byte of half degrees), and NaN, infinity or a number too
large for a 32-bit float never goes into a floating-point value. The value stored is checked against the definition's
limits too, not only the value asked: when rounding it to the cell would land past a limit (59 asked of X/2 - 0.25 with
a maximum of 59 would be 59.25), the cell's next number inside is stored (58.75), or the edit is refused when there is
none. If any one cell is refused, the whole edit is, and
nothing is written. `--interpolate` keeps the ends (`h`: each row's first and last cells, `v`: each column's, `plane`:
the four corners) and spaces the rest by the axis's breakpoints (by position when the axis has none); `--smooth` makes
each cell the 1-2-1 weighted mean of itself and the cells around it, as they were before. The text file is what `show
--tsv` writes: the values' unit and the column breakpoints on the first line, then a line per row with its breakpoint
first, tab-separated (a spreadsheet opens and saves it as it is). Values are written in full, so pasting a copy back
changes nothing; a value pasted is written as it is, even where the map shows the cell the same, and the command says
how many cells changed. Breakpoints match to within what fifteen digits keep.
The unit is the map's (or empty, for a map not shown in other units), and
the breakpoints must be the map's, all or a run of them in order found in one place only (an axis that repeats a
breakpoint can hold a short run twice: give more of it); a file whose axes are not the map's is refused with both
lists.

**Units.** Map values are shown in the units setting, as live data is: the window's Imperial or Metric (gear page), and
for the command `ICARUS_UNITS=us|metric`, else the system's custom. With Imperial, a map kept in °C or km/h (and km,
L/h, Nm) shows °F or mph, and so do its stored axes. A pressure is converted only when the definition says absolute or
gauge: "kPa abs", "kPa(a)" or "kPaA" shows psia, "kPa gauge", "kPa(g)" or "kPaG" psig, and "bar" the same way. A
plain "kPa" or "bar" stays as it is, since 101 kPa absolute shown as 14.6 psi reads as boost. The unit comes from the
definition's own text ("C", "°C", "degC", "deg C", "km/h", "kph"...); any other unit is shown as it is.

In the window, a number typed is in the unit the cells show. On the command line, `show` prints such a map in one unit
or the other as the setting says, so a value for it (VALUE, `--add`) must name its unit: a bare number is refused,
whatever `ICARUS_UNITS` or the locale says, with both ways to write it ("name the unit: 200.0 °F or 93.3 °C"). A map
in a unit not converted takes a bare number as before. Either way a unit may follow the number, either one of the pair
(`70mph`, `158F`, `14.7psia`, `119kph`); one typed in the definition's own unit is taken as it is. The value is turned
into the definition's units once and stored as the nearest value the cell holds, through the same edit as always (the
limits and refusals hold). A value typed past a limit that shows as the limit shown (246.24 °F against a maximum shown
as 246.2 °F) is taken as the limit, and the history line and the command say "taken as the limit, 119 °C". A cell's
own value is never moved that way: Set on an untouched box whose cell is stored past a limit is refused, as with
Metric. A refusal gives its numbers in the definition's units and the limits in the unit shown too. The edit history
and the command say both units, as in "158 °F (70 °C)". Add takes a difference (9 °F adds 5 °C). Scale is a percentage
and has no unit. In the window it is refused while °C are shown as °F (110 % of 70 °C is not 110 % of 158 °F): switch
to Metric to scale. On the command line it scales the values as the definition keeps them, and says so.

The image, the history's cells and versions keep the definition's units, so nothing is converted twice. Copied text
(Ctrl+C, `show --tsv`) is always in the definition's own units, and its first field names that unit: a copy pasted back
changes nothing whatever the setting. Text whose first field is empty is refused for a map whose values can be shown in
another unit, whatever the setting ("name the unit: kph"): a grid typed as the cells showed it would be stored wrong.

```sh
icarus set IMAGE.bin FILE.xdf "Speed limit" 70mph --row 0 --col 3     # stored as the nearest km/h
icarus set IMAGE.bin FILE.xdf "Speed limit" 113kph --row 0 --col 3    # 113 km/h; a bare 113 is refused
```

Every edit is saved as a new file (`IMAGE-edited.bin` beside it, or in the vehicle's Custom tunes folder when the image is in
its OEM tunes folder; `--out` to choose), never over a file. In the window, the Maps page does the same: click a cell, type a
value (or step it with - and +), Undo this map / Undo all, Save. A table shows as its cells, as a 2D graph (a line per
row) or, for a map, as a 3D surface that turns as you drag it; pointing at a value reads it, clicking it picks that cell to
change.

On the Maps page, Shift with a click chooses the rectangle from the cell chosen to the one clicked, and a drag across the
cells chooses the rectangle it crosses; Set (or Enter in the value box), - and +, Add and Scale % then act on every cell
of it, and the keys work on the cells chosen while the value box is not being typed in:

| Key | What it does |
|---|---|
| `+` or `=` / `-` | one step up / down (the smallest change the cell can store), read as the character typed: Shift and the keyboard's layout do not matter |
| Page Up / Page Down | ten steps up / down |
| `*` | every chosen cell to the value in the box: the first cell's as it is stored (not as rounded in the box), unless I typed another |
| `H` / `V` | interpolate along each row / column: its first and last chosen cells kept |
| Ctrl+I | interpolate the plane: the four corners kept |
| Ctrl+C | copy the chosen cells with their axes, tab-separated |
| Ctrl+V | paste tab-separated text with axes where its axes say (refused when they are not the map's) |
| Ctrl+Z / Ctrl+Shift+Z | undo / redo |

**Finding maps.** The Maps page lists the definition's maps under a heading per category, as the definition names them
(a map in two categories is under both); the maps it gives no category are under **Other**, shown only at the Expert
level (the Level choice beside the list, kept with the window's levels): nothing says what they are for. A definition
with no categories at all shows none at Tuning, and says so with how many maps are held back. The search
finds a map by its name, its description or a unit its values or axes are in ("°F", "rpm"). Beside it: **only what
changed** (with a second image), **favorites** (the Favorite box above a map marks it, by the definition's own id
where it has one; kept with the definition in its sidecar file, `<definition>.sidecar.toml` beside it, or under
`~/.config/icarus/definitions/` when its folder cannot be written to), and **used in the last log**: the maps with an
axis in a unit that a column of the vehicle's most recent recording is in (the unit the definition gives the axis, and
the unit in brackets at the end of the column's name, the same apart from capitals; the vehicle is the one whose folder
holds the image, else the one connected; with no vehicle folder, the newest recording of all that was not made on the
simulated vehicle or a replayed capture, which may be another vehicle's). "Definitions...", "Images..." and "Images and versions..." beside the path
boxes list the files in the garage's vehicle folders (Definitions, OEM tunes, Custom tunes) to choose from; any other
file is typed. A line under Open always says the checksums (known and right, not right, or unknown), how many maps and
bytes are edited, and the warnings: the maps in the definition not edited while a check is open, an image of another
size than the definition's, a sidecar that did not read (a checksum description that lists none counts as unknown).

A save for a module (checksums known) needs the Review first: every changed map from old to new with the percent, the
maps classified as emissions equipment marked, a changed cell that sticks out from the ones around it named (a typing slip;
the map shows it with a "?" and an amber edge, and nothing stops me keeping it), and whether the definition's limits are verified (by hash, from the Review);
its note is kept in the version file. A definition's sidecar can add a warning band per map (crossing it needs a typed
reason), a level, a live-value name and plain-word help, and only ever narrows the definition's limits.

Every edit is listed under "Edit history (this session)" with its time, the map, what was done and the cells' values
before and after; "Revert #n" takes one edit back alone, the later ones kept, unless a later edit changed the same
cells (then it says which, and undoing back to it is the way). "Undo this map" and "Undo all" are edits in that history
too, so Ctrl+Z brings back what they took away. The history lives only while the image is open: nothing of it is
written anywhere, and a version or a saved image is how I keep edits.

**Versions.** "Stock" is the original image, never changed; a version is a name and the changes against it, kept as a
small file (`<image> - <name>.version.toml`, the changed bytes with the original's bytes beside them, the original named
by its size and CRC-32) in the same folder as edits, never over another file. On the Maps page, "Keep the edits as a
version" saves one, the Versions row shows what each changes against stock (the changed maps listed, their cells
outlined), "Edit from it" goes on editing from a version, "Rename" gives the version shown the name typed in the name box
(never over another version), and "Delete" removes its file after asking (stock and the other versions stay). `icarus set
... --version NAME` keeps a single change as a version instead of writing an image. A version only applies to the image it was made from, and
makes the full image again whenever asked; its checksums are corrected then, as for any edit.

```sh
icarus version new STOCK.bin TUNED.bin "Cold start" --def DEF   # keep what a tune changes as a version of stock
icarus version list STOCK.bin                                     # stock and its versions
icarus diff STOCK.bin "STOCK - Cold start.version.toml" --def DEF # what the version changes, map by map
icarus version image STOCK.bin "STOCK - Cold start.version.toml" --def DEF   # its full image, as a new file
icarus set STOCK.bin DEF "Spark" 21 --row 0 --col 1 --version "Tow"           # one change, kept as a version
icarus version rename STOCK.bin "STOCK - Tow.version.toml" "Towing"            # another name for it
icarus version delete "STOCK - Towing.version.toml"                            # its file removed; stock stays
```

Formulas that use other values (a TunerPro `VAR` linked to another element, or to a raw number at an address) are worked
out with those values as they are in the image, the values they use first. Editing such a cell stores the number that shows
the value typed with the linked values as they are now; changing a linked value later changes what the cell shows, and a
tune that changes it shows every map that uses it as changed. Formulas that use each other in a loop, or a link to an
element that is missing or not a single value, are left out with the reason; a cell whose formula no longer depends on the
stored number (a linked value of 0 in `X*Y`) is refused.

**Edits refused while a check is open.** A value shown wrong would be stored wrong, so an element whose reading rests on
something not yet checked against the program its format comes from is shown but not edited: `icarus set` and the Maps
page (Set, - and +, a switch, and every edit of many cells: the whole edit, nothing written) refuse it, saying why and
naming the check. Three such checks are open:

- **ICA-54**, an XDF element whose values come from a formula that uses another value (a `VAR` of type `link` or
  `address`): its own values, one of its stored axes, or a linked axis whose element has such a formula. I have not yet
  compared those values with TunerPro's on the same image.
- **ICA-55**, any A2L element: each rests on what a maker's tool has not confirmed. The order `ROW_DIR` or
  `COLUMN_DIR` gives a map's values (a map of more than one row and column) and a fixed axis (`FIX_AXIS_PAR`,
  `FIX_AXIS_PAR_DIST`, `FIX_AXIS_PAR_LIST`) are read as a vendor guide describes them, and where the image begins (the
  lowest memory segment, or address 0 when the A2L gives none) is Icarus's own reading. The refusal names the most
  particular of these.
- **ICA-147**, an EcuFlash or RomRaider 3D map of more than one row and column: the order of its values (a row at a
  time, or a column at a time with `swapxy`) is read as public descriptions of the format give it. I have not yet
  compared it with EcuFlash or RomRaider on a real image.

An XDF element with neither (a value whose formula is in X alone, even one another formula uses) is edited as before. A
check is lifted by listing it in `icarus_core::def::CHECKS_DONE`.

A version is applied as it was kept, byte for byte, not through an edit, so these refusals do not stop it: showing a
version on the Maps page (before "Edit from it" takes it as the edits) and taking it as the edits, and `icarus version
image ... --def DEF`, name each element it changes that an edit would be refused for now, with the open check.

Checksums: an ECU checks its calibration against numbers kept in the image, so an edited image needs them corrected. How each
family computes them is its own; a definition's checksums are described in `<definition>.checksums.toml` beside it (sums of
bytes, 16- or 32-bit words, XOR, CRC-16/CCITT, CRC-32; stored as the value or as the complement that makes the sum come out
right; the format is at the top of `crates/icarus-core/src/checksum.rs`). A description is used only if it matches the image
as it was read; one that does not is reported and never "fixes" anything. With no description the checksums are unknown and
the saved file is for study only. No family's description ships yet: each needs a source and a check on a real image.

**Whose an image is.** An image is only ever for the module it was made for, so Icarus looks at what an image says it
is and whether it is my vehicle's own calibration:

```sh
icarus image id STOCK.bin --vehicle VIN    # size, CRC-32, IDs and part numbers in it, and whether it holds this vehicle's ID
icarus image list [VIN]                    # each vehicle folder's images with the calibration IDs found in them
```

`image id` gives the image's size and CRC-32, the runs of text in it shaped like calibration IDs (8 to 16 uppercase
letters, digits and dashes, standing alone between bytes that are not text) and like Toyota part numbers (`8966x`, such
as `89661-` and five letters or digits), each with its offset, and the ECU family only when markers make it certain;
no family's markers are listed yet, so it says unknown rather than guess from a part number. With `--vehicle VIN` (or,
without it, for an image in a vehicle folder's OEM tunes or Custom tunes, that vehicle, named in the answer) it looks in
the file for every calibration ID that vehicle's modules have reported (kept in its folder's `calibrations.toml` each
time Icarus connects): one found whole, as text, is "holds this vehicle's calibration ID ... at ..." (the set last seen,
or an earlier one), and none found is "none of this vehicle's calibration IDs is in the file as text"; before any is
kept it says so. Only the ID is compared, not the rest of the file, and it says that too. A kept ID too short or plain
to tell from a map's numbers ("0", "00000000") is not looked for, and it says which. `image list` does the same for
every file in each vehicle folder's OEM tunes and Custom tunes (the `.toml` files beside them left out), each by the
calibrations kept in its own folder. Both only read: a file over 32 MiB, or one that is not a regular file (a device, a
pipe), is refused with the reason. The Maps page shows the same as a line under Open, naming the vehicle: the one whose
folder holds the image, else the one connected.

## Sarina (or another assistant)

`icarus mcp` is a Model Context Protocol server on stdin/stdout with seven read-only tools: `explain_code` (what a code
means, where to start, the parts), `vehicle_check` (identity, check-engine light, readiness, whether the codes were cleared recently, codes explained,
freeze frame, current values, on-board test results; the VIN's last 6 characters, its serial number, hidden unless `show_vin` is true),
`vehicle_modules` (every module's failed codes; a module that lists only codes it can set says "no trouble codes (N it
can set, none failed)"), `module_data` (each module's own values; never the VIN or a module's serial
number, which no set reads), `learning_sessions` (what Icarus saved while watching another tool, the VIN and serial numbers
masked), `drive_logs` (recorded drives summarized) and `tires_gears`. What a tool says may go on to a model in the cloud,
so no tool gives the whole VIN unless asked for it, nor any module's serial number. Nothing that clears
codes, runs a test or writes is offered to a model; a test fails if a tool with such a name appears. Nothing from an
immobilizer, smart-key or certification module reaches a model either: `vehicle_modules` does not ask them, `module_data`
sends them no data request, and a learning session never holds their messages. The adapter comes from `--adapter`
(`icarus mcp --adapter can:can0`), else `ICARUS_ADAPTER` in the server's environment (`sim` for the simulated vehicle),
else the one the window remembers. A Linux CAN interface works for `vehicle_check`, `vehicle_modules` and
`module_data`, with two limits: no battery voltage is given (a CAN interface has none to read), and `vehicle_modules`
reaches only the modules on that interface's bus (not Ford's medium-speed CAN, the K-line or J1850). The other four tools
read no vehicle. An SLCAN adapter is refused (it only listens); a J2534 cable and a DoIP vehicle are the command line's
for now. For Sarina, a definition file of its own:

```json
{"mcpServers": {"icarus": {"command": "/home/me/.local/bin/icarus", "args": ["mcp"],
  "env": {"ICARUS_ADAPTER": "bt:AA:BB:CC:DD:EE:FF"}, "read_only": true, "timeout_seconds": 120}}}
```

named by `SARINA_MCP_FILE` when Sarina should have it (in `~/.sarina/mcp.json` Sarina's nightly evals would see the five
tools too).

## The window

`icarus-app` (Icarus in the app menu): the **Vehicle** page connects to the adapter and shows the VIN, the make's profile,
the codes explained with Look up and parts buttons, the freeze frame, the check-engine light and readiness monitors
(since the clear, and this drive cycle), the OBD standard the vehicle meets, whether its codes were cleared recently, how
often its monitors have run, the vehicle's name, the Health check (beside the vehicle's earlier checks), and Save report,
with a Bench make for an ECU on the bench; **Modules** scans every module for its identity and codes, each code with the
snapshot records the module kept when it set;
**Tuning** (at the Tuning level) shows the live values as cards and in two charts, engine and fuel, beside the map in use, with
the cell the engine is in marked. The divider between them moves. It also reads the values the map's axes follow, so nothing has
to be picked for that. Opening files, saving and versions stay on the Maps page.

The cards are the same on Live data, Trail gauges and Tuning: the line is the last three minutes in the value's usual range, so a
steady idle looks steady, with the amber and red limits dashed. The "…" on a card moves or hides it; what I pick and the order are
kept for each vehicle, never for a guest's.

**Live data** picks values (one by one, or Select all and Clear selections) and draws them as they change, each with what it means, and above them what they give together (manifold vacuum in inHg, AFR as lambda x 14.7, each bank's total fuel trim, the gear by ratio from the ratios entered on the Tools page, named once the ratio has held for three readings); **Trail gauges** shows the trail values the vehicle gives (coolant, oil and intake temperatures, voltage, engine and road speed, load, fuel level, outside air, air pressure) as big readouts in your units, each outlined amber when it wants watching and red when it is time to stop (general bands for a petrol engine: coolant from 230 °F and 245 °F, voltage under 12.0 V and 11.5 V or over 15.0 V and 15.5 V...), with the lowest and highest since they started and road speed corrected for the tires; a value that stays red for 5 s (not a crank's voltage dip or a reading out of line for a moment) raises a desktop notification with the warning tone, once, and again only after it has been back in its normal band (amber is not enough, so a value sitting at the red line does not say it over and over), whichever page reads it: the gauges and Live data read it every second or so, and a recording reads these slower values in turn every few seconds, so a value red at two readings 5 s or more apart is said, while one not read for much longer than usual starts its red time again; and while live values are read or a drive is recorded, the window reads the codes again every 5 minutes (stored, pending and permanent: the code read the Vehicle page uses, nothing else sent, none while parked, none through a device set to listen only, nothing kept) and says a code that was not there when it connected once, as a notice with no tone (Settings' tone and notice choice silences both); **Tests** runs actuator tests while a
button is held; **Settings** shows each module setting's value and changes it (asks first; undo puts the last change
back); **Learning** watches another tool and names what it learned; **Bus** shows every ID and message; **Maps** opens a
definition and an image
(and a second image or a version to compare: it starts on the first map that changed, changed cells outlined; tables as
cells, a 2D graph or a 3D surface; versions of the image); **Logs** lists the recordings under the calibration each ran, summarizes a recording (fuel trims by driving
condition, with fuel cut while coasting and the warm-up counted apart and left out; its full-throttle stretches with commanded and measured lambda, a lean one in red; what limited the vehicle, and how
far the speed the vehicle reports is off over a drive recorded with GPS: "Comparing drives"), charts it on one time line with its derived values (AFR as lambda x 14.7, total trims, manifold vacuum, the gear as the transmission reports it and by ratio), lays a chosen value out over engine speed and load like a tuner's table (each cell
the mean of its readings), and draws the drive's GPS track coloured by speed when it was recorded with GPS (the shape only:
no map is fetched). A parked vehicle is left alone: when no module has answered the live values or a recording's sweeps
for 30 seconds, the window stops asking for values and says "Parked" (requests every sweep keep an adapter such as the
MX+ awake). Every 15 seconds it looks: it reads the battery (ATRV) and asks the engine computer for engine speed once;
while a recording waits, it reads the battery every 2 seconds (an adapter command, nothing on the bus), so the next
drive's start is caught within seconds. It reads the vehicle again when the battery reaches the charging level for the
battery chosen in the Battery and charging card (13.2 V for an AGM, 13.0 V for a flooded one) after a look found it
under that (a charger or maintainer holding it up, with nothing answering, does not unpark it at every look; the window
says so once), when anything answers (the look's engine speed request, or a read I ask for, such as a scan), or at once
when I start live values or a recording. A key off that answers CAN ERROR (nothing on the bus acknowledges a request)
is the vehicle asleep too, not a broken link; but CAN ERROR with the engine shown running (it answered a moment before,
or the battery is at 13 V or more) is the adapter in trouble, and after a few tries it is opened again, the status
saying why. A battery charger or maintainer holds the battery at 13 V or more with the key off too: once the adapter
has been opened again three times with nothing answering, the battery no longer counts as the engine running; the
window opens the adapter once more with nothing sent to the vehicle, holds it and parks, saying a charger or
maintainer is the likely cause, rather than open it every few seconds all night, and connects again as soon as the
vehicle answers or the battery rises over the charger's. In case it is an adapter stuck with the engine running after
all, it still opens it again after 30 s, then twice as long each time up to every 5 minutes. `icarus record` keeps the
same rule, and while it waits for the engine (`--auto`) a CAN ERROR with the battery under 13 V is the vehicle asleep,
as NO DATA is, not a reason to let the adapter go; it opens the adapter again after 15 s, then every 90 s while that
goes on, and at once when the battery rises half a volt, in case its CAN side is stuck. An adapter set to listen only while connected is let go at once. Those looks may still keep an STN adapter such as the MX+ from sleeping; I have not checked that on one.
An adapter that fails a look (its link gone, or three looks in a row) is let go, and a recording opens it again as it
does after any drop. Start options:
`--connect [--adapter A] --page modules --scan`, `--live`, `--page trail --gauges`, `--maps DEF.xdf|.a2l IMAGE.bin [SECOND.bin|VERSION.version.toml]` with `--map NAME` and `--view cells|2d|3d`, `--learn [--mark TEXT]
[--learn-seconds N]` (a learning watch at start, for demonstrations), `--read-only` (a read-only session: "The Read-Only
switch"), `--guest` (a friend's vehicle: nothing kept, nothing changed: "Guest mode").

### Which adapter the window connects to

The window starts with the adapter I name (`--adapter`, `ICARUS_ADAPTER`), else the remembered one, else the one OBD
adapter plugged in on USB, else a paired Bluetooth OBD adapter. Only an adapter that names itself one is ever connected
to by itself: a USB device whose product string names an OBD adapter ("OBDLink EX"), opened at the speed its kind comes
set to (115200 for an OBDLink cable), or a paired Bluetooth device whose name does (as whole words, a hyphen inside
one allowed: "V-LINK" and "vLinker MC-Android" do, a phone or headset does not; a maker's name for iPhones such as
"IOS-Vlink", and "vLinker MC+" and "vLinker BM+", which Vgate's pages say not to pair on Android, are Bluetooth Low
Energy, which Icarus does not speak, and are passed over). A bare USB-serial cable (a CP210x, FT232R,
CH340/CH341 or PL2303 chip with no such name: the same chips are in J2534 flashers, microcontroller boards, GPS receivers
and radio sticks) is listed and opened only when I pick it. Some adapters are made for their makers' apps alone
(ThinkDiag/ThinkCar, BlueDriver, Launch's X431, EasyDiag, golo and DBScar): Icarus cannot use them, `icarus devices`
says so, and a DBScar paired under its serial-number name is named as one when a connection to it fails. A Tactrix
OpenPort 1.3 is recognized, and Icarus has no driver for it: named by its port (`--adapter /dev/ttyUSB0`), it is refused
rather than opened as an ELM327 adapter, whose search would send `ATZ` onto its K-line at several speeds.

When the adapter a round of tries starts with does not answer (my Bluetooth adapter powered off with the engine), the
window does not just wait: the one other OBD adapter plugged in on USB is connected to two seconds later, and the status
line says which and why; with several plugged in it asks me to choose; with none, it asks my other paired Bluetooth OBD
adapters whether they answer (a connection opened and closed, nothing sent; at most once a minute) and takes the one
that does; with nothing there it says what it tried. An adapter taken that way is tried once in the round: when it does
not answer either, only the first is tried again, every 10 s, so two adapters that do not answer never take turns. An
adapter taken in another's place is for this session only: it is not remembered (the `icarus-record` service reads the
remembered one), and when the remembered adapter is plugged in again, or the remembered Bluetooth adapter answers again
(asked once a minute), the window goes back to it, unless it is recording. An adapter I named, typed or picked is tried
again rather than replaced, also when another is plugged in (the window says it is there). A device set to listen only
(Settings), or the GPS source's port, also when the GPS is named by a `/dev/serial/by-id/...` link, is never connected to.

The adapter list, beside Settings and above the connection light, shows the USB-serial devices plugged in (a bare one
marked as opened only when picked), the paired Bluetooth OBD adapters and the remembered one (marked; the simulated
vehicle too at Advanced). Picking one disconnects cleanly, connects to it, and keeps it as the one to start with; picked
while the paired adapters are being asked whether they answer, it waits for their answers rather than meet the question
on the adapter. Plugging an adapter in is noticed within a couple of seconds; unplugging the one in use ends the
connection (a recording instead goes on when it is back, as through any adapter drop). The paired adapters are listed
off the window's own thread, and `bluetoothctl` is ended when it has not answered in a few seconds (it waits for ever
when the Bluetooth service is not running).

One recording of a vehicle at a time: whatever records a real vehicle holds a recording lock
(`~/.local/state/icarus/recording.lock`): `icarus record` (by hand or as the service) from the start of a recording to
the drive's end, through adapter drops and reopens, and not while it only waits for the adapter or the engine; the
window's own Record drive while it records (refused, with the reason, while another recording holds it); `icarus obd
live --csv` while it writes. While another program holds it, the window connects to no real adapter by itself ("A drive
is being recorded in the background (icarus record): the window connects when it ends"), refuses an adapter I pick with
that reason (stop the recording first), and lets go of a real adapter it is connected to, saying so, connecting again
once the recording ends. `icarus mcp` refuses a question with that reason, and module-data reads on a real vehicle
stop for it. Another `icarus record` (the service on the MX+ while the window records through the EX, say) sends
nothing onto the bus meanwhile, not even its look at the engine: it says once that another program is recording this
vehicle, looks again each second, and starts once that recording ends. `icarus obd live --csv` is refused before it
opens its adapter. The simulated vehicle and a replay are never kept off and take no lock (`icarus record --adapter
sim:drive` included), so a window or a terminal on the simulator never keeps a drive from being recorded; an adapter
emulator on this computer (`tcp:` to localhost) is kept off like any adapter. An adapter another
program holds (a serial port's lock, or a Bluetooth adapter that refuses the connection because another program or a
phone app is connected to it) is said to be in use, and the window takes no other adapter in its place.

Icarus opens a USB port without my say only while the device on it names itself an OBD adapter in its USB product
string: at start, on the tries again, going back to the remembered adapter, in `icarus record --auto`, in `icarus mcp`,
and also when a button connects what the adapter field holds from memory ("Scan my vehicle", Connect without typing),
which then says to pick it in the list to open it anyway. A remembered port path can hold another device after a replug
(a J2534 flasher or a microcontroller board on the same chip taking `/dev/ttyUSB0` while the adapter is unplugged), so
what is there now decides; `openport:` and `mongoose:` and `slcan:` ports are judged by their driver's USB IDs. An
adapter I type, pick or name is opened when I ask, and on its tries again only while the device seen when I chose it is
still at the port. A USB adapter is remembered by its stable name (`/dev/serial/by-id/...`, which carries its maker,
product and serial number), only once it has connected, and only when it names itself an OBD adapter: a bare
USB-serial cable I pick is used for that session only, and a remembered file in the old form (`/dev/ttyUSB0@115200`) is
rewritten to the stable name of the adapter found on it while it is the only OBD adapter plugged in (with two, the one
at that port after a reboot may be the other, so the file is left as it was). A stand-in (the simulated vehicle in any form, a replay, an
adapter emulator on this computer) is never remembered. A device set to listen only is known by its port, through
links: a by-id adapter on a port set to listen only, or the reverse, is never talked through, by the window, `icarus
record`, `icarus obd`, `icarus mcp` or the worker (the commands that only listen to the bus use it as before).

Every connect attempt and how it ended goes in `~/.local/state/icarus/connections.log` (64 KiB at most, the older half
dropped past that; the same line again, a sleeping adapter's every try, is one line with a count; no VIN; nothing written
in a guest session), and Settings shows its last lines.

### Which cable a job needs

```sh
icarus cables 2018 Toyota Tacoma     # or a VIN in the garage; nothing after it: any OBD-II vehicle
```

Each adapter Icarus knows has a capability record: its buses and lines (CAN on 11- or 29-bit IDs, Ford's MS-CAN, the
K-line, J1850), the pins it can drive besides them (a boot pin or programming voltage, for a bench recovery), whether it is
a J2534 device, wired all the way (the same judgment the write paths make: a device on USB, never Bluetooth or Wi-Fi),
reads the battery's voltage, can listen only, how Linux reaches it, and whether Icarus drives it, only recognizes it, or
has a driver for it that has been tried against a stand-in only (untested). `icarus cables` sets each record against
what each job needs on the vehicle (codes and live data, module data, bus watching, ECU read, ECU flash: the protocol,
the bus, extra pins, the ECU family and its bit width, tools known to do it outside Icarus), and says "capable" or "not
capable" with why: on a 2016-2023 Tacoma, an OBDLink MX+ is not capable of a flash (Bluetooth), an OBDLink EX is not
either (no boot-pin or programming-voltage control, its block-transfer speed unmeasured, no flash family Icarus knows),
an OpenPort 1.3 has no CAN, and an OpenPort 2.0 is untested. The window's Settings shows the same grid beside each
device's Talk or Listen only, for the vehicle connected; hover a job for why.

It is advice and nothing more: no write path, no lock and no check reads it. Today every flash cell says "not capable",
with its reasons: Icarus knows no ECU family's flash yet, and no adapter's block-transfer speed has been measured. If a
cell ever says "capable", that will mean only that nothing in the cable rules it out (the flash's own preflight decides
on the day), and none says "yes". A bare USB-serial chip whose product string names no OBD adapter (a CP210x, FT232R,
CH340 or PL2303, the same chips as in a VF Tuner WiFlash or a microcontroller board) is claimed to be nothing; an ELM327
adapter's lines are the data sheet's, which a clone may lack. The needs are built into Icarus (`crates/icarus-obd/vehicles/MAKE.needs`) from
public facts only, a model's buses and how its modules are reprogrammed; they are not a field of a vehicle profile, so
nothing new is asked of my own profile files.

## What it does today

Everything below only reads, except the actuator tests, which drive a part for as long as you hold the button, and module
settings (both above).

**Files** (no vehicle needed):

```sh
icarus def DEF [--find TEXT]                      # what a definition describes; --find searches map names
icarus show IMAGE.bin DEF NAME                    # one map, curve or value from an image, in real units
icarus show IMAGE.bin DEF NAME --tsv              # a table as tab-separated text with its axes (--rows/--cols: a block)
icarus diff ORIGINAL.bin TUNED.bin --def DEF      # what a tune changed, map by map and cell by cell
icarus diff ORIGINAL.bin TUNED.bin --def DEF --delta --percent   # also each cell's difference (new minus old) and percent of old, in the definition's units
icarus find IMAGE.bin 800 1600 0x960 --cell u16 --be --tolerance 2   # where a run of numbers sits in an image with no definition
icarus find IMAGE.bin --copies 0x212:40           # where those bytes appear again (a map kept twice)
icarus find-maps IMAGE.bin [--vs TUNED.bin] [--xdf OUT.xdf]   # places that look like maps (guesses, never edited); --vs: the ones a tune changed
```

`diff` is the quickest way to learn from an existing tune: give it the stock image and a modified one, and it names every
map that changed and shows each cell's old and new value.

A definition (DEF) is a TunerPro `.xdf`, an ASAM MCD-2 MC `.a2l` (ASAP2, what calibration tools use) or an EcuFlash or
RomRaider ROM definition `.xml` (what Subaru tuners share); Icarus tells them apart by their contents, and all work the
same everywhere (`def`, `show`, `set`, `diff`, the Maps page), except as the
edits refused while a check is open say (under Editing maps and checksums). From an A2L it
reads `CHARACTERISTIC`s of type `VALUE`, `CURVE`, `MAP` and `VAL_BLK` (a block of values, `NUMBER` or a two-dimensional
`MATRIX_DIM`, shown as a table with numbered rows and columns) with their record layouts (`FNC_VALUES` row or column order,
`AXIS_PTS_X/Y`, alignment, byte order), `COMPU_METHOD` `IDENTICAL`, `LINEAR`, `RAT_FUNC` (the form with one real value
per stored number) and `FORM` when its formula is plain arithmetic in `X1` (numbers, `+ - * /`, parentheses), fixed axes, shared axes (`COM_AXIS` and its `AXIS_PTS`, which are listed as elements too) and axes stored
with the values; `FUNCTION`s become categories. The image is taken to start at the A2L's lowest memory segment that is not
RAM (`icarus def` prints the offset). Everything else (conversion tables, formulas with functions, bit operators or a second
input, bit masks, 64-bit integers, point counts stored in the image, rescale and curve axes, three-dimensional blocks,
`/include`d files, keywords it does not know) leaves that element out, listed with the reason, rather than guessed.

From an EcuFlash or RomRaider definition it reads the `romid`, the bases it includes (from the same folder: `XMLID.xml`
or any `.xml` file whose `romid` has that id), scalings (expressions both ways, storage type, byte order, units,
format), and `1D`, `2D` and `3D` tables with stored and static axes. An expression it cannot read, a switch, a list of
named values, a table that does not say its byte order, and what the format does not confirm (`flipx`/`flipy`, a table
described twice) are left out by name; the rest loads. A nonzero RomRaider `ramoffset`, and a RomRaider file of many
ROMs, are refused, since neither is guessed. A definition is read only from a regular file, so not from a pipe such as
`<(...)`.

`icarus def export DEF --xdf OUT.xdf` writes a definition Icarus reads as a TunerPro XDF, so a definition I fixed can be
saved. It never writes over DEF or a file DEF was built from, nor over any other file without `--force`, and it
writes the file whole or not at all. An element the XDF cannot hold is named and nothing is written. An element Icarus
shows but does not edit while a check is open is never written, since TunerPro would let it be edited: while ICA-55 is
open, that is every element of an A2L. If elements would be missing (not read, or resting on an open check), the
export stops and lists them; `--partial` writes the XDF without them.

**Vehicle**, through an OBD-II adapter:

```sh
icarus obd info  --adapter A    # adapter, protocol, VIN, modules, calibration IDs, check-engine light, readiness monitors
                                # (since the clear and this drive cycle), the OBD standard, a recent clear, in-use counters
icarus obd codes --adapter A    # stored, pending and permanent trouble codes per module
icarus obd egr --adapter A      # EGR: commanded against actual, temperature, Mode 06 EGR results, EGR codes explained (--stand: the test-stand checklist)
icarus obd health --adapter A   # codes, monitors, misfires and fuel trims beside this vehicle's earlier checks
icarus obd bench --adapter A    # how fast this adapter logs: values and requests a second, answer times (below)
icarus obd pids  --adapter A    # the live values each module offers, and what each one means
icarus obd live  --adapter A 0C 06 07 14 44 --csv run.csv   # watch values (PIDs in hex), optionally into a CSV log
icarus obd live  --adapter A 70         # an answer that holds several values (a boost target beside the boost) gives a column each
icarus obd live  --adapter A 6D --raw   # the bytes of one answer, also of a value Icarus has no formula for
icarus obd scan  --adapter A --make toyota   # every module (ABS, airbags, cluster...): identity and trouble codes
icarus obd module 7B0 --adapter A            # one module, by its request ID (750.40: behind the gateway at 750)
icarus obd discover 750.2A --adapter A    # find its identifiers (maps, then 22 by priority); resumable, read-only, --charger
icarus obd find 750.2A --adapter A        # 21 01 to 21 FF of one module
icarus obd checklist                       # prints the safe list of marks for labeling a found identifier
icarus obd checklist --step 1 --speed 0    # enters a mark (locked while the speed is above 0 or not given; --who passenger|afterward)
icarus obd dbc opendbc_toyota.dbc --reads RUN --frames CAPTURE   # check my downloaded DBC file (license, outside any repository), then propose labels for unnamed bytes and broadcast frames: shown and kept unverified, never written into a profile
icarus data proposals                      # the labels it proposed, numbered, each with what it rests on and the set it was read with
icarus data confirm SET 3 --name "Oil temperature"   # keeps number 3 in that set, under the name I type; "not checked" until I mark it so (icarus obd data --check)
                                           # the window does both: Modules page, "Findings to name" (no vehicle needed)
icarus obd module 7C0 --discover --adapter A # and what it has: the codes it can set, its identification block, its
                                             # local identifiers (reads only, of a module Icarus knows; below)
icarus obd asbuilt 726 --adapter A           # a module's as-built configuration block, saved in the vehicle's folder
```

Which VIN the modules keep is checked by all of them (`obd scan`, `obd module`, a report with `--scan`, the window's
Modules page). The VIN a scan tool reads (09 02) is itself one module's, the engine computer's on most vehicles, so it is
no reference: a used engine computer not yet given this vehicle's VIN answers with its donor's. So each module's 09 02
answer and each module's stored VIN (22 F190, read with its identity as every scan reads it; nothing more is asked of any
module, the airbag and key modules included) count alike, one vote a physical module. One computer answering at two
addresses is one vote: the built-in profile marks them (`same_as`: Toyota's engine computer at 700 is the one at 7E0,
its transmission computer at 701 the one at 7E1), and two addresses whose identity reads give the same part and
software numbers are taken for one. A module giving two VINs (its 09 02 answer and the one it keeps) gets no vote, and
that is said. The VIN more than half of the voting modules keep, with no other as many, is the vehicle's; a module that
keeps another is flagged "possibly from another vehicle (a swapped or used module)", with whether it answers 09 02 with
it or keeps it, and how many modules keep the vehicle's. Two modules that disagree, a tie, or several VINs none of which
most modules keep are said as a disagreement, and no module is accused. When the modules' 09 02 answers differ, or the
09 02 answer is not the VIN most modules keep (Icarus names the vehicle's folder by the 09 02 answer), that is said too,
and the report's Vehicle table and the Vehicle page give the VIN most modules keep with the 09 02 answer masked. A
blank VIN (none, all zeros, all F's) or a masked one is no vote: a new module or a bench ECU keeps nothing there. A
stored VIN that is not the vehicle's is someone else's, so it is shown masked as every VIN Icarus shows outside the
Vehicle line is (`5TFICARUSSI******`, its serial hidden). `obd scan` prints each module as it is found, every stored VIN
masked then (which is the vehicle's is known only once all of them are read), and the check at the end; Ctrl+C or a lost
adapter ends it with what was found, the check over that, and "scan stopped".

Live values (`obd live`, Live data and Record in the window) go up to six to a request on CAN vehicles, as SAE J1979
allows: one wait for the modules' answers instead of six, each answer split by the values' known lengths (one that does
not split exactly is not read, and a module that refuses several at once is asked one value at a time). Older protocols
allow one value a request.

After its first minute, `obd live` stops asking for a value the vehicle never answered, and for one that equalled an earlier
value at every reading while both changed (a vehicle may list PID 46 ambient and never fill it, or answer PID 3D catalyst
bank 2 with a copy of 3C), and says which it dropped; the column stays in the log, empty, and the other values are read more often. Two values
that only sat at the same number (fuel trims at 0 while the engine warms) are not copies and stay. `--all` asks every value
the whole time. A recording (the window's Record drive, `icarus record`) does the same for the values it reads in turn: one
asked at least three times in the first minute without an answer is no longer read, and the status line says so (copies are not judged there: those
values are read at different moments).

### Recording drives with no window

```sh
icarus record --adapter /dev/ttyUSB0@115200    # record now, until Ctrl+C (or SIGTERM)
icarus record --auto                           # wait for the adapter and the engine; one recording per drive
icarus record --auto --watch-list snow         # the same, watching the "snow" list on this run
systemctl --user enable --now icarus-record    # the same as a user service (installed off)
icarus record redecode ~/Documents/Icarus/logs/drive-2026-11-27_183005.csv   # module values decoded again
```

`icarus record` and the window's Record drive use one recorder: every standard value the vehicle offers (fuel trims,
timing, air flow, throttle and mixture every sweep, the rest in turn) and each module's own values (transmission fluid
temperature, knock correction...) from the vehicle's module-data set, as `icarus obd data` chooses it, one request at a
time through module data's gates and pacer. Each module request's raw answer is kept in the file beside its decoded
values, so `icarus record redecode` decodes an old drive again once the set is improved. A module that leaves three
reads in a row unanswered is asked nothing more that drive, and all its requests go with it, said in one line: "not
answered on this vehicle" for those that never answered (the standard values were answering, so the vehicle was
awake), and "stopped answering (ignition off?)" for those that answered before. A request that got no answer on three
drives in a row (five minutes or more with the engine running) is left out of the next recordings, its columns too, and
said in one line at the start. It is asked again after 30 days, or when the set is imported again; one answer forgets it.
The count is in the vehicle's `Definitions/module-data-silent.toml`; delete the file to have everything asked again.
Module values are read just after the standard ones of their row (about a quarter of a second), and the row's time is its
start: allow for that when setting two values against each other. Each part file begins with
`#` lines in one order: the adapter, the vehicle's garage folder name (never the VIN), the module-data set, the
calibration the modules reported when it connected (`# calibration:`, "Comparing drives"), when the part began, the
tank it runs on (a fuel line worked out when the file is read goes here too), the GPS (`# gps:`: the GPS followed and
whether it had a fix as the part began, that it did not open, that the settings did not read, or that none was chosen;
"GPS"), and in a second part and later which drive it is a part of (`# part N of the drive that began in ...`). `--auto` (what the service runs)
waits for the adapter (`--adapter`, `ICARUS_ADAPTER`, else the one the window connected to last), starts once the engine
runs, and ends the drive once the engine has been off, or the adapter gone, for `--off-after` seconds (120); an engine
started again within that time goes into a part file of the same drive. The window's Record drive stays on through a
stop instead: its first file begins with the first row the vehicle answers (so a recording started long before the
engine leaves no file of a header alone), and a file is closed once nothing has answered, the adapter has been gone, or
the engine has been under 400 rpm with the vehicle standing, for 30 seconds; a hybrid moving on its battery, or the
engine stopped for a short light, closes nothing. The next part file begins when that ends, its `# part` line saying
what ended it (the engine started, the vehicle moved, the vehicle answered again, the adapter came back); a stop ends
only on the engine running or the vehicle moving as read, so a missed speed reading starts no new part. While a file is
closed, Record drive stays on and keeps the recording lock and the laptop awake (the lid closed at a stop for fuel does
not suspend it). No rows are written while a file is closed: the stop's first 30 seconds are the closed part's last
rows, and the next part's `# began:` line says when it ended, so how long the vehicle stood is known; idle time and idle
fuel count only the engine running, which is never during such a stop. A part's file that cannot be made, written or
closed ends the window's recording with the reason (the adapter stays connected); `icarus record` says it and tries
again at the next row. A second recording in the same second gets a number, up to 100 names.
`icarus obd data --every MS --csv FILE` closes its file once no module has answered for 30 seconds (never for the engine
being off: a key-on watch of the doors and locks goes on), asks the silent modules again every 15 seconds, and goes on
in a file beside it when one answers (`FILE-part2.csv`, or `FILE-part2-2.csv` and on when that name is taken, up to 100
names, never over a file). A key off that answers CAN ERROR or UNABLE TO CONNECT is no answer, so the modules are not
dropped for the run. Each row is flushed as it is written and a file is synced when it closes; a file that cannot be written ends the
watch with the reason, the vehicle's module-data state saved first. The adapter is held by one program at a time,
and while a drive is being recorded the window connects to no real adapter by itself and says so ("Which adapter the
window connects to"); the service opens the remembered adapter only while the device there names itself an OBD
adapter. A glitch does not end a recording: a failed sweep is tried again,
and after a few the adapter is opened again and the same file goes on. A tone and a desktop notification say when a
recording starts, stalls (no rows for 10 s), resumes and stops (with its row count); `--quiet` or `ICARUS_QUIET=1` silences
them for `icarus record`, and the window's Settings for the window. `sim:drive` is a simulated drive (engine off, running,
then off) for trying it.

**Watch lists.** Most module values are read in turn, each about once a minute on a large set; the ones on the watch list
are read every sweep, so knock, a shift or wheel slip can be tied to a moment. The lists are named and kept with the
GPS setting (`~/.config/icarus/recording.toml`), and one is marked for every recording:

| List | Every sweep | More slowly |
| --- | --- | --- |
| everyday | knock feedback, the gear, lock-up, the shift lever's switches, sport mode and sport shift | the all-cylinders misfire count |
| hills | everyday's | everyday's, and the transmission fluid temperature |
| snow | everyday's, and the four wheel speeds | everyday's, and the four-wheel-drive state |

Every value read every sweep slows the others on the list: the requests carrying them take turns, two a sweep, and each
costs the rows a second a little. So the slower entries (a line `slow: NAME` in a list) are read one every 2 s or so, in
turn among them (each about every 2 s times their number: 4 s for hills' two), in the place of the value read in turn
instead: no request more in a sweep, so knock and the gear keep their pace and the
rows a second are unchanged; the other values read in turn come a little less often (where one in turn goes every other
row at about 3 rows a second, about one turn in three goes to a slow entry). Snow's four wheel speeds are read every
sweep and so share the two a sweep with knock and the gear.

Settings (Watch lists) shows each list, edits it (a built-in list I change is my version of it, until Back to its
built-in values), makes a new list from the one shown, deletes my own, and marks the one for every recording; Live data
picks the list for the next recording. `icarus record --watch-list NAME` picks one for a run; `--watch NAME` adds names
to read every sweep, or alone watches only those names (as before watch lists). Each entry is matched against the
vehicle's module-data set as whole words of a value's name; an entry the set does not have is named when the recording
starts, not dropped silently, as is one that rides in a request read every sweep already, and the start says which list
it reads. The values I watched before watch lists, when they were not the defaults, are kept as "my list" and marked for
every recording, once: a "my list" deleted stays deleted.

### How fast an adapter logs

```sh
icarus obd bench --adapter bt:AA:BB:CC:DD:EE:FF            # 30 s; --secs N for 1 to 600
icarus obd bench --adapter /dev/ttyUSB0@115200 --digit     # the same with the response-count digit
```

For N seconds it reads what a recording reads every sweep (the fast values, as far as the vehicle offers them, by the
recorder's own call) and nothing else, then prints the adapter and the protocol, the values and the requests a second,
the mean, the 95th-percentile and the longest answer time, and the timeouts, adapter errors, unanswered requests and
unreadable answers, with everything again in one line to paste into a log. One command per adapter compares two of them
on the same vehicle. Reads only (service 01).

`--digit` (an ELM327 or STN adapter only) is an experiment to be measured with this command, off everywhere else: the
standard reads carry the ELM327's response count, one hex digit after the request (`010C1`) that tells the adapter how
many lines of answer to wait for, so it prompts as soon as they are in instead of waiting out its timeout (the ELM327
data sheet, from v1.3; it warns that a number too small causes trouble on the bus). Icarus sends the number of CAN
frames the answer takes, a line each as it reads them (known from the values' lengths), only with a service 01 read,
only on CAN and only when one module alone answered the connection's first request (with two, the count would cut one
short). A request that fails with the digit is asked again at once without it, counted as a request of its own
("Asked again"), and three such in a row turn it off for the connection, which is said. The last line of the report
says whether it went out. `--adapter sim:engine` is a simulated vehicle with one OBD-II module, to try it on.

`scan` and `module` work like a dealer tool (Techstream, FORScan): they talk to each module directly in UDS (ISO 14229) or
the older KWP2000 that many Toyota modules still use, not only to the engine's standard OBD-II side. A guard in the code lets
only reading services out: clearing codes, writing, actuator tests and programming are refused until the safety steps exist.
Modules behind a gateway (Toyota's body modules at 750, each with its address byte: main body 40, tire pressure 2A) are
reached with the adapter's extended addressing (`ATCEA`): their identity and codes, read only, with no Clear button. An
adapter that shows the address byte in answers and one that strips it are both read. Such a module's answers start with its
own address byte, and an ELM327 drops an answer that does not start with the address it is set to, so it is told that byte
too (`ATTA`); and since they come up to a quarter of a second after the request, it is told to wait up to 0.6 s (`ATST96`,
`ATAT0`). Both go back to the adapter's defaults before the next ordinary module is asked. A value read again goes with the
number of CAN frames its last answer took, so the adapter does not wait that long after each answer too. The addressing and
the wait are proven on my truck with an OBDLink EX (2026-12-23); the count is not measured on it yet.
`asbuilt` reads a module's whole as-built configuration block (FORScan's name for Ford's identifiers DE00 on: `22` reads
only, until the first one the module does not have) and saves it in the vehicle's `Definitions` folder, never over an
earlier one: the way back before any configuration change. It never sweeps an airbag or occupant module, nor an
immobilizer, smart-key or certification module that a vehicle profile or a module-data file names, and a chassis or
driver-assist module (ABS and stability control, brakes, steering, radar, cameras, cruise, lane and parking assistance:
by its kind or name in its module-data file, the common abbreviations such as MDPS, SCC, ACC or SAS and names run
together such as ParkAssist included, or by the name the vehicle's profile gives its address, such as Toyota's 7B0 and
7A1, also when the set chosen was made for another make) gets identity only, unless its file in the vehicle's module-data
set (`icarus data`, chosen as `obd data` chooses it, or `--set`) lists identifiers DE00-DEFF: then exactly those are
read. Each refusal says why, and nothing is sent.
`scan --sweep` (and a profile's module with no answer ID written down) does not take a module's answer ID to be its
request ID + 8: the probe (tester present, `3E`) listens to every diagnostic ID, 700-7FF (`18DAF1xx` on 29-bit CAN), on
a CAN interface, the Mongoose, and an ELM327 or OBDLink (its receive filter cleared with `ATCRA` and opened for the
probe only: `ATCF700` and `ATCM700`, or `STFAP` on the STN chip). Only an answer to the probe counts, not from another
module's answer ID, and one heard from elsewhere than the guess is asked once more there before it is believed; the
module is then read at that answer ID. An ID heard sending an answer of any kind in a probe's time (another read's, a
refusal, the start of a long message) is some module's answer ID, and is never sent on in that scan. On a CAN interface
the probe sends no flow control into another node's long message. The adapter's wide filter is not yet checked on a
real ELM327 or OBDLink, so the probe there finds at least what asking at the request ID + 8 alone found: when nothing
answered at that guess through the wide filter it asks there alone too, and an adapter that refuses the wide filter is
asked at the guess alone for the rest of the connection. Through the OpenPort (a J2534 channel takes in only the IDs it
has a filter for) the probe listens at the request ID + 8 only.
On a vehicle whose OBD-II runs on 29-bit CAN (most Hondas), modules are asked at their 29-bit IDs (`18DAxxF1`, answered
from `18DAF1xx`; `ATCP` and `ATSH` set the header): a scan asks the engine and transmission at `18DA10F1` and `18DA18F1`,
`--sweep` every `18DAxxF1`, and `icarus obd module 18DA30F1` one of them. A profile can name a range of request IDs
answered a fixed distance away: GM's body modules (requests `240`-`24F`, answers 400 higher) are asked that way, each named
by its number. 29-bit modules and GM's body range are read only, with no Clear button.
A module written down with `bus = "ms-can"` (Ford's medium-speed CAN on pins 3 and 11) is asked through an OBDLink: Icarus
switches the STN chip to that bus (`STP53`) for that module's requests only and back to the vehicle's own protocol
(`ATTP6`, tried, not set with `ATSP6`; with the adapter's memory function on, it is stored as the default all the
same) afterwards, whatever happened (a failed way back is
tried again before the next request); a plain ELM327 lists such a module as not reachable, with the reason. A request longer than one CAN frame goes as `STPX` on an OBDLink and is
refused on a plain ELM327. These STN commands are from the STN11xx/STN22xx reference and have been tested on the
simulator only (`elm::STN_UNVERIFIED`).
A module's codes are asked for in every read-only form in turn (UDS `19 02` with the status masks FF, 2F, 09 and 08;
KWP2000 `18` with status 02 and 00; ISO 14230 `13` with and without the group), since modules refuse the forms they do not
support; when none gives them, Icarus shows what each request got (no answer, or the module's refusal and its reason).
A UDS code whose status has none of the failure bits (failing now, failed this cycle, pending, confirmed, failed since
codes were cleared, warning light) is counted, not listed: many modules (my Tacoma's engine and transmission among them)
answer `19 02 FF` with every code they can set, marked only "not tested", and such a module shows "no trouble codes (N it
can set, none failed)". A module whose status bits include none of the failure bits has every code it lists shown.

**What a module has.** `icarus obd module ID --discover` asks one module three more things, with reads only:

- every trouble code it can set (UDS `19 0A`), with the status bits it supports;
- its identification block, `22 F180` to `22 F1FF` one identifier at a time: what answers is shown with its value,
  what is there but locked is shown as "exists, locked", and the rest is counted as not there. Four identifiers are
  never asked: the VIN's (`F190`), the module's serial number's (`F18C`), and the two that hold a repair shop's code or
  a tester's serial number (`F198`, `F19A`). Those the identity read above has just asked (`F187` and its like) are not asked
  again: the block shows what that read got, and a refusal that says "not there" gets the one more request that
  confirms it, as every such refusal in the block does. What the other identifiers hold is each maker's to say, so a value can
  still tell my vehicle from another: a VIN in a value is shown masked (and is masked in a `--record` session), and
  everything else is on my screen, and on that session's file, as it was read, to look through before sharing;
- on a make whose profile says its modules keep them (`local_id_maps = true`: Toyota's), its local identifiers by
  their bit maps: `21 00` lists identifiers 01 to 1F and says whether a map at `20` follows, and so on up to `E0`.
  Icarus asks `21 00` and then each map the one before lists, never a map that none lists, then up to 16 neighbors of
  the listed identifiers (the one just before and the one just after each), since a module can answer an identifier
  its maps leave out. The numbering is as I understand Toyota's maps, the one OBD-II's PID maps use: I have opened no
  document of Toyota's for it and Icarus has not tried it on a vehicle, so each map's own bytes are shown beside what
  was made of them.

`icarus obd info` shows which service 09 info types each module offers (`09 00`) under the module.

These reads have an allow-list of their own that holds nothing else: no session change, no security access, no
write, no output test, no routine, no memory read. A locked identifier stays locked. They are paced like module data
(50 ms or more after each answer), and a refusal is asked once more before it is believed, as module data does. A
module that leaves three reads in a row unanswered, is still busy after four tries, or refuses three reads in a row
the same way is left alone, and the three reads together send one module 336 requests at most.

Only a module Icarus knows is asked: one the make's profile names (the built-in one, or my file for the make in
`~/.config/icarus/vehicles/`), or one whose file in the vehicle's module-data set gives it a `kind`. A module at an
address nothing names could be an immobilizer or a smart-key module that no list knows of, so on every make it gets
its identity and codes as before and nothing more, and the command says how to name it. So does a module Icarus knows
as an airbag, occupant, immobilizer, smart-key or certification module, one that calls itself any of those in the
identity just read from it, and one of unknown kind where it could be the airbag module. That is as far as Icarus
can tell: a module a profile names wrongly is asked as what the profile says it is. A chassis or driver-assist module
(ABS, steering, radar, camera...) gets the code list only, unless its file in the set lists identifiers to read
(`--set SET` as for `obd asbuilt`). `--make NAME` names the make where the VIN does not; beside a VIN that says
another make it lifts nothing, since the gates of both makes then hold, for `obd asbuilt` as well. `ID` is a request
ID, or `750.40` for the module behind the gateway at 750 with address byte 40; a module on 29-bit CAN gets its
identity and codes and none of these reads. Ctrl+C ends it between two reads with what was read shown. What each
request did (an answer's length, or the refusal) goes into the vehicle's record as for any module read, so a second
run does not ask again what the module said it does not have (`--fresh` asks everything); nothing is kept for a
guest's vehicle, and the simulated vehicle and a replayed capture are no vehicle's. Tested on the simulated vehicle
only.

**Vehicles.** Icarus is for any make: what it knows about each one (where its modules answer, its quirks) is a small TOML
file in `crates/icarus-obd/vehicles/`, picked by the VIN. Built in: Toyota/Lexus, Subaru, Ford/Lincoln, GM, Stellantis,
Honda/Acura, Nissan, Hyundai/Kia, Mazda, VW/Audi, BMW/Mini, Mitsubishi, Volvo/Polestar,
Mercedes-Benz, Jaguar/Land Rover, Porsche, Suzuki, Renault/Dacia, Peugeot/Citroen, and a generic OBD-II profile. The VIN picks
the profile: by who built the car, else by the make NHTSA's table gives it. A file of the same name
in `~/.config/icarus/vehicles/` replaces a built-in one, and a new name adds a make, so a module found on a vehicle can be
written down without rebuilding. Addresses from public sources are marked "not yet checked" until seen on a real vehicle.

Every `[[module]]`, `[[test]]`, `[[setting]]` and `[[service]]` can say where it came from with `source`: a document, a
URL pinned to a version, or, for an entry learned on the Learning page or with `icarus learn`, "learned by watching
another tool on DATE, session learning-DATE-TIME.md" (the session's file in the vehicle's Logs folder, filled in by
itself). The Modules, Tests and Module settings pages show it beside whether the entry was checked on a vehicle. A maker's
code in `[codes]` is its meaning as text, as before, or a meaning with the vehicles it fits and its own source, or several
such meanings, of which the vehicle picks its own.

The built-in profiles carry these in place. My own files never do: an older Icarus (the build I roll back to) reads
`~/.config/icarus/vehicles/MAKE.toml` refusing any field it does not know, and would lose the whole file, the key modules
it fences among it. So they go in `MAKE.more` beside it, which an older Icarus never reads; the Learning page writes a
learned entry to `MAKE.toml` and the session it came from to `MAKE.more`, and refuses to put in `MAKE.toml` anything an
older Icarus does not read (a source, `same_as`, a code as anything but its text, even a table with only its meaning). A
`MAKE.more` that does not read is said and left out, and `MAKE.toml` loads all the same; a learned entry added beside
one is added, with "its source not kept" said:

```toml
# toyota.more
[[source]]
of = "test"                 # "module" (by tx, and ext behind a gateway), "test", "setting" or "service" (by name)
name = "Radiator fan"
source = "learned by watching another tool on 2026-12-01, session learning-2026-12-01-1940.md"

[codes]
P1A00 = "brake light switch"
P1A01 = [
  { meaning = "fuel pump A circuit", engines = ["ICR-1"], source = "bulletin 00-001" },
  { meaning = "fuel pump B circuit", engines = ["ICR-2"], years = [[2016, 2023]], models = ["Racer"] },
]
```

`years` are model years: the VIN's, with the year I named the vehicle by settling which 30-year cycle its code means (a
digit in position 7 otherwise reads a 2017 as a 1987); module data's year limits go by the same year. `models` and
`engines` go by the name I gave the vehicle in the garage, written as year, make, model, engine (`icarus garage VIN
"2017 Toyota Tacoma TRD 3.5L"`). A model fits when its words begin the name after the make, the longest listed model
winning: "Tacoma" fits a "Tacoma TRD 3.5L", "Silverado 1500" a "Silverado 1500 5.3L", and of "Corolla" and "Corolla
Cross" a Corolla Cross takes the second; a hyphen does not count, so "F150" and "F-150" are alike. An engine need only
be whole words in the name ("3.5L" or "V6" fit "Tacoma 3.5L V6"). A meaning with a limit fits only a vehicle known to be
inside it: with the vehicle not named, no model- or engine-limited meaning is taken, and the code is said to be the
maker's own with no meaning rather than given another vehicle's. Where both a limited meaning and one for every vehicle
fit, the limited one is taken. Every place a code is explained (the Vehicle and Modules pages, `icarus obd codes`, `icarus
dtc`, a report, `icarus mcp`) chooses by the same vehicle. A profile without these fields loads as it did; a field Icarus
does not know is refused, as before.

```sh
icarus vin VIN       # where it was built, maker, model, year, engine, body, driven wheels and check digit, all offline
icarus vehicles      # the makes Icarus knows
```

The adapter `A` is one of:

| | |
| --- | --- |
| `sim` | a simulated vehicle (engine + transmission, a P0171 lean code to diagnose): try everything without a car |
| `bt:AA:BB:CC:DD:EE:FF` | a paired Bluetooth adapter such as the OBDLink MX+ (RFCOMM channel 1; `#2` picks another) |
| `ble:AA:BB:CC:DD:EE:FF` | a Bluetooth LE-only adapter over the ATT channel, reading only like every adapter (ICA-187). HM-10-based adapters (serial service FFE0/FFE1, JNHuaMao data sheet) are expected to work by default; the OBDLink CX, Vgate iCar Pro BLE and Veepeak BLE are unconfirmed targets, reachable only behind `#unconfirmed`, which also tries FFF0, FFE0 with FFE2, 18F0 and a vendor service, which no maker document or real adapter of mine confirms yet. Not yet tried on a real adapter |
| `/dev/ttyUSB0[@115200]` | a USB adapter (38400 baud unless given) |
| `tcp:192.168.0.10:35000` | a Wi-Fi adapter |
| `can:can0` (or just `can0`, `vcan0`) | a Linux CAN interface (SocketCAN), such as a CANable set up with `ip link set can0 up type can bitrate 500000`; one program sends on an interface at a time (ICA-241: an advisory lock per interface, the second is refused naming the first; watching is never refused), and the Bus page refuses an SLCAN path whose device is an OBD adapter or a J2534 cable; on an interface with mtu 72 (CAN FD) frames of up to 64 bytes are used too (ICA-190: single frames to 62 bytes, messages of thousands, and the bus watch counts FD frames) |
| `slcan:/dev/ttyACM0[@baud][#bitrate]` | an SLCAN adapter, for watching the bus only (listen-only; see The bus) |
| `openport` (or `openport:/dev/ttyACM0`) | a Tactrix OpenPort 2.0 J2534 cable, through Icarus's own driver for it (docs/INTERFACES.md) |
| `mongoose:/dev/ttyACM0` | a Drewtech Mongoose Pro J2534 cable on that port, through Icarus's own driver (11-bit CAN; docs/INTERFACES.md) |
| `sim:j2534` | the simulated vehicle behind a simulated J2534 device |
| `replay:FILE` | no vehicle: a capture played back, a real vehicle's recorded answers (see Playing a capture back) |
| `sim:replay=FILE` | the simulated vehicle answering its live values from a drive recording |
| `sim:bench[:OPTION,...]` | a spare engine computer on a bench harness, simulated (see A simulated bench ECM) |
| `sim:j1979-2` | the simulated vehicle on OBD over UDS (SAE J1979-2): no answer to `01 00`, `22 F400` instead (see Trouble codes) |
| `sim:subaru` | the simulated vehicle as a turbo Subaru whose engine computer answers SSM, for `icarus obd ssm` |
| `sim:bmw` | the simulated vehicle as a BMW: its modules answer on 6F1 by their own address (12 the engine) |
| `sim:battery=11.4[/10.8]` | the simulated vehicle with its engine off and the battery at that voltage, or falling to the second (see A low battery) |
| `sim:diesel` | the simulated vehicle as a diesel with EGR: PIDs 2C, 2D, 69, 6B, Mode 06 MID 31 and P0401/P0404 (see EGR diagnosis) |
| `doip:HOST[:PORT][#TARGET]` | a vehicle over Ethernet (DoIP, ISO 13400-2: newer VW and Audi, Volvo), read-only (see Vehicles over Ethernet) |

`ICARUS_ADAPTER` sets a default; `--read-only` (or `ICARUS_READ_ONLY=1`) makes the run read-only on any adapter, and
`--guest` makes it a guest session (read-only, and nothing of the vehicle kept).

### A low battery

With the engine off, the ignition and every module draw on the battery while Icarus reads. So the battery is measured first,
at the OBD port. Under 11.8 V with the engine not running, Icarus says so at once: start the engine, or keep it short and
switch off. Under 11.0 V a long read (a report, a scan, module data, live values) does not start; `--low-battery` reads
anyway, and in the window a second press within a minute does. These four measure again about every ten seconds and
stop when the battery falls under 11.0 V; a report keeps what was read until then and says at its top that it is not whole. A running
engine charges the battery, so nothing is said then. An adapter that measures no voltage says so and reads. These limits are
my own rules of thumb, and an adapter's reading can be off: a multimeter on the battery settles it.

### Vehicles over Ethernet (DoIP)

Some newer vehicles are diagnosed over Ethernet, not CAN: newer VW and Audi (MQB-evo, MEB), Volvo's SPA cars and,
unconfirmed, some newer BMW G-series. An Ethernet OBD cable joins the port to this computer's network port, and the
vehicle's gateway (a "DoIP entity") answers at an IP address. Icarus speaks DoIP (ISO 13400-2) itself, read-only for
now. BMW's F-series Ethernet is not DoIP: it is BMW's own HSFZ (TCP 6801, UDP 6811), which Icarus does not support.

```sh
icarus doip find 192.0.2.10                  # the entity at that address: its VIN, logical address, EID and GID
icarus doip find --broadcast                 # every entity on the local network (a broadcast: only when I say so)
icarus obd info --adapter doip:192.0.2.10    # the VIN (22 F190) and the gateway's identity
icarus obd codes --adapter doip:192.0.2.10#12   # the codes (19 02) of the module at logical address 0012
icarus obd module 12 --adapter doip:192.0.2.10  # one module's identity and codes, by its logical address
```

- Discovery sends one vehicle identification request on UDP port 13400 to the address given, and takes only that
  host's answer. It broadcasts only with `--broadcast`; without it, a broadcast address (one ending in .255 too) or a
  multicast one is refused.
- The link activates routing over TCP port 13400 as tester 0E80, the testers' range for the maker's own diagnostics.
  `ICARUS_DOIP_TESTER=0E00` sets another address.
- A name is looked up for 5 seconds at most; an address needs no lookup.
- `#TARGET` names the module a broadcast read goes to, in hex. Without it, it is the gateway itself. A tester's address
  (0E00-0FFF) or a functional one (E000-EFFF) is refused, as 7DF is on CAN.
- The VIN is whatever answers at that address says. What is kept in the vehicle's record names the address it came
  from.
- Every request is a read. A write, a routine, a session change or a reset is refused before it is sent, as on every
  other link, and the Read-Only switch and `--read-only` hold too.
- Tested on a simulated DoIP entity only. Trying it on a real vehicle (read-only, with an Ethernet OBD cable) comes
  later.

### Playing a capture back

Everything Icarus decodes was first tried on the simulated vehicle, whose answers I made up. `replay:FILE` puts a real
vehicle's own answers under the same commands and the same window, with no vehicle there:

```sh
icarus obd report --adapter /dev/ttyUSB0 --record session.txt   # on the vehicle: the session, written when it ends
icarus obd report --adapter replay:session.txt                  # anywhere, later: the same report from the file
icarus obd scan --make toyota --adapter replay:scan.txt         # what depends on the make needs it named
icarus obd data --set obdlink --make toyota --adapter replay:obdlink.pklg   # a phone app's capture, replayed
icarus-app --connect --adapter replay:session.txt               # the window on it
```

- **The file** is any capture Icarus reads: a phone's Bluetooth log, a bus log (`icarus bus watch --raw`, `candump`),
  or an adapter transcript in text, which is what `--record FILE` writes and is easy to write by hand
  ([docs/CAPTURES.md](docs/CAPTURES.md)). It is the file I name and no other: nothing looks for one, there is no
  default. A regular file only, at most 256 MiB of a Bluetooth log and 32 MiB of text, and at most a million
  requests; a file that is none of these forms, or is longer, is refused with the reason.
- **What it answers.** A request is matched by the module it goes to and its bytes, and answered as that module
  answered in the capture, in recorded order, starting over when the recording runs out: long answers, "response
  pending" and refusals as they were. Anything the capture does not hold is no answer (`NO DATA`). Nothing waits to
  imitate the vehicle's timing.
- **No VIN and no serial number.** Both are masked as the file loads, whatever it held, so neither is ever shown. The
  VIN a replay gives is always seventeen asterisks, whether or not the capture had one, which Icarus takes for a blank
  VIN: the vehicle is not known from it. A module-data set is named with `--set`, and the make with `--make` where a
  command takes one.
- **A replay is not a vehicle.** The link itself says it is a replay, and nothing about it is kept as a fact about a
  vehicle: no vehicle folder, no record of what its modules answered, no code, health or calibration history, no fuel
  line, no name, tires or Read-Only entry under its VIN, and the file is not remembered as the adapter to start with.
  A report is saved where reports without a vehicle go, and it names its adapter `ELM327 v1.5 (Icarus replay)`. A drive
  recorded on one (or on the simulated vehicle) carries a `# stand-in:` line under its `# adapter:` line, and no
  vehicle's maintenance, odometer, fuel or gearing ever counts it; older recordings of the simulated vehicle are known
  by its calibration IDs or its module-data set and left out the same way.
- **Nothing is written to it.** The Read-Only switch, the allow-lists, guest mode and every check before a write hold
  as on any adapter. Beyond them, a request that would change a vehicle is never answered as done, even when the
  capture holds another tool's write and the module's "done": only a recorded refusal comes back, so Icarus never says
  a change happened. A replay has no battery to measure, which by itself refuses a clear.

What a replay does not do:

- It answers only what the capture holds, byte for byte. A capture of another tool answers what that tool asked: its
  module-data reads match Icarus's one for one, but several standard values asked in one request (as the live view and
  a recording ask them) are not put together from answers to each asked alone, nor the other way around.
- A session recorded by Icarus replays the same command only as far as that command asks the same things. Where it
  goes by the vehicle's make (`obd scan`, the tests, settings and services lists), the replay has no VIN to tell the
  make from: name it with `--make`, or the command asks for less and finds less.
- A command needs the capture to hold what it requires, as it would need a vehicle to answer: `obd info` ends with an
  error on a capture that lacks the readiness read (`01 01`).
- CAN only. Requests on K-line and J1850 in a capture are left out, and of a capture with both 11-bit and 29-bit
  requests only the width of its first one is replayed.
- A request longer than one CAN frame (over 7 bytes, 6 behind a gateway) can be in a recording made on a link that
  sends them (an OBDLink, a CAN interface), but the replayed adapter is a plain ELM327 that sends single frames, so
  Icarus does not ask it again on a replay.

`--record FILE` goes on a command that asks a vehicle's modules (`icarus obd ...`, `icarus record`) on a CAN link; any
other command refuses it before it starts. It writes every request and its answers when the command ends, and Ctrl+C
ends the command and still writes it (a second Ctrl+C ends the program). Before the adapter is opened it makes sure the
file can be written: its folder must be there and mine to write in, the file must not be there already unless
`--record-replace` says so (and a file that appears while the session runs is not replaced either), and it must not be
inside a git repository's working tree. Nothing is written in a guest session. It keeps at most 200,000 requests and
says so on the screen when a session ran longer.

A recording is private until I have looked through it. It is written readable by me alone, and it leaves out what the
adapter said of itself (its serial number, the battery's voltage). What is masked is only what Icarus knows to be
identity: the VIN where it is asked for by its own identifier (`09 02`, `22 F190`, `1A 90`, and written with
`2E F190` or `3B 90`), any run of 17 or more characters a VIN may hold, and a module's serial number by its own
identifier (`22 F18C`, `1A 89`, `2E F18C`). Everything else a module said is there as it said it: an odometer, an
as-built block, a maker's own serial or part-number identifier, a VIN cut across two identifiers. The commands that
speak to the adapter itself (`bus watch`, `learn`, `obd bench --digit`) are not recorded.

`sim:replay=FILE` is the other way around: the simulated vehicle, with its own VIN, codes and modules, answering its
OBD-II live values from a drive recording (the CSV `icarus record` and `obd live --csv` write). Each column that is a
value the simulated engine offers (`"Engine speed [rpm]"`, `"Vehicle speed [km/h]"` and so on) is answered from the row
of the time gone by since connecting, an empty cell holding the value before it and the last row staying once the
drive is over; every other column is left alone, and every other value is the simulation's own. It shows a real drive
moving through the gauges, the charts and a new recording.

### A simulated bench ECM

`sim:bench` is a spare engine computer on a bench harness, so I can try what Icarus does with one before mine is on the
bench. Only the engine computer answers: OBD-II's engine addresses (7E0, answering from 7E8) and 700, with a Sub CPU on
7E1/7E9 and 701 (an engine computer with a Main and a Sub calibration). Everything else on the bus is silent, and a bus
watch shows only the engine computer's own message. Icarus names 7E9 by its address, so the Sub CPU shows as the
"transmission", with its own module name (ECM2-EngineCtrlSub) beside it. Options go after a colon, separated by commas:

| Option | |
| --- | --- |
| `vehicle` | the same engine computer fitted in the simulated vehicle: its other modules (7B0, 780, 7C0, 7C4, the gateway at 750) answer as `sim` has them (`bench`, the default, has them silent), except its transmission, whose addresses (7E1/7E9, 701) are the Sub CPU's |
| `vin=donor`, `vin=blank`, `vin=unprintable` | the VIN it gives: a made-up donor's (the default), seventeen zero bytes, or seventeen bytes none of which print; the last two read as no VIN |
| `nosub` | no Sub CPU: the Main CPU gives both calibrations from 7E8 |
| `memory=1536` | its flash can be read by address, 1536 KiB of made-up bytes on each CPU, in the extended session (see Keeping a whole-ECU backup) |
| `obdlink` | the adapter is an OBDLink, which sends requests longer than one CAN frame, instead of a plain ELM327 |
| `volts=steady`, `volts=sag`, `volts=high`, `volts=fail` | the supply as the adapter measures it: 13.5 V (the default); 12.8 V sagging 0.3 V at each reading; 16.4 V; or read once at the connect and never again |
| `codes=none`, `codes=B2799+P0118` | the codes it keeps; by default B2799 (a maker's code: Toyota's engine immobilizer system) and three of the standard's that a harness with its sensors unplugged sets (P0113, P0118, P0335) |

```sh
icarus obd info --adapter sim:bench                          # both calibration IDs and CVNs, the donor VIN
icarus obd codes --adapter sim:bench:vin=blank,volts=sag     # a blank VIN and a sagging supply
icarus obd scan --adapter sim:bench:vehicle --make toyota    # the engine computer in the simulated vehicle
```

It answers reads only. Anything that would change it is refused, never taken: another session with "sub-function not
supported" (it has only the default one), clearing codes or a reset with "conditions not correct", and security
access, writing, output tests, routines and programming with "service not supported in active session" (my choice for
the simulation: it keeps all of those to a session it does not have). Asked of every module at once (7DF), it leaves
the refusals unsaid that ISO 14229-1 leaves unsaid there. Its calibration IDs, CVNs, part numbers and donor VIN are
made up. It is a stand-in like `sim`: never the adapter remembered for next time, a drive recorded on it is nobody's
drive, and nothing it answers is kept as a vehicle's: its donor VIN gets no vehicle folder, no calibration, code or
health history, no fuel log, gearing or Read-Only entry, and a blank VIN keeps nothing by VIN at all. A bench make (`--make`, the window's Bench make) is kept only on a connection whose
VIN reads blank, as on a real bench ECM; the donor VIN names Toyota, so none is needed there.

### Keeping a whole-ECU backup

`icarus backup` keeps what an outside tool read out of an engine computer, in `~/Documents/Icarus/Backups/<label>/` (outside
any repository), and sends nothing to any ECU, except for its own read below:

```sh
icarus backup import --tool NAME --label spare-1 --part-number P --main-cal-id ID --sub-cal-id ID main=A.bin main=B.bin eeprom=E1.bin eeprom=E2.bin
icarus backup show spare-1          # verified only when two independent reads of each part match
icarus backup export spare-1 main --out copy.bin   # byte for byte; never the EEPROM
```

Each dump is kept as it came, read-only, with its SHA-256. The EEPROM and immobilizer area is secret: kept, never shown,
exported, opened on the Maps page, or sent to `icarus mcp`.

Icarus's own whole read works on the simulated engine computer only for now; a spare one on the bench comes next:

```sh
icarus backup read --label try-1 --vault /tmp/try --adapter sim:bench:obdlink,memory=1536
```

It sends reading requests alone (`23`, in the extended session), with no unlock and no programming session: the engine off,
the battery and the engine speed looked at all the way, the whole flash read twice and kept only when both reads are the same.
A refusal, an answer that stays lost, a low battery or Ctrl+C stops it, and the computer goes back to its default session. A
plain ELM327 cannot send these requests; an OBDLink, an OpenPort and a Linux CAN interface can.

### Checking a bench ECM

Before any work on a spare engine computer on my bench, `icarus bench check` looks at it, reading only:

```sh
icarus bench check spare-ecm-1 --adapter /dev/serial/by-id/usb-...@115200   # a cable on USB, named every time
icarus bench check spare-ecm-1 --adapter sim:bench                          # the simulated bench ECM
icarus bench check spare-ecm-1 --adapter A --volts 12.8-14.2 --spread 0.1   # my own supply limits
icarus bench list                                                           # every baseline kept
icarus bench compare ~/Documents/Icarus/Bench/spare-ecm-1/baseline-....toml spare-ecm-1
icarus obd info --adapter A --bench spare-ecm-1                             # a bench session
```

It asks first, and I type each answer: that the ECM's BOOT pin is unconnected, that the harness was checked pin by pin
against the service information, the bench supply's current limit, that the vehicle's own OBD port is empty and every
Bluetooth adapter off, that the ECM is out of any vehicle, and the part number on its label (a multimeter's reading and
the current draw too, if I have them). Nothing is assumed: anything but "yes" ends it, and the questions are asked only
at a terminal (answers piped in from a file or a script are refused).

The adapter must be named with `--adapter` (ICARUS_ADAPTER and the remembered adapter are not used for it) and be a
cable on USB: Bluetooth, Wi-Fi, a pty and a link to a Bluetooth `rfcomm` port are refused before anything is opened.
Protocol 6 (CAN, 11-bit, 500 kbit/s) is tried with `ATTP6`, not set with `ATSP6`: the ELM327 data sheet says `ATSP6`
writes the adapter's stored protocol at once, and `ATTP6` does not, but an adapter whose memory function is on (`AT M1`,
or its pin 5 high at power-up) stores a tried protocol that proves valid as its new default all the same. The adapter
must say it is on protocol 6, or the check stops there. Then the supply is read ten times over ten seconds and must stay inside
12.5-14.5 V and spread less than 0.2 V (Icarus's defaults, from no source: `--volts` and `--spread` set mine); a meter
reading I typed is shown beside it. It is the bench supply, not a battery's charge. None of a vehicle's other modules
may answer (7B0, 780, 7C0, 7C4): one that does ends it with "this is a vehicle, not a bench" and nothing more sent.
Toyota's gateway (750) is not asked: it answers only a request carrying a module's address byte, which the check never
sends. A Sub CPU (7E9) is recorded.

What it shows: every calibration ID and CVN the Main and Sub CPU give, the PIDs and info types each offers, the VIN masked, the identity values, engine and
road speed (both must be 0), the module's own supply (PID 42) beside the adapter's reading, the codes and monitors
(recorded, never cleared), and this computer's charger and battery, for information. Every request goes through an
allow-list of reads of its own and a floor that refuses anything that would change a module, whatever the Read-Only
switch says and whatever VIN the ECM gives; the run is read-only as with `--read-only` too.

A bench ECM gives its donor's VIN, and nothing it answers belongs in the garage under that VIN. So the baseline is kept
under the label I give it (letters, digits, spaces, `-`, `_` and `.`, up to 64, no `/` or `..`, not starting or
ending with a dot, never a VIN, and not one that differs from a label already there only by case):
`~/Documents/Icarus/Bench/<label>/baseline-<UTC>.toml`, never over an earlier one, with the SHA-256 of its own content
at its top, so `icarus bench list` says when a file is no longer as it was written. The action log gets one
"bench-baseline" line (reads only, not a bench write; no VIN). `icarus bench compare A B` (each a label, for its
newest baseline, or a file: a path with a `/` in it or a name ending in `.toml`) flags a calibration ID or CVN that changed as "reprogrammed", lists the codes added and removed,
and says how far the supply drifted and the current draw I typed in each time. No bench tool is offered through
`icarus mcp`.

`--bench LABEL` on any `icarus obd` command makes it a bench session: read-only as with `--read-only`, and nothing is
kept under the VIN (no vehicle folder, record, code or health history, module-data state, Read-Only entry, nothing
sent to NHTSA). What `obd info`, `codes`, `scan` and `module` (with `--discover` too) print goes into the label's folder
as `<command>-<UTC>.txt`; other `obd` commands' printed output is not kept there. Logs and a report saved without
`--out` go there too. Every VIN a bench session prints or keeps is masked (its last six characters as `*`), and `obd
codes` offers to name a vehicle in the garage only for a VIN that can name one, never a bench ECM's donor VIN.

Through a CAN interface Icarus speaks ISO 15765-2 (ISO-TP) itself over raw frames, with no ELM327 in between and no kernel
`can-isotp` module: OBD-II's broadcast on `7DF` (or `18DB33F1`; it tries 11-bit CAN, then 29-bit), each module at its own
IDs, long answers and requests put together and split with flow control both ways, "response pending" waited out, a
message that stops halfway reported, never kept short. The `obd` commands work the same (`icarus obd info --adapter can0`);
the interface cannot measure the battery, and its bit rate is whatever `ip link` set: Icarus asks the kernel for it (over
rtnetlink) and names it beside the interface, and at 250 kbit/s the protocol is ISO 15765-4's 250 kbit/s one. As on every link, a request that
would change a vehicle switched to Read-Only is refused before any frame is sent.

The window connects through a CAN interface too (ICA-67), opened the same way as on the command line. The adapter list
shows each CAN interface Linux has (`/sys/class/net`, link type 280), marked "opened only when picked": the window never
opens one by itself, not at start and not as the remembered adapter, and does not keep one for next time. The Vehicle
page shows no battery voltage for it. With no battery reading, a parked vehicle is parked on the silence alone: the
window never takes a missing reading for the engine off or for a charger.

An interface set to another bit rate than the vehicle's must not go on sending: each frame it sends is an error on the
bus, and the modules that see it can set lost-communication codes (U0100 and the like). So Icarus gets off such a bus
fast. It asks the socket for the bus's error frames, and when a request brings one (nothing acknowledged the frame, a
protocol error, the controller reaching the warning level, error-passive or bus-off) that connection is over: the
connect ends without its second try, a message being sent ends between two frames, and every further request on it is
refused. A frame nobody acknowledged is first of all the ignition off or the plug not seated, and the message says so
("the ignition is off, the plug is not seated, or the bit rate is wrong"); anything else points at the rate, to be
checked with `ip -details link show can0`.

Before the first frame of a connection it also asks the kernel (the rtnetlink answer the bit rate comes from) for the
interface's state and error counters. Bus-off and a down interface are refused with nothing sent. The warning level
and error-passive are refused too ("can0 is error-passive, transmit errors 136, receive errors 3 before Icarus sent
anything"), with one exception: counters that show only what an unacknowledged frame leaves (no receive errors, at
most 128 transmit errors, which is where the CAN standard stops counting a frame nobody acknowledges). Then the one
first request goes, since only a frame that gets through brings the counter down again. So after the key was off, a
new connection (a recording tries by itself) asks once each time and goes on when a module answers, while an interface
at the wrong rate, left with receive errors or a transmit counter past 128, stays refused until I set it right
(`sudo ip link set can0 down`, then up at the right rate). The controller coming back down afterwards (error-passive,
the warning level, error-active) stops nothing. How often the interface itself repeats a frame nobody acknowledged is
its own (`ip link`'s one-shot setting), not Icarus's. This protects SocketCAN only (an ELM327 or OBDLink finds the
rate itself), and is tested on the simulated bus and on made-up kernel answers: I own no CAN interface yet.

Pair a Bluetooth adapter once with `bluetoothctl` (`scan on`, `pair`, `trust`); Icarus
connects to it directly, no `rfcomm bind` needed.

### ECM swap and recovery (read-only)

```sh
icarus ecu swap before truck-ecm --adapter A --part 89661-04K50 --backup truck-ecm --replacement-part 89661-04K51 --replacement-bench spare-ecm-1
icarus ecu swap after truck-ecm --adapter A      # VIN differs? B2799? Toyota's remaining steps, listed
icarus ecu recover --adapter /dev/serial/by-id/usb-... --where bench --swap truck-ecm   # names the next rung
```

A checklist around an engine computer swap and the recovery ladder's advisor ([docs/RECOVERY.md](docs/RECOVERY.md)).
Both read only; neither performs any of Toyota's steps (VIN write, ECU communication ID registration, clearing B2799) or any
rung. Records stay in `~/Documents/Icarus/Swaps`, outside any repository.

### Tasks (Tuning level)

The window's Tasks page lists common jobs in plain words: Check my speedometer, Fuel trims by airflow, Before and after an
outside tool's flash and Read my ECU's identity work now (none writes). Rev limiter, speed limiter, speedometer, fuel-trim and
compare wizards appear only when a recipe whose SHA-256 I verified (and its definition's) matches the ECU, and stay inside
caps (rev limit at the factory redline, speed limiter under the tires' rating, speedometer within about 2% of the tires'
correction, trims at most 5% a pass). Back up my ECU and Write my tune stay grayed with what is missing. No task or recipe
touches emissions equipment, a diagnostic switch or a monitor enable: the code refuses, whatever a recipe says.

### Around an outside tool's flash (read-only)

```sh
icarus preflight --external truck --adapter A                    # before: battery and CALID/CVN measured, the rest to confirm
icarus preflight --external --after truck --adapter A --speed-error -0.2 --limiter 88 [--tires-changed]
```

For a flash made with another program (VF Tuner's WiFlash from Windows, or a dealer's reflash) after Icarus disconnects.
Before: the vehicle battery's level and steadiness over a sampled window with the flash-rated supply on, against Toyota's
window (13.5 V held, never below 11.8 V or above 16.0 V, T-SB-0134-16), and the calibration ID and CVN, each pass or FAIL
(a reading that cannot be taken fails). What belongs to the flashing laptop and its link (battery and AC, sleep, WiFlash on
USB and not Wi-Fi, internet, administrator, MX+ unpaired, CAN devices and the remote-start module off, lights and HVAC,
bare metal) is listed as confirm, never measured. After: what changed in the calibration ID and CVN, and the change in speed
error and limiter (figures I type in, the error within 50 percent either way and the limiter 0 to 250 mph; their own tools are not built). The before keeps the VIN masked; an after under a label whose before was read from another vehicle is refused, and `--tires-changed` resets nothing unless both are known to be one vehicle. The battery window is stamped by the real clock, so a slow reading lengthens it. How far the average may sit from 13.5 V (0.5 V either way) is Icarus's own figure, not Toyota's. `--tires-changed` makes the saved tire factor 1.0,
since the ECU's speed and odometer then read true. It never permits anything and sends nothing that changes a vehicle.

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

## Design and limits

What Icarus is built to do, the rules every write follows, and its known limitations: [docs/DESIGN.md](docs/DESIGN.md).

## What Icarus will not do

Emissions equipment is not hidden from the editor, but it is not made easy either: a table classified as emissions
equipment or monitoring (by its name, description or category, held by bytes per image) shows a warning before an edit to
it is saved, and the change is logged (from the window and from `icarus set` and `icarus version`, which also print the
Review). What a definition classified for an image is kept in the config folder (`emissions-held.txt`, capped), so a
re-exported or renamed definition opened later does not take the class away. No delete recipes, presets or one-click
features, ever; Tasks, recipes and presets will not touch those tables: `refuse` in `crates/icarus-core/src/tasks.rs` turns away any element
named, described or classed as emissions equipment or monitoring, a diagnostic switch or monitor enable, or the stored odometer.

- Ship one-click emissions "delete" features. Thresholds and calibration values (what sets what off) are ordinary maps, and
  emissions readings (oxygen sensors, lambda, fuel trims, catalyst temperature, monitors) are part of the live data.
- Bypass immobilizers or change odometer readings.
- Flash or recode a module without a verified full backup first (the writes so far: actuator tests, clearing codes and
  module settings, each with the value before kept and a way back).

## Version

`VERSION` is Icarus's own version (1.1.0 since 2026-12-16; 1.0.0, its first numbered release, came on 2026-11-11); its package is `icarus-git` `VERSION-<build number>`. How the numbers work and how to make a release: [Labyrinth_OS docs/VERSIONING.md](https://github.com/Artifex-Technologies/Labyrinth_OS/blob/main/docs/VERSIONING.md).

## Artifex Ecosystem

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

## Notices

The reference projects I looked at are GPL or proprietary: Icarus takes ideas and
file formats from them, never code. The projects I share are references in the same way, whatever their license: nothing is
copied from them, and [docs/REFERENCES.md](docs/REFERENCES.md) credits what Icarus learned from each. The one exception I
chose is OBDex's public-domain (CC0) trouble-code texts, which Icarus bundles.
