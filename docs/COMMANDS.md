# Every command

All commands with examples, adapters, recording drives, captures, and the bench. Back to the [README](../README.md).

## What it does today

Everything below only reads, except the actuator tests, which drive a part for as long as you hold the button, and module
settings (both in [Tests, services and settings](TESTS.md#actuator-tests-bidirectional-controls)).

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
edits refused while a check is open say (under [Editing maps and checksums](MAPS.md#editing-maps-and-checksums)). From an A2L it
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
| `replay:FILE` | no vehicle: a capture played back, a real vehicle's recorded answers (see [Playing a capture back](#playing-a-capture-back)) |
| `sim:replay=FILE` | the simulated vehicle answering its live values from a drive recording |
| `sim:bench[:OPTION,...]` | a spare engine computer on a bench harness, simulated (see [A simulated bench ECM](#a-simulated-bench-ecm)) |
| `sim:j1979-2` | the simulated vehicle on OBD over UDS (SAE J1979-2): no answer to `01 00`, `22 F400` instead (see [Trouble codes](CODES.md#trouble-codes)) |
| `sim:subaru` | the simulated vehicle as a turbo Subaru whose engine computer answers SSM, for `icarus obd ssm` |
| `sim:bmw` | the simulated vehicle as a BMW: its modules answer on 6F1 by their own address (12 the engine) |
| `sim:battery=11.4[/10.8]` | the simulated vehicle with its engine off and the battery at that voltage, or falling to the second (see [A low battery](#a-low-battery)) |
| `sim:diesel` | the simulated vehicle as a diesel with EGR: PIDs 2C, 2D, 69, 6B, Mode 06 MID 31 and P0401/P0404 (see [EGR diagnosis](CODES.md#egr-diagnosis-ica-96)) |
| `doip:HOST[:PORT][#TARGET]` | a vehicle over Ethernet (DoIP, ISO 13400-2: newer VW and Audi, Volvo), read-only (see [Vehicles over Ethernet](#vehicles-over-ethernet-doip)) |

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
  ([docs/CAPTURES.md](CAPTURES.md)). It is the file I name and no other: nothing looks for one, there is no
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
| `memory=1536` | its flash can be read by address, 1536 KiB of made-up bytes on each CPU, in the extended session (see [Keeping a whole-ECU backup](#keeping-a-whole-ecu-backup)) |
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

A checklist around an engine computer swap and the recovery ladder's advisor ([docs/RECOVERY.md](RECOVERY.md)).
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

## Where the files are

These pages name the Linux folders. On Windows the same files are in the folders Windows has for them, and `icarus doctor`
shows them on either system:

| What | Linux | Windows |
|---|---|---|
| Settings and my own vehicle files | `~/.config/icarus` | `%APPDATA%\icarus` |
| The action log and other records | `~/.local/state/icarus` | `%LOCALAPPDATA%\icarus` |
| Downloaded definitions | `~/.local/share/icarus` | `%LOCALAPPDATA%\icarus` |
| Garage, recordings, reports, backups | `~/Documents/Icarus` | `%USERPROFILE%\Documents\Icarus` |

On Windows the last one stays on the computer itself, even where OneDrive shows its own Documents folder, so a vehicle's
backups are not uploaded by themselves.
