# Trouble codes and health

Reading, understanding and clearing codes, the health check, exhaust gas recirculation, recalls, and what each vehicle answered. Back to the [README](../README.md).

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

`icarus obd egr --stand` (no adapter) prints, and [docs/EGR-STAND.md](EGR-STAND.md) holds, a checklist for running a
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

## Head units

`icarus headunit "17TDT0NA-EA00"` says which head unit a model ID, software version, part number or update file's name tells
of: who made it, how its maker updates it, whether owners have a tool of their own for it and what that tool or the maker
warns of, each with its source. `icarus headunit --vehicle "2017 Toyota Tacoma"` gives the units the maker lists for a vehicle,
which may have another one; `icarus headunit` alone lists all it knows and where each says what it is. It knows Toyota's Entune
of 2016 to 2019 and Entune 3.0, Hyundai's, Kia's and Genesis's Gen5W and ccNC, and BMW's NBT Evo and Entry Evo; it says so when
it does not know one. When a module read on the vehicle gives such a number, the Modules page and `icarus obd module` name the
unit beside it, from the identity read made anyway. Icarus never opens, changes or updates a head unit. Tried on typed IDs and
the simulated BMW only.

`icarus headunit file FILE.kwi --unit 17TDT0NA-EA12` looks at a Toyota Entune 3.0 update file before it goes near the car:
the Model ID it is for, its version, notes and parts, whether its contents look encrypted, and whether it is for that unit (one
owner was offered another model's file). A file cut short or damaged is refused. It is only looked at: nothing is decrypted,
unpacked, changed or run. Tried on made-up files only; the other makers' files and Toyota's older ones (15T...) are not read.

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
