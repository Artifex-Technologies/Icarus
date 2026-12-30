# Each module's own values

Values beyond standard OBD-II: where their definitions come from, and learning them from a capture. Back to the [README](../README.md).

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
to name a value afterwards: [docs/CAPTURES.md](CAPTURES.md).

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
