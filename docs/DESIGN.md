# Icarus: what it is built to do, and the rules it follows

Factory ECUs first, open ECUs second (for open ECUs, LibreTune is the tool, not something rebuilt here). Every step reads
before it writes, and nothing writes to a module until reading, checking and restoring are proven on a bench.

## Scope: an all-in-one vehicle tool

One tool for everything a vehicle's electronics need, in place of a code reader, a dealer tool (Techstream, FORScan), a
bidirectional shop scanner, a tuning suite and a bus analyser: on Linux, for many makes, without per-vehicle licences.

| Area | What Icarus has |
| --- | --- |
| Codes | every module (UDS, KWP2000), meanings, where to start, parts and look-up links, freeze frame, a UDS module's own snapshot records beside its codes (ICA-176), readiness (since the clear and this drive cycle, PID 41), the OBD standard the vehicle meets (PID 1C) and the monitors' in-use counters (09 08 / 0B; ICA-173), a "codes recently cleared?" verdict (ICA-174), a misfire summary (ICA-175), reports, clearing (report first), Mode 06 test results (CAN); a health check (`obd health`, the Vehicle page's card; ICA-214): failed codes, monitors, misfire counts and total fuel trims per bank (warm, closed loop; a cruise only when steady) with the signed gap between banks, each beside the vehicle's own earlier checks (`Logs/health-history.jsonl`, one JSON line a check; none for a blank VIN or one that names no vehicle), drift said in words (5 points or more), reads only |
| Live data | 94 standard values with graphs; recording a drive from the window or with no window (`icarus record`, and `--auto` with its user service `icarus-record`: starts when the engine runs, ends once it has been off a while; ICA-208), one recorder for both (`icarus_obd::drive`): every value the vehicle offers (the fast ones every sweep, the rest in turn) and each module's own values from the vehicle's module-data set through module data's gates and pacer, their raw answers kept so `icarus record redecode` reads old drives with a better set (ICA-44), the watched ones (a named watch list kept in `recording.toml`: everyday, hills and snow built in, mine beside them, one marked for every recording; `--watch-list NAME`, `--watch NAME`; matched as whole words, an entry the set does not have named at the start, one request a module and name) every sweep, a list's slower entries (`slow:`, such as everyday's misfire count) one every 2 s or so in turn among them, in the place of the request in turn, two requests a sweep within a 150 ms budget, never waiting on a busy module (one that answers busy is left alone a while), the rest in turn (one every other row while watching), the rows a second said after 10 s (ICA-218); a part file per ignition cycle; laptop kept awake; the adapter held alone; goes on through adapter glitches, opening the adapter again (ICA-112); a tone and a notice when it starts, stalls, resumes and stops (ICA-209); the Logs page (fuel trims by driving condition, charts on one time line, following a recording as it is written; Compare, two drives or more side by side at matching conditions, as `icarus logs compare`, each drive with the fuel it ran on, or pooled by estimated blend with `--by-fuel`, ICA-211); what an A/B question still needs (`icarus logs experiment NAME A B`: seconds each side has in each engine speed and load group, what driving is missing in words, done when every group both sides reached has the minimum; kept in the vehicle's `experiments.toml`, ICA-212); `drive_logs` for assistants; each recording tied to the calibration that ran it (ICA-113: the calibration IDs and CVNs read once at connect in a `# calibration:` line of every part, never the VIN, and kept with when each set was first and last seen in the vehicle's `calibrations.toml`; a read that came back in part is the set last seen, said as not read, never a new calibration; the Logs page lists drives under their calibration, `icarus logs compare --by-calibration` pools them, the first to run measured against); each full-throttle stretch (the pedal or the throttle plate) with commanded lambda beside each bank's measured lambda, one leaner than commanded in three rows in a row flagged, a limiter's fuel cut and the rows around it left out (`icarus logs wot`, the Logs page; ICA-114); derived values (ICA-119: manifold vacuum in inHg, AFR as lambda x 14.7, each bank's total fuel trim, live and in logs, and the gear in use: the transmission's own value where a recording holds it, else by ratio from engine speed, corrected road speed and the ratios entered for the vehicle in its `gearing.toml`, never guessed, named only where the ratio holds) |
| Bidirectional | actuator tests, fenced (hold-to-run, conditions, airbag ban, key modules fenced by address) |
| Configuration | tires/gears calculator, speedometer check (at a steady speed, `gps speed`; the reported speed against GPS over a whole recorded drive, `logs speedo`, ICA-116), battery and charging check, a cranking test (ICA-182, `crank.rs`: only voltage reads while I start the engine, as fast as the adapter answers; the lowest reading and the drop judged by the battery maker's figure, else rules of thumb, a dip too shallow to have been seen said as "not caught", the sample rate said; kept in the vehicle's `cranking.toml` under the per-vehicle rules) |
| Maintenance | each vehicle's maintenance log in its folder (`maintenance.toml`, plain and hand-editable: services by kind with date, odometer and note; intervals per kind in miles and/or months), what is due by miles or months, `icarus garage service` and the Garage page's Maintenance card (ICA-185); the odometer typed in, a vehicle's reading (A6, the module-data set's odometer, a recording's) only offered to confirm, never changed; before and after a service (`garage service compare`, the card's Before and after): the last drives before it pooled against the first after (each row counted once, each drive once: copies and decoded-again files taken once), by when each part began (the recorder's `# began:` line in every part), by ICA-210's comparison under the service's name, a side under the minimum rows said plainly, misfire counts when recorded, over the drives that carry them; another vehicle's drives left out by the recording's `# vehicle:` line (its garage folder's name, never the VIN); worked out beside the window, which never waits on the files (ICA-215) |
| Tuning | map viewer, tune diff (XDF) |
| Vehicle info | VIN decoder, make profiles, named vehicles, vehicle folders, NHTSA model/engine (asks first) and recalls; a fuel log per vehicle (`icarus fuel add/list`, the Garage page's Fuel log card; `fuel.toml` in its folder, ICA-211): each fill-up taken to fill the tank, the blend in it estimated by volume from what was left and the gallons added (the tank's size set once, a 2016-2023 Tacoma's 21.1 without it), the leftover from before the first fill-up said, not guessed (or stated on it, `--before "91 E0"`); a fill-up added to the file as it is on disk, the folder locked; a recording names the tank it ran on and its estimated blend in a `# fuel:` line at the start of each part file, and reading it works the tank out again from the log by its `# vehicle:` and `# began:` lines (a fill-up with a date only: no tank for that day's drives, said) |
| Bus | monitor (OBDLink monitor mode, Linux SocketCAN, an SLCAN adapter listen-only; the window's Bus page takes all three, ICA-67): ID table with changing bytes, diagnostics in words, tests learned from another tool; a USB adapter's serial link sped up for the watch and put back after (STBR/ATBRD, ICA-213; tested on the simulated adapter only) |
| Hardware | ELM327/STN over USB, Bluetooth, Wi-Fi; a Linux CAN interface (SocketCAN), off the bus at once when it reports errors or the kernel says the interface is already in trouble (a wrong bit rate), and back on by itself after the key was off (ICA-107, rule 14 below), in the command line, the window and `icarus mcp` alike, all opened by one piece of code (`connect.rs`, ICA-67; tested on the simulated bus only); an adapter's logging rate measured (`obd bench`, ICA-118) |
| Setup | `icarus doctor` and the window's Check my setup (ICA-216): adapters and who may open them, the serial ports' group, the udev rule, Bluetooth and a paired OBD adapter, rfcomm, who holds an adapter, notices and tones, the installed version, units, the Read-Only list's vehicles by name, where the files are; with `--adapter`, the adapter's ID, chip, device line and serial speed. Each with a verdict and what to do; it changes nothing |
| Vehicles | 12 makes + generic, addresses from public sources |
| A friend's vehicle | guest mode (`--guest`, the window's Guest switch; ICA-172): nothing of the vehicle written (no folder, history, record, recording or log; a report shown, or saved where I say), the session read-only, the VIN sent to nobody, fixed lines in the action log with no VIN; it is one process's and the whole session's, not one vehicle's (rule 13 below) |

## The foundation (2026-11-07)

- `icarus-core`: ROM images (original and edited kept side by side, byte diff), definitions (maps, curves, values, switches),
  formulas both ways (stored number to real unit and back, nearest storable value, definition limits), the TunerPro `.xdf`
  reader. Checked on a real definition: 3,683 of 3,703 elements of a Siemens MS43 XDF load in 0.3 s, and `diff` of a stock
  and a modified image named the one changed curve (fan stages, 80-105 °C to 65-100 °C).
- `icarus-obd`: USB serial, Bluetooth RFCOMM (OBDLink MX+), TCP and a simulated vehicle; the ELM327 language with headers and
  ISO-TP reassembly; SAE J1979 services 01 (48 live values, each explained), 03/07/0A (codes), 09 (VIN, calibration IDs,
  CVNs, module names), readiness monitors and fuel system status.
- `icarus`: `def`, `show`, `diff`, `obd info|codes|pids|live` (CSV logging).

## Dealer-tool features (FORScan, Techstream)

| Feature | Icarus |
| --- | --- |
| Find every module, read its identity and trouble codes (UDS and KWP2000) | done (`obd scan`, `obd module`), read-only, tested on the simulated vehicle; since 2026-11-27 the sweep finds a module wherever it answers from (not only at its request ID + 8; through an ELM327 or OBDLink at least what asking at the guess alone found), never sends on an ID it heard sending an answer of any kind, and `obd asbuilt` sweeps no chassis or driver-assist module (by its kind, its name or abbreviation, or the vehicle profile's name for its address) beyond what its module-data file lists; since 2026-11-28 (ICA-207) a UDS code whose status has none of the failure bits (only "not tested") is counted, not listed: a module answering `19 02 FF` with every code it can set shows "no trouble codes (N it can set, none failed)" (one that supports no failure bit at all has every code shown); since 2026-12-01 (ICA-178) the modules' VINs are checked by majority (`vincheck`): each module's 09 02 answer (`j1979::vins`) and stored VIN (22 F190, from the identity read the scan already makes; nothing more is sent to any module) count one vote a physical module (the built-in profile's `same_as` and the same part and software numbers join one computer's addresses; a module giving two VINs has no vote; a tie is no majority), since 09 02 is itself the engine computer's stored VIN and a used one not yet given this vehicle's VIN answers with its donor's; a module keeping another VIN than more than half of them is flagged as possibly from another vehicle in `obd scan` (each module printed as found, every stored VIN masked, the check at the end and after Ctrl+C or a lost adapter), `obd module`, a report and the Modules page (the report's Vehicle table and the Vehicle page give the majority's VIN, the 09 02 answer masked, where they differ), two that disagree (or no majority) are said with nobody accused, a VIN that cannot name a vehicle (blank, all zeros or F's, masked, not 17 letters and digits once spaces are dropped and the last 17 kept: `garage::storable`) is no vote, and a stored VIN other than the vehicle's is shown masked (`vin::masked`), never in full |
| Each module's own live data (Toyota: KWP2000 `21` local identifiers and UDS `22`; e.g. transmission fluid temperature) | build 1 done 2026-11-14, tested on the simulated vehicle: the definition format (`icarus-core` `moddata`: TOML sets, one formula for every source, three bit orders), the OBDb importer (`icarus import obdb`, the user's downloaded file, attribution shown), reading (`icarus obd data`: 21/22 only, gates at load and at send, paced, per-vehicle state), ISO-TP checks (lost, repeated or missing frames are errors). Build 2 done 2026-11-21: the window's Module data card and `icarus mcp`'s `module_data` (`icarus_obd::vehicledata`: the set chosen as `obd data` chooses it, each module read once, the state kept). Since 2026-12-01 (ICA-184) several files on one module in a set (its variants) are no longer reduced to the first: none gets a data request until one is picked (`moddata::Gates::variant_refused`; `Loaded::pick_with`): a file I choose now first, then one I chose before against the one file the identity matched (`over_identity`), then the one file whose `identity` fingerprint the module's identity read (`moddata::variant_identity`: the scan's 22 F187-F197 less the VIN) matches, then the file kept for the vehicle where the identity matched none or the kept one is among those it matched; otherwise I am asked, and a recording says which modules it leaves out. The identity is asked only of a module the gates would let data requests reach, other files of the set included (`whole_refusals`: a request ID another file calls an airbag or key module's, a second module), and a read that fails leaves that module to be asked about. A choice is kept in the vehicle's `module-data-variants.toml` beside its state (as `module-data-gateway.toml` is, so the main file stays as an older build reads it; written whole); a guest session, a stand-in (the simulated vehicle, a replayed capture) or an unread VIN keeps it for the connection only. Since 2026-12-02 (ICA-189, rules agreed 2026-11-27): requests marked `needs_session = "10 03"` (OBDb's `din`, mostly European modules) are read inside the extended session by `icarus obd data` on its first pass (`icarus_obd::sessionread`), only for a vehicle I switched on (`icarus garage session-reads VIN on`, kept by VIN in `~/.config/icarus/session-reads.toml`, a file of its own so no profile or state file gains a field an older build would refuse; off by default). Its own allow-list holds `10 03`, `10 01`, `3E 00` and the reads (`22`, `21`), never `10 02`; a request needing any other session is never sent. Before anything goes to the module: not a guest session, the VIN on the port switched on, `lock::writes_allowed` (the floor and the Read-Only switch); `lock::changes_vehicle` still counts `10 03` a change, so every link's Read-Only floor is unchanged. Tester present at once and every 2 s; the reads through module data's gates and pacer; `10 01` afterward and on any error or stop; a `10 03` refused skips that module's session reads with a note; a `10 01` that fails is said loudly (the module leaves the session by itself, its S3 timer); every session in the action log. The window, recordings and `icarus mcp` open no session. Review (2026-12-02): a module behind a gateway (`ext`) gets no session request at all until its addressing is checked on a vehicle; `10 03` and `10 01` count only with their own session echoed (`50 03`, `50 01`); a guard sends `10 01` if the reads are left any other way (a panic); `icarus obd data` with session reads on catches the first Ctrl+C (`actuator::catch_interrupt_once`) so the pacer stops and `10 01` goes before the program ends |
| Many makes, not one vehicle: a TOML profile per make (module addresses, quirks), picked by the VIN; user files add or correct | done: 12 makes + generic; addresses from public sources, each `checked = false` until seen on a vehicle |
| Code descriptions, where to start, parts usually involved, look-up and parts links, freeze frame, saved reports | done 2026-11-07 (standard codes in Icarus's words; maker codes per profile `[codes]`); since 2026-12-01 (ICA-177) a maker's code may have several meanings, each with the model years, models and engines it fits and its own source (`vehicles::CodeMeaning`, chosen by `vehicles::meaning_for` and `VehicleFit`: the VIN's year, the garage's model and engine), a limited one never taken for a vehicle not known to fit it; every profile entry may name its `source`, a learned one its session's file (`learning::name_session`), shown with its checked state in the window; a user's `MAKE.toml` never gets these fields from Icarus (an older build refuses the whole file, and with it the key modules it fences), so they go in `MAKE.more` beside it (`vehicles::More`), and `add_entry_in` refuses them for `MAKE.toml`; the model year is the VIN's with the garage's year settling its 30-year cycle (`vin::model_year`, `garage::model_year`, module data's year limits too), and a model fits as the start of the name after the make, the longest listed model winning |
| A module's own freeze frames (UDS snapshot records) | done 2026-11-29 (ICA-176), tested on the simulated vehicle: `19 03` lists the records, `19 04 <code> FF` reads each shown code's (eight codes a module at most); a record is split only by a length the vehicle's module-data set really has, which is a `22` definition's sample answer for that identifier; a definition without one (every imported set's) gives only the least bytes its values need, so that identifier's values are decoded and the rest of the answer stays raw unless it uses exactly what is left; from the first identifier no definition has, the rest stays raw as well, later records too, each time with the reason; beside the code in a report with `--scan` and on the Modules page. Reads only (`crates/icarus-obd/src/snapshot.rs`; service 19 was already on `uds.rs`'s read-only list), behind module data's gates: no request to an airbag or occupant module, a key module (the fence), or a module of unknown kind where it could be the airbag module (the make's profile names none, the make is not known, 29-bit CAN). Not offered through `icarus mcp`. KWP2000's freeze-frame service (12) waits until I have seen it in my own captures |
| What a module has: the codes it can set, its identification block, its local identifiers | done 2026-11-30 (ICA-125), tested on the simulated vehicle: `obd module ID --discover` (`19 0A`, `22 F180-F1FF`, and on a make that keeps them the `21` bit maps of local identifiers with a few neighbors) and the info types in `obd info` (`09 00`). Reads only, through an allow-list of their own, and only of a module that is known (the make's profile names it, or the vehicle's module-data set gives it a kind) and outside the kinds kept to identity ("Discovery reads" below). Not offered through `icarus mcp` |
| Clear codes | done 2026-11-07: asks first, engine off, a report saved before; OBD-II 04, UDS/KWP 14 per module; logged. Since 2026-11-28 (ICA-200): where the vehicle's profile names no airbag module (or its make is not known), a module of unknown kind (one the sweep found, or the profile does not name) is not cleared, from the window or `obd clear --module`: it could be the airbag module |
| Actuator tests (run the fan, open the throttle, cycle the ABS pump, click a relay) | done 2026-11-07: the engine (actuator.rs: allow-list, airbag ban, conditions, 30 s cap, hold-to-run, control returned on every path, log), `[[test]]` profile entries, five on the simulated vehicle. |
| Learn module data from another tool: a phone's Bluetooth log of an app and its adapter (pcap, PacketLogger), or a bus log (`icarus bus watch --raw`, candump) | done 2026-11-19, tested on small files written for the tests (`icarus import btlog`/`buslog`, docs/CAPTURES.md): a timed transcript and a set of every identifier a module answered on a data read (21, 22; identity reads 1A, 22 F190 and 22 F18C listed, not imported), unnamed and unverified; only the OBD conversation kept, VINs masked (in requests and answers), module serial numbers always |
| Learn a test from another tool: watch the bus (adapter monitor mode, a Y-cable) while a shop tool runs it, decode its 2F/30 requests into a `[[test]]` entry | done 2026-11-07 (Bus page, icarus bus watch); one button adds it to the vehicle's file |
| Learning from another tool, as a step of its own | done 2026-11-08: the Learning page and `icarus learn`: marks name what is learned next; a write the module took becomes a `[[setting]]`, an output test the module took (`2F .. 03`, `30 .. 07`, ICA-221) a `[[test]]` and a routine the tool starts and the module takes (`31 01` answered `71 01`) an unchecked `[[service]]` entry (engine off, parked); settings, tests and (since ICA-220) routines are named and added to the vehicle's file there, a routine unchecked with the learner's conditions (engine off, parked, 30 s, the extended session, a cable) and refused on an airbag module, a key module or a module of unknown kind where the profile names no airbag module, and `icarus learn` lists each routine it learned; only the rest is noted, not learned (security access, a routine's stop and results, writes of the VIN or a serial number, writes too long for a setting, routine starts too long to learn, memory writes and programming, other kinds of output control, writes, output tests and routine starts the module refused or did not answer, ICA-219), each session saved in the vehicle's Logs; Sarina (optional) reads a session and suggests what each thing is (`labyrinth-ask-sarina`, read-only; `learning_sessions` in `icarus mcp`). Since 2026-11-27 (ICA-101): nothing is learned from an immobilizer, smart-key or certification module (fenced by the frame's ID; its messages are not even written into the session), and on any module a write, routine or output test sent after security access (`27`) is noted, never learned, until the module is back in its default session |
| Settings in the window | done 2026-11-08: the Settings page (value now, change with a yes, undo) |
| Customizations: a setting a module keeps (Toyota's customizations, FORScan's feature switches) | done 2026-11-08, tested on the simulated vehicle: settings.rs (`22`/`2E`, `21`/`3B` only; value before kept in the vehicle's Logs first, read back, put back if not taken, undo; wired, 12 V, parked, engine off; never airbag, immobilizer, key or odometer), `[[setting]]` profile entries, learned from the bus like tests (`icarus obd settings / setting / setting-undo`). Since 2026-11-27 (ICA-102): settings that share one identifier each have a `mask`; a change writes the value read just before with only its bits replaced, and the read-back, the put-back and undo touch only them, so one setting never undoes another; the learner gives a learned setting the bits the other tool changed (a first write that changed nothing takes the bits of the next one that does; one with no read before it stays a whole-value setting, since its bits are not known). Since 2026-11-28 (ICA-201): undo takes the setting's own last change, the log line with its name as well as its module, identifier and mask, so after a change of another setting on the same identifier (other bits, the same bits under another name, or both whole-value) it puts back only the one it names, and a setting never changed has none. Since 2026-12-02 (ICA-186): a setting may be a number (`number = { bytes, min, max, scale, unit }` in place of `values`, never both, never neither): unsigned, big-endian, inside its mask when it has one; typed with a unit (`45mph`, `72F`, converted back through `moddata::units`; a bare number only where the unit does not convert, as on the Maps page), the stored number nearest it written, refused before anything is sent outside min..max (compared as whole stored numbers, held to 2^53); an undo puts back the logged bytes exactly, in range or not; shown in its unit, in mph and °F where that is the custom; the same write path, checks, logs and refusals (odometer and immobilizer words, and for a number also "distance", "total", "trip" and a distance unit of 3 bytes or more or reaching 10,000; Read-Only, guest) as any setting. Taken only in the built-in profiles and a user's `MAKE.more` (`vehicles::More` takes `[[setting]]`): in a user's `MAKE.toml`, which an older build must still read, it is left out and said. Since the second review (2026-12-02): an undo goes ahead only while the module holds (on its bits) the value its change left, since a change log names no VIN and some are shared (a bench label's, the simulated vehicle's and replayed captures' folders, which VIN-less and masked vehicles use), and a log in that shared folder is never undone on a real link (`settings::shared_log_refused`, `garage::shared_logs`). A change made and read back whose `10 01` failed is its own result (`settings::CHANGED_BUT`, `done_but`; `change`'s signature kept for the window's worker): the window says "changed, but" with the warning, the command prints the change, the way back and the warning and ends in an error. A setting's `10 03`/`10 01` count only with their own session echoed. A number of 3 bytes or more in no unit or an unknown one, and a distance in more spellings (kilometres, ft, feet, yd, yards, scaled forms such as "0.1km"), are refused as possible odometers. `icarus obd setting` catches the first Ctrl+C around the change, so `10 01` goes before it ends. |

The smaller writes (clearing codes, actuator tests, settings, service routines) each have their own module and allow-list,
keep what was there first and have a way back; flashing and coding open only when the conditions below are built.

**The airbag list** (ICA-108, `actuator::is_airbag_at`): airbag modules by request and answer ID, 11- and 29-bit CAN (Nissan's 752/772 and Honda's 18DA53F1/18DAF153 added, each with its public source in the code; Honda's also in its
profile, Nissan's not: one Leaf-only source must not lift the unknown-kind caution for every Nissan and Infiniti, my
decision of 2026-11-28, so Nissan keeps it), VW's 715 answering from 77F as its profile has it, and K-line and DoIP addresses (none confirmed yet), checked by actuator tests, clearing, settings, service routines, module data and the as-built sweep. A 29-bit or K-line module whose kind is not known gets identity only on any make, since the list knows few such addresses. GM's and Stellantis' airbag addresses stay out until a public source confirms them; until then their modules of unknown kind get identity only. The same caution holds for every write (ICA-200): where
the vehicle's profile names no airbag module on 11-bit CAN (or the make is not known), an actuator test, a setting, a
service routine or a clear aimed at a module the profile does not name is refused: a profile's entry is left out when the
profiles load, a learned one is not added to the user's file, and at the moment of the write (the make picked by the VIN
read then) nothing is sent to the module.

**A bench connection's make** (ICA-222, `crates/icarus-obd/src/benchmake.rs`). A spare ECM with a blank VIN gives no
make, so the caution above would refuse every module write to it. A connection can be given its make (`--make NAME` on
the commands that write, Bench make in the window's connection row, sent with the Connect button only): a profile's own
id, never a guess, kept on the link (`Link::bench_make`) only when the VIN reads blank as it is named (none, only filler,
or not 17 characters), so it goes with the connection: a reconnect, an automatic connection, another vehicle start
without it, and the window empties its field on disconnect. A well-formed VIN refuses it, one that names another make
(the mismatch said) as much as one that names no profile (the caution stays). At each write the VIN is read again: blank,
or unreadable on that blank connection, takes the kept make; a VIN that names a make must agree; one that names no
profile is refused. Every confirmation shows the make (from the VIN, or "make chosen by me: toyota, VIN blank"), and the
action log keeps it. It picks only the profile the caution follows; the airbag list and the key modules' fence do not
depend on the make and hold whatever it says. Only the ELM327/STN link keeps one; on the others a bench ECU's module
writes stay refused. The Read-Only switch refuses a blank VIN (none, or filler such as 17 zeros) while any vehicle is
switched, since it cannot tell a bench ECU from that vehicle.

**The key modules' fence** (ICA-101, `crates/icarus-obd/src/fence.rs`). Immobilizer, smart-key and certification
modules, and since ICA-269 power-source control (what a start button switches the power on through) and the steering lock,
are fenced by address, whatever a definition calls itself: a profile's `[[module]]` or a module-data file's
`[module]` gives the kind (`kind = "immobilizer"`, `"smart-key"`, `"certification"`, `"power-source"`,
`"steering-lock"`; IDs are u32, so 29-bit modules fit).
Actuator tests, settings (reading them too), service routines and clearing codes refuse such a module before anything is
sent; an entry aimed at one is left out when the profiles load; module data and the as-built sweep give it identity only,
whichever file names it (a key module one set's file names gets no data request from another set's file on its address
either, and the sweep asks the whole fence, profiles and sets); the bus learner learns nothing from it and does not write
its messages into a session; `icarus mcp` does not ask it. On any module, a write the tool sent before a `27` unlock and
whose answer had not come is dropped at the unlock, so no answer after it teaches anything. No maker's addresses are built
in: my truck's go in from its own identity reads once I have confirmed them. Until then a module behind a gateway that
nothing names (no kind, only its address for a name, and no entry in the make's profile) gets no module data (ICA-269): a
Toyota keeps its smart key behind the same gateway as the doors and the tire pressures. The bus learner reads the address
byte in front of each frame there and asks the fence by it (ICA-274), so it learns the main body and keeps off the smart
key, and off any module there that nothing names; what it learns carries the byte (`ext`), and the write paths send it
with that byte (`fence::request_at`, ICA-275), only to a module the make's profile names at it (`vehicles::caution_words`). An import keeps such a module's
reads in its file, so giving the file a kind is all it takes to read them.

## What a code read says besides the codes (2026-11-29)

Four things read with the standard services and said in words, each a pure function over what was read, so the report,
`icarus obd info`, the window and `icarus mcp` say the same:

- **The standard and the monitors' counters** (ICA-173, `j1979.rs`): PID 1C's value named as SAE J1979 defines it
  (the values checked against Wikipedia's table of OBD-II PIDs, not against the standard's text), a value the table
  leaves reserved or lacks shown as its number; PID 41's monitors (this drive cycle) beside PID 01's (since the clear),
  through one decoder since the two share a layout; service 09 PID 08 (0B on a diesel), the in-use performance
  counters: for each monitor how often it ran to a result and how often its driving conditions were counted, never one
  "of" the other, since the two follow different rules. The pairs past the 20 counters the public table names are
  shown by their place, not named.
- **Codes recently cleared?** (ICA-174, `cleared.rs`): distance, warm-ups and engine time since the clear (PIDs 31, 30,
  4E). Any one under its threshold decides, since each counts only what happened since; the thresholds are my own
  (100 miles, 10 warm-ups, 3 hours). The verdict never states a clear as a fact, because a battery disconnect and
  another engine computer reset the same counters: it reads "counters recently reset: codes cleared, the battery
  disconnected, or the engine computer replaced". A stopped counter is "at least"; an engine time under ten hours is
  not rounded, so 2 h 50 min never reads as the 3 h it is under; the monitors not yet run and the check-engine light's
  own counters (21, 4D) nonzero with the light off are noted. A vehicle that gives none of the three says "cannot
  tell": nothing is inferred from the monitors alone.
- **Misfire summary** (ICA-175, `misfire.rs`): Mode 06's per-cylinder counts as the health check reads them
  (`health::mode06_misfires`, one reader for both), judged by the count and not by the limit; P0300-P0312 stored and
  pending; long-term trim by bank. Sure, likely or possible for each cylinder, the counts and their size said in each
  line, and counts of 1 or 2 never more than possible by themselves; "not enough to tell" without misfire tests in
  Mode 06, and "Mode 06 was not read" when it was not (the report keeps the reason). It names cylinders, not causes
  (ICA-46).
- **A module's snapshot records** (ICA-176, `snapshot.rs`): in the table above.

## Editing (files only)

Editing in a table (Maps page: click a cell or choose a rectangle of them, type, step, interpolate, smooth, copy and
paste; undo and redo, a map or all back to stock) and on the command line (`icarus set`, one cell or a block), saved as new files only (`icarus-core` edit.rs), checksums corrected from a per-definition description
that must match the stock image first (`checksum.rs`: sums, XOR, CRC-16/CCITT, CRC-32; `icarus checksums`).

**Stored axes and comparing** (ICA-146, ICA-141). A table's stored breakpoints are edited as cells are (Maps page: click one
at the table's edge; `icarus set ... --axis x|y --col N`), through `Definition::set_axis`: the other elements that read the
same bytes are named before the write (`axis_sharers`), the bytes are written once, the breakpoints must stay rising (an edit
that would make a neighbor of the breakpoint not rise is refused, as the cell stores it too; an axis already not rising, with
equal or descending breakpoints, is not locked: an edit that does not make it worse is made), and every gate of `set` applies (limits, ICA-199's refusals).
Comparing: the Maps page shows values, difference (new minus old, in the unit shown, so a temperature difference converts
as a difference) or percent (of the old value as the definition keeps it) against stock or the second image or version
(`mapunits::compare`), cells colored by the size of the change, maps that differ marked in the list, the stock drawn faintly
on the 2D and 3D pictures; `icarus diff --delta --percent` says the same for each changed cell, in the definition's units.
Matching maps across images with other layouts is left out.

**No edit of a value Icarus may show wrong** (ICA-199). A value shown wrong is itself a risk to the module the image goes
to: it is edited by what it shows. So `Definition::set`, `step` (the Maps page's - and +) and `set_flag`, in icarus-core
where every caller goes through them, refuse an edit resting on something its reader assumed and nobody has checked
(`def::Unchecked`), with the reason and the open check named:

- `LinkedFormula` (check ICA-54): an XDF formula that uses another value (`VAR` of type `link` or `address`), the
  element's own, a stored axis's, or that of the element a linked axis takes its breakpoints from. Seen in the model
  itself (`Data::vars`), so a definition built any way is covered.
- `ValueOrder`, `FixedAxis`, `ImageBase`, `ImageStart` (check ICA-55): what the A2L reader assumed, listed on each
  element it read, the most particular first (`Element::rests_on`, `a2l::assumptions`): `ROW_DIR`/`COLUMN_DIR` for a map
  of more than one row and column and a `FIX_AXIS` axis (a vendor guide's description), and where the image begins for
  every element: the lowest memory segment, or address 0 when the A2L gives none. So no A2L element is edited while
  ICA-55 is open.
- `RomTableOrder` (check ICA-147): an EcuFlash or RomRaider 3D table of more than one row and column, whose order of
  values (a row at a time, or a column at a time with `swapxy`) is read as public descriptions of the format give it.
  The check is mine to make with a real image and its definition in EcuFlash or RomRaider.

The edited bytes decide which elements count: every element whose own bytes (its values, its stored axes, a switch's
byte) include them, and the edited cell's own formula; any one of them resting on an open check refuses the edit. An
element that only uses the edited value in its formula adds no refusal: the edited value itself is shown right, and what
that element shows changes as with any linked value. `step` also refuses a step that changes nothing: past the end of
the cell's type, or through a formula that gives the same value whatever is stored (as `set` does). `Rom::write` is
icarus-core's own, so these three are the only way a value is written into an image; the operations on many cells and
the edit history below go through them, or put back bytes an edit through them wrote or found.

The mark that a check is done is `def::CHECKS_DONE` in icarus-core, a list of backlog rows, empty today: a check is lifted
by listing it there, which lifts every refusal naming it, the window's and the command line's together. The tests take a
check as done through `set_with_checks` and `step_with_checks` instead.

A version is applied as it was kept, byte for byte (`Version::apply`, `Rom::load_edits`), not through an edit, so the
refusals do not stop it; `Definition::unchecked_notes` names each element it changes that an edit would be refused for
now, with the open check, and the Maps page (when a version is shown, and when "Edit from it" takes it as the edits) and
`icarus version image ... --def DEF` say them.

**Many cells at once** (ICA-137, `crates/icarus-core/src/block.rs`). `Definition::edit_cells` does one operation to a
rectangle of a table's cells (`Block`, both corners included; a single value is a block of one): set, step, add,
multiply by a percentage (`Scale(110)` is a tenth more), interpolate, smooth, or values pasted. The new value of every
cell is worked out first from the values before the operation, then each cell is written through `Definition::set` (or
`step` for a step), so the definition's limits and ICA-199's refusals hold for every cell and each is stored as the
nearest value it can hold. `set` checks the limits twice: the value asked, and then the value the cell will hold once
rounded to its number (`Definition::inside_limits`, a bug found in ICA-142's review: rounding could store past a
limit). A number past one is moved one toward the inside (the next integer, or the next float of the cell's size) when
that is inside the limits, else refused. When any cell is refused, every cell written before it is put back from the bytes kept
first, and the reason names the cell by its axes: the whole operation is refused and nothing changes. What it returns,
the cells that changed with their values before and after, is one entry in the edit history.

**Only what a cell can hold** (`Definition::set`, so a single cell on the command line and in the window, and every cell
of a block). NaN and infinity are refused (typed as `nan` or `inf`, pasted, or the result of an operation). A
floating-point cell refuses a stored number that is not finite or, for 32 bits, one that rounds to infinity as a 32-bit
float (3.4028235e38, the largest as it is usually written, rounds to it and is stored). An integer cell's stored number
comes from the formula turned around and kept to the type's range; it is refused unless the value lies within half a
step of what that number shows, the step taken toward the value (to the stored number one more or one less, whichever
shows a value on the value's side), give or take only the arithmetic's own error (four times the double's epsilon of
the value: a 32-bit cell near its top refuses 4294967299, not stores 4294967295). So a value past the type's end is
refused, not held at the end (300 in a byte of half degrees: the nearest it holds is 127.5), and so is one past the turn
of a formula that turns ((X-10)^2 below 0) or where the step toward it gives no number (1000/X above 1000, X = 0 next).
Only the stored numbers next to the nearest are looked at: for a formula that turns, a value just past a turn is refused
even where a stored number on the formula's other side would show it. That is my choice: such formulas are rare in a
definition, and a refusal there says to look at the map rather than store a number far from the one shown. Before
this, `set` held such a value at the type's end and said so, and NaN or infinity typed for a floating-point cell was
stored as it was (7F C0 00 00 for NaN).

`step` (the - and + of the window, and every cell of a block stepped) refuses a step that changes nothing: past the
end of an integer cell's type, through a formula that shows the same value, and (since ICA-137) a step finer than a
floating-point cell holds at its size (1e8 in a 32-bit float moves by 8, so a step of 1 is refused, not stored as the
same number). A value that rounds to zero is shown as 0, never -0 (`fmt_num`).

- **Interpolate horizontally**: in each chosen row, the first and last chosen cells are kept and each cell between
  them becomes `first + (last - first) * w`, where `w` is how far along its column is: by the column axis's
  breakpoints (`(x - x_first) / (x_last - x_first)`) when the axis has numbers (stored, linked, or labels that are
  numbers) that rise or fall steadily across the chosen columns, else by position (`(c - c_first) / (c_last -
  c_first)`). It needs three cells in a row; fewer is refused (nothing between the ends).
- **Interpolate vertically**: the same down each chosen column, by the row axis.
- **Interpolate the plane**: the four corners of the rectangle are kept; every other cell is bilinear between them,
  `lerp(lerp(top-left, top-right, u), lerp(bottom-left, bottom-right, u), w)`, with `u` and `w` the column's and row's
  weights as above. The edges come out as straight lines between their corners. It needs two rows and two columns and
  a cell besides the corners.
- **Smooth**: each chosen cell becomes the weighted mean of itself and the eight cells around it, weights 1-2-1 each way
  (4 the cell, 2 each of the four beside it, 1 each corner: the 3 x 3 binomial kernel), using the values before the
  operation (no cell sees another's smoothed value). Cells outside the choice are read, never written. At the table's
  edge the cells that do not exist are left out and the rest share the weight (a corner of a map: 4-2-2-1 over 9; a
  curve: 1-2-1 along it). No cell is kept as it was: the ends of the choice are smoothed too.

**Map values in display units** (ICA-142, `crates/icarus-core/src/mapunits.rs`). The Maps page and `icarus show` and
`set` show a map's values in the units setting's units: the window's (`logs::us_first`), the command's
`ICARUS_UNITS` or the locale (`moddata::units::us_customary`). `mapunits::recognize` reads the definition's unit text
("C", "°C", "degC", "deg C", "km/h", "kph", and km, L/h, Nm); an angle ("°", "deg"), a percentage and every other unit
are left as they are. A pressure is converted only when its text says absolute or gauge ("kPa abs", "kPa(a)", "kPaA"
to psia; "kPa gauge", "kPa(g)", "kPaG" to psig; "bar" the same): a plain "kPa" or "bar" could be either, and 101 kPa
absolute shown as "14.6 psi" reads as boost. The conversion is `moddata::units::shown`, the table the Live data page
uses; its inverse is worked out from it, so no factor is written twice. `Shown::decimals` shows enough decimals that
the value shown, typed back, is the same stored number (km/h at 0 decimals is mph at 1).

A value typed is read into the definition's units once (`Shown::reading`). A bare number is in the unit shown in the
window (its cells show it). On the command line it is refused for a map in a unit converted here, whatever
`ICARUS_UNITS` or the locale says: `show` prints such a map in one unit or the other, so a bare number could mean
either, and a script's number must not change meaning with the machine it runs on. The refusal names both ways to
write it; a map in a unit not converted takes a bare number as before. A unit after the number converts, either one
of the pair; one in the definition's own unit is taken as it is, with no trip through the other unit (which could land
a hair past a limit). I chose snapping over comparing the limits with a tolerance, so `set` and its limits stay as they
are: a value typed past a limit is taken at it only when it shows as the limit shown (`fmt_num` of both at the shown
decimals), and `Reading::at_limit` makes the history line and the command say "taken as the limit, 119 °C". A cell's
value kept in full behind the window's untouched box is only brought back from a float's hair (`Shown::own_value`), so
Set on it never moves a stock value that is past a limit (119.02 against 119): it is refused, as with Metric. Every
edit is then made in the definition's units through `edit_cells`, `set` and `step` unchanged: the limits, ICA-199's
refusals and `CHECKS_DONE` hold, and `set` finds the nearest value the cell holds. An amount added is a difference (9
°F is 5 °C). A percentage has no unit. In the window, while a unit with an offset is shown converted (°C as °F), it is
refused (`Shown::check`), since 110 % of 70 °C is not 110 % of 158 °F; km/h shown as mph scales the same either way.
The command line reads no value in the unit shown, so it scales the values as the definition keeps them, whatever the
setting, and its line says so ("scale by 50 % of the definition's °C values"). A refusal says what was asked in both
units, gives its numbers in the definition's units (`def::said_num`, not a float's every digit), and the limits in the
unit shown. The history's cells, versions and the image stay in the definition's units and are converted only to be
shown; the history's line and the command give both ("158 °F (70 °C)"). Stored and linked axes in a known unit are
shown the same way. Copied text stays in the definition's units (raw is the safer choice: a file read back elsewhere,
or by an older build, means what it says), and its first field names that unit, so text in °F is refused at a paste;
for a map whose unit is converted, text with an empty first field is refused too, in the window and `set --from`
alike, whatever the setting ("name the unit: kph"). When the setting changes, the window fills the value box again from
the chosen cell, so a value typed in one unit is never stored as another. The Maps page's status line and edit summary
(ICA-138) count maps and bytes and give no values, so they have nothing to convert; the search finds a map by the unit
it is shown in too, while the last-log filter compares the definition's units with the recording's, both as kept.

**Copying and pasting as text.** `Definition::tsv` writes a table, or a block of it, as tab-separated text with its
axes: the first line the values' unit and then the column breakpoints, each line after it a row's breakpoint and then
its values. Every value is written in full, as the shortest text that reads back as exactly that number, not at the
decimals the map is shown with: a map of hundredths shown at one decimal, copied and pasted back, changes no byte.
Every numeric breakpoint is written as the shortest decimal that is the same breakpoint (below): 0.3 for a stored
0.30000000000000004. `Definition::from_tsv` reads that back.
The first field, the unit, must be the map's, or empty for a map whose unit is not converted (ICA-142:
`mapunits::converted`; for one that is, an empty one is refused whatever the setting, "name the unit: kph"). The
column and row breakpoints must be the table's, all of them or a run of them in order, and found in one place only: an
axis that repeats a breakpoint (4000, 4000, 4000, or an unwritten axis of zeros) holds a shorter run in several places,
and that is refused, naming them, rather than pasted at the first. Breakpoints that are numbers are compared as numbers
within a millionth of a millionth of their size, what a number loses written to fifteen digits (a spreadsheet's) and
read back: 2000.0 is 2000, 0.300000000000000 is a stored 0.30000000000000004, and 0.3 is not a stored third. Labels that
are not numbers are compared as written. The block they name is where the values go, as one paste through
`edit_cells`; a pasted value exactly equal to what the cell holds is not written (so a copy pasted back writes nothing),
and every other value is, even one that the map shows the same (11 over a stored 10.75 shown at no decimals is 11). The
window and the command say how many cells changed and how many already held the value pasted. Breakpoints that do not match are
refused, naming both lists (the first eight of a long one), and so are a row with too few or too many values and a
value that is not a number a cell can hold (NaN, infinity), each with its line in the text.

**The edit history** (`crates/icarus-core/src/history.rs`). Each edit of an open image is one entry: its time, the
element, what was done, the element's cells it changed with their values before and after, and the bytes before and
after. `History::record` makes the edit (through `set`, `step`, `set_flag` or `edit_cells`, with their refusals) and
keeps it; one that fails leaves the image as it was and nothing kept, and one that changes no byte is not kept either.
Undo puts the last entry's bytes back as they were before it, redo as they were after; a new edit ends what could be
redone. One entry is taken back alone, the later ones kept, only when no later entry changed any of its bytes; otherwise
it is refused, naming the later edit (undo back to it instead). Taking one back is itself an entry, so it is undone in
turn. Every one of these first checks that the image holds the bytes the entry kept, and refuses when something else
changed them since, so it never writes over what it did not see. Putting back bytes an entry wrote or found is not an
edit of a value, so it is not refused while a check is open. For an entry of an edit through `set`, `step`, `set_flag`
or `edit_cells`, its element was editable when the entry was made (`CHECKS_DONE` is fixed in the build). An entry of no
one element is not of that kind: "Edit from it" puts a version's bytes in as they were kept, and "Undo all" every byte
back as it was read, either of which may change an element that an edit would be refused for now. Undoing, redoing or
taking back any entry is therefore applied as a version is, byte for byte, and the Maps page says, after what it did,
each element the entry's bytes touch that an edit would be refused for now, with the open check
(`Definition::unchecked_notes`, as showing a version does).

The history is kept in memory, for the session the image is open, and starts empty each time an image is opened; it is
never written to a file. What is worth keeping is kept as a version or a saved image, both beside the image, outside the
repository. A history file beside the image would be one more file of a real vehicle's values to keep out of a
repository; in memory there is none.

On the Maps page every edit goes through the history: a cell or a rectangle of them (`edit_cells`), a switch, a paste,
"Undo this map" and "Undo all" (each puts bytes back as they were read, as one entry, so Ctrl+Z brings the edits back),
and "Edit from it" (a version's bytes taken as the edits). The page lists the entries with their time, and each has a
"Revert #n" button that takes it back alone. Opening an image starts a new history. The Module settings page's undo is
its own and does not use it.

**The Maps page's keys** (`edit::map_keys`), read only while no text box has the keyboard (typing in the value box is
typing): + or = and - step every chosen cell one stored step, and * sets every chosen cell to the value in the box (the
first cell's, unless another was typed), each read as the character typed (egui's text event), so Shift and the
keyboard's layout do not change them (a US + is Shift with =, a German * is Shift with +); Page Up and Page Down step
ten (`BIG_STEP`), a key of their own rather than Shift with a character; H and V interpolate along the rows and columns chosen, Ctrl+I the plane; Ctrl+C copies the chosen cells with
their axes as tab-separated text and Ctrl+V pastes such text where its axes say (the window turns these two into copy
and paste events, the clipboard's text with the paste); Ctrl+Z undoes and Ctrl+Shift+Z redoes. A click chooses a cell,
Shift with a click the rectangle from it to another, and a drag the rectangle it crosses. The value box with Enter
(or Set), Add and Scale % act on every chosen cell too. The box keeps the value put in it (a cell's, as stored) in full
behind its text, and uses it while the text is still the one shown (`edit::box_value`): with a quarter-step map shown
at no decimals, * or Enter with the box untouched stores the first cell's 10.75, not the 11 the box shows.

**The Maps page is tested as I use it** (ICA-136, `crates/icarus-app/src/maps/window_tests.rs`). egui_kittest (egui's
own test harness, a dev-dependency at eframe's egui version, 0.38.0) runs the page's drawing code in-process
(`Maps::page`) and drives it through what the accessibility tree says of its widgets: Open, a map in the list (each row
names itself and whether it is chosen), a cell, the - and + buttons, a value typed into the box and Enter, and (ICA-137)
a rectangle chosen with a click and a Shift-click or a drag, the page's keys pressed (+, = and - typed, + with Shift
held, Page Up and Page Down, H, V, Ctrl+I, * typed, Ctrl+Z, Ctrl+Shift+Z), the copy and paste events the window makes of Ctrl+C and Ctrl+V (the copied text
read from the page's output), and the edit history's Revert, Undo all and Undo. No renderer is on (no `wgpu`, no snapshots), so nothing is drawn and no window opens: the tests run under
`cargo test --workspace` without a display or a GPU. The definition and image are tiny files written for the tests into
a scratch home (`TestHome`). Each step's stored byte is checked, a value past the limits and an edit refused while a check
is open are shown where the page shows edit errors, and nothing else of the image changes.
Since eframe/egui 0.38 (ICA-244) the harness also checks that every text box and drop-down in a page has an accessible name
(a screen reader reads it), and panics on a glyph no font has: the text boxes are named by their label (`labelled_by`) or
a short name, and the Maps page's live-cell marker is a bullet (U+2022) that egui's bundled fonts have, so the tests keep the
missing-glyph panic on.

**Finding maps** (ICA-138, `crates/icarus-app/src/maps/find.rs`). The list is a tree: a heading per category in the order
the definition first uses them (a map in several is under each), the maps with none under "Other", last. A map's level
inside Tuning is Tuning when its definition gives it a category and Expert when it gives none: nothing says what an
untagged map is for. The Level choice beside the list is the window's (`expert` in `window.toml`, only ever on with
Tuning), and the maps above it are held back and counted; when that leaves nothing shown, the list says plainly how
many maps have no category and to choose Expert to see them. The search looks in a map's title, its description and the
units of its values and axes (lowercase, as a part: "°f", "rpm"), and, with Imperial chosen, the unit each is shown in
(ICA-142: "mph" finds a map kept in "kph"). The filters: only what changed (with a second image),
favorites, and used in the last log: the maps with an axis whose unit, as the definition gives it, is the same (trimmed,
capitals aside) as the unit in brackets at the end of a column's name in the vehicle's most recent recording (`[hex]`
columns left out). That vehicle is the one whose garage folder holds the image, else the one connected; for a vehicle
with a garage folder, its newest recording is counted as its maintenance card counts them (its Logs and the shared
folder, another vehicle's and a stand-in's left out). With no vehicle folder (none named, the simulated vehicle, a VIN
the garage has no folder for), it is the newest recording of all that was not made on a stand-in (the simulated
vehicle, a replayed capture), which may be another vehicle's drive. Only each recording's `#` lines and header are
read, within its first 64 KiB (`maintenance::head_and_tail`). Favorites are kept in the definition's sidecar (version
2's `favorites`, ICA-139's rules: keyed to the definition's bytes, written whole, a file that does not read or is
another definition's left as it is and the change refused with the reason), each by the definition's own id where it
gives one (an XDF's `uniqueid`: titles can repeat) and by its title where it gives none, the title kept beside an id so
the file reads by hand. The file boxes are typed, with a list of the garage's vehicle folders' files beside each, made
when the list is opened (Definitions for the definition, OEM tunes and Custom tunes for images, and versions for the
box to compare with), not
a file dialog: the window has none for any page, the crates for one (rfd and what it pulls in, a portal or GTK) would be
a new dependency for this alone, and the vehicle folders are where definitions and images are kept. The status line
under Open is always drawn: the checksums of the image as read (all right, which are not, unknown, or their description
unread; a description that lists none counts as unknown, and warns), the maps and bytes edited (worked out again only
when the edit history changes, `History::revision`, not at every frame), and the warnings (the maps in the definition an
edit is refused for while a check is open, by check, `Definition::open_checks`; the image's size against the
definition's; a sidecar that did not read).

## Never brick a module (the rules every write follows)

A module is bricked when a write stops halfway or puts the wrong thing in. Icarus's writes follow these, in code:

1. **A verified backup first.** The whole module is read twice and the two reads must match before anything is written;
   the image goes into the vehicle's OEM tunes folder, read-only, never replaced (done: the folder rule).
2. **Only an image made for this module.** Its identity (part number, hardware and software numbers, calibration ID) must
   match what the module reports; a file for another module is refused. The calibration-ID part is built as a check on
   files (ICA-143; Icarus writes no module yet, so it gates nothing): `icarus_core::identity` reads an image (a regular
   file only: checked before it is opened, opened with `O_NONBLOCK` and `O_NOCTTY` so a pipe or a terminal put in its
   place meanwhile neither holds it up nor becomes its terminal, and checked again on the file opened, which must be
   the same; at most 32 MiB, a larger one refused with the reason) and gives its size, CRC-32, the runs shaped like
   calibration IDs (8 to 16 of `A-Z 0-9 -`, a digit among them, three different characters at least, standing alone
   between bytes that are not printable ASCII, spaces padding the field left out) and like
   Toyota part numbers (`8966`, a digit, an optional dash, five uppercase letters or digits, nothing alphanumeric on
   either side), each with its offset, and the ECU family only when every marker of exactly one family matches
   (`FAMILY_MARKERS`: the size and bytes at fixed offsets; none listed yet, so every image is "unknown": a family is
   listed only with markers checked on images of my own). `icarus_obd::imageid` judges the image against a vehicle:
   each calibration ID its modules have reported (`calibrations.toml`, ICA-113; the set last seen first) that has a
   calibration ID's shape is looked for in the file as text, whole (no letter, digit or dash right before or after it);
   one that has not ("0", "00000000": a map's numbers hold those bytes) is not looked for, and that is said ("ID ... too
   short or generic to look for"). The first found makes it "holds this vehicle's calibration ID ... at ..." (of the
   set last seen, or an earlier one), said with "only the ID is compared, not the rest of the file": the rest of the
   file may still be anyone's. None found is "none of this vehicle's calibration IDs is in the file as text", and
   with none kept it says so. The vehicle is named in what is said. An image belongs to the vehicle whose garage folder
   holds it in its OEM tunes or Custom tunes, both paths as they are on the disk (links and `..` resolved), and is
   judged by the calibrations kept in that folder, so two folders giving one VIN keep their own. `icarus image id IMAGE
   [--vehicle VIN]` (without `--vehicle`, the vehicle whose folder holds it), `icarus image list [VIN]` (each vehicle
   folder's OEM tunes and Custom tunes) and a line on the Maps page (the vehicle whose folder holds the image, else the
   one connected) say it; the Maps page reads its image and the one to compare with through the same bounded reader.
   Read only: no file is written and no folder made.
3. **Checksums right.** The image's checksums are corrected and checked for its ECU family before writing.
4. **Steady power.** A battery charger or maintainer on (the battery above 12.5 V and holding steady, sampled during the
   write too); the computer kept awake (done: power_guard blocks sleep, lid switch and power keys). The computer's own
   battery working and charged (above 50 %), not mains only: a laptop with a dead battery switches off the moment its
   cable is pulled or the supply dips, halfway through the write. A battery that cannot be measured counts as too low
   (done for actuator tests, clearing codes, settings and service routines: a SocketCAN interface or the Mongoose
   measures nothing, so they are refused through either). The reading is taken at the moment of the write: an adapter
   that read 12.6 V when it connected and gives no number now is refused, not judged by the old reading. Advice is
   apart from the refusal (ICA-111, `actuator::battery_advice`): a setting change or a service routine at 12.0 V to
   under 12.4 V goes ahead with a note that a charger is safer and that the number is the adapter's own (an ELM327's
   ATRV, a clone's off by about 1.5 V: a multimeter settles one that close). It is said before the yes: on the
   command line before the prompt, in the window in the confirmation (`Cmd::Battery`, measured as it opens). It is
   words only, read apart from the check, which measures again and alone decides; under 12.0 V and unmeasured stay
   refused, with no advice in place of the reason. The charging check says where its voltage came from (`charging::Source`: PID 42, or the adapter's ATRV
   where the engine computer gives none) and suggests a multimeter for an adapter's reading that is not good or within
   0.3 V of another verdict.
5. **A wired cable.** Never over Bluetooth or Wi-Fi: a dropped wireless link mid-write is a classic brick. Icarus tells a
   cable by where Linux puts the device, not by what it is called (done: `port::Target::wired`): a serial port or CAN
   interface counts only when sysfs puts it on a USB bus, and anything it cannot tell is not wired. So a symlink to an
   `rfcomm` port, a pty standing in for a Wi-Fi adapter, a built-in serial port, an slcan interface over Bluetooth and a
   vcan interface (cannelloni or `cangw` can carry its frames anywhere) do not count. A connected `rfcomm` port is moved
   by the kernel under the Bluetooth controller, which on most computers is on USB itself, so nothing under a Bluetooth
   controller counts (and an `rfcomm` name is refused as well); nor does a cable attached over USB/IP (`vhci_hcd`), whose
   bytes go over the network. A connection, in the window or on the command line (`obd service`, `obd setting`), is
   judged by the port it opened (`Link::wired`: a serial port by its device number, a CAN interface by its index), so a
   udev symlink moved to another adapter after connecting does not change the answer (ICA-206).
6. **Calibration only, when the family allows it.** Write the calibration area and leave the boot loader alone, so the
   module can always be reached and written again.
7. **Read back and compare** after writing; on any doubt, write the backup back.
8. **Every first on the bench.** A family's first read and write happen on a spare ECU on the bench, never in the vehicle.
9. **Logged.** Every write in the action log.
10. **The Read-Only switch.** Every write path asks `lock::writes_allowed` first: when the vehicle on the port (by the VIN
    read at that moment) has its Read-Only switch on (Garage page, `icarus garage read-only VIN on`), the write is refused;
    while any vehicle is switched, one whose VIN cannot be read or is blank (filler such as 17 zeros) is refused too (done: clearing, actuator tests, settings).
    Under them, `Elm::request` and `request_to` refuse any request `lock::changes_vehicle` names (everything but reads,
    tester present and hand-backs) to a switched vehicle, so a write path that forgets the check still cannot reach it.
    Any other link to a vehicle (a J2534 device, SocketCAN diagnostics) must do the same before it sends (done), and no
    link hands out what is under it (its socket, device or adapter commands) to send on past that check.
    Under the switch, a session floor that does not depend on the VIN (done): any command or the window started with
    `--read-only`, or with `ICARUS_READ_ONLY=1` in its environment (any value but empty, 0, no, false or off), refuses
    every write for the whole run, whatever VIN the vehicle gives and whatever `read-only.toml` says. A spare ECM on the
    bench gives its donor's VIN, so the switch alone does not cover it. `lock::writes_allowed` asks the floor first,
    before the VIN is read, so the write paths and the links (the ELM327, SocketCAN, the Mongoose, J2534 and so the
    OpenPort) refuse with "session read-only" and nothing sent; the command line refuses `obd clear`, `test`, `service`,
    `setting` and `setting-undo` before it opens the adapter. Nothing turns the floor off during a run. The window takes
    it from `--read-only` anywhere on its line before the line is read, so a line that does not parse cannot lose it; a
    window already open is handed it by a later start and answers that it holds it, and a start whose open window does
    not answer so (an older Icarus) ends with an error rather than leave a writable window behind. The window's worker
    asks the floor before each write too, so a refused clear sends not even its report's reads.
11. **One program per adapter.** Two programs on one adapter garble each other's requests and could cut a write or a
    routine in two. A serial port (an ELM327 or STN cable, the OpenPort, the Mongoose, SLCAN, a GPS) is held by the
    program that opened it alone (done: `port::open_serial` locks it with flock and marks it exclusive with TIOCEXCL), so
    a second program (the window and `icarus obd` on one cable at once) is refused with "another program has
    /dev/ttyUSB0 open" and that program's name, when this user may see it in /proc; so is a port another program had
    open before, locking nothing (a terminal program). Icarus takes off only an exclusive mark it made itself: a port
    another program marked (gpsd does, without a lock), which root's open gets past, keeps that program's mark.
    ModemManager, which runs as root and would probe a ttyACM cable with AT commands past both, is told by the udev rule
    to leave the OpenPort alone. Tested on a pseudo-terminal standing in for the cable; not yet tried on a cable in hand.
12. **A yes belongs to its connection.** The window's confirmations (a clear, a service routine, a setting change) are
    asked on one connection and close when it ends, another starts or the link fails; the command a yes sends carries
    that connection's number and VIN, and the worker refuses one given on an earlier connection, or once the connection
    has ended, before anything is sent (done).
13. **A guest's vehicle leaves nothing, and is changed in nothing** (ICA-172, `crates/icarus-obd/src/guest.rs`; done).
    `--guest` on any command or the window, or the window's Guest switch before connecting, makes a guest session.
    It is read-only: `lock::session_read_only` and `lock::session_allows_changes` answer for it as for the floor of
    rule 10, so `lock::writes_allowed`, every write path and every link refuse with nothing sent. And nothing of the
    vehicle is written into the home. Every writer asks `guest::writes` (or `guest::on`) itself, at the lowest
    function that writes, so the command, the window and `icarus mcp` are covered alike: the vehicle's folder
    (`garage::ensure_in`, `logs_dir`, `import`), its name, details and tires (`garage::set`, `set_details_in`,
    `set_tires_in`), the code history (`history::append`, `record`), the health history (`health::append_in`, `keep`), the cranking history (`crank::keep_in`, `keep`),
    the record of what its modules answered (`record::path`, `merge`, `merge_in`), module data's state
    (`moddata::state_path`, `State::save`) and imported sets (`write_set`, `data name`), reports (`report::save`
    without a path), recordings (`drive`'s part files), the calibration history (`calibration::keep_in`; `keep` and
    `read_and_keep`, which run at every connect, skip quietly), the gearing entered for a vehicle (`derived::update`,
    and `garage gears` before it makes a folder or removes the file), the fuel log (`FuelLog::save`, `update`), the fuel
    estimate's history against the pump (`fuel_correction::keep_in`), the maintenance log
    (`maintenance::save` and its lock), experiments, learning sessions (`learning::save`) and learned entries
    (`vehicles::add_*_to_user_file`, `write_replacing`), as-built files, the settings' change log, the Read-Only list
    (`lock::set_in`), the window's remembered adapter and its connection log (`connlog::write`). Where a refusal would only be noise (the code history at
    each connect, the record every few seconds, module data's state) the writer skips quietly; elsewhere it says
    "guest session: ... is not written". A report is shown instead (`report::markdown`), and a file I name by hand
    (`obd report --out`, `obd live --csv`) is still written. Guest mode adds refusals and lifts none: it does not turn
    the floor or a vehicle's switch off, and no check, fence or caution asks it. The action log is the one judgment
    call: rule 9 logs every write, and a guest session makes none, so `audit::log` is silent while it is on (a refusal's
    line could carry the end of a VIN) and `audit::guest_session` keeps one line that a guest session ran and as
    what, with no VIN, no adapter address and nothing read; a write refused in one leaves the fixed line "write refused:
    guest session" (`audit::guest_refused`), with no VIN, module or name. A later start that asks an open window for a
    guest session must hear that it is one now ("taken read-only guest", `single.rs`), as for the floor; else it ends
    with an error; the window that takes it writes the session's line then (`handed_guest`), since the vehicle may be
    connected already. A listening device's capture is not written: none is started in a guest session, turning Guest
    on stops one being written (and says so, and where it is), and the listener asks `guest::on` at every frame as well
    (`listen.rs`). The VIN is not sent to NHTSA in one (`guest::sends`, in `nhtsa::decode_vin`; the window's button is
    off, with the reason).
    Three things it does not do, each said beside the switch and in [GARAGE.md](GARAGE.md#guest-mode-a-friends-vehicle): it is the whole session's and not one
    vehicle's, so nothing is saved for my own vehicles either while it is on (`guest::writes` says "mine included");
    it is one process's (the `icarus-record` service, an `icarus mcp` or a terminal's `icarus` without `--guest` keep
    what they keep: no cross-process marker yet); and it does not undo what was kept before it was on (the window
    connects by itself at start and keeps that vehicle: ticking Guest afterwards names its folder, and
    `icarus-app --guest` is how to be a guest from the first connection).
    Icarus's own settings (the window's level, the devices that only listen, the watch lists) are not the vehicle's
    and are saved as always; the GPS choice made in a guest session holds for that session only and is not kept (a later
    recording, the `icarus-record` service's included, would open it), and the connection log is not written. `--guest` holds for the run; the window's switch changes only between connections (the worker holds it and refuses a change while one is open), so
    a connection made as a guest stays one to its end. Tests: every writer refused or skipped with the home and a
    library as they were (`guest.rs`), every link read-only, and a whole session through the window's worker on the
    simulated vehicle (connect, scan, report shown, health check, module data, a recording and a learning watch tried,
    every write refused) after which the test home is as it was but for the action log's line, then the switch off
    and a clear going through; the same through the command itself (`crates/icarus/tests/guest.rs`: the built
    `icarus --guest` in a home of its own, which afterwards holds the action log and nothing else); and in the window
    itself (`guest_window` in the window's tests): its own writers (the remembered adapter, a vehicle's folder, a
    listening capture) under the worker's switch, the capture stopped when Guest goes on, the folder kept before it
    named. The state is one small type of two atomic flags (`guest::State`): one for the whole run, shared by every
    thread; in tests one a test, and a thread joins its starter's through `guest::Session::enter` (the worker, the
    hand-over's thread and a listening device's thread do, as `App::new` and `listen::start` wire them), so the tests'
    threads share a session as a real run's do.
14. **Off a bus in trouble, fast, and back on a healthy one** (ICA-107, `canlink.rs`, `socketcan.rs`; done for
    SocketCAN, tested on the simulated bus and made-up kernel answers only: I own no CAN interface yet). A CAN
    interface at another bit rate than the vehicle's puts an error on the bus with every frame it sends, and other
    modules can set lost-communication codes. Before its first frame the link asks the frames to report errors
    (`Frames::watch_errors`: CAN_RAW_ERR_FILTER for no acknowledgment, protocol errors, the controller's state and
    bus-off; a socket that will not report them is refused) and reads the interface's state and error counters from
    the rtnetlink answer the bit rate comes from (`socketcan::link_state_in`: IFLA_CAN_STATE, IFLA_CAN_BERR_COUNTER).
    An error report after that (`Frames::take_trouble`) stops the link for good: the connect ends without its 29-bit
    try, a long message ends between two frames, and every later request, a hand-back included, is refused with why
    and what to do (a module whose output was being driven takes it back by itself within seconds, as when an adapter
    is unplugged). A frame nobody acknowledged is said as what it most often is: the ignition off or the plug not
    seated, then the bit rate.
    The state before the first frame must not lock a healthy bus out. A frame sent with the ignition off is
    acknowledged by nothing; the standard's fault confinement (ISO 11898-1) then counts transmit errors only as far as
    128, never a receive error, and the counter comes down only with frames that get through. So bus-off and a down
    interface are refused with nothing sent, and so are the warning level and error-passive, except with exactly that
    signature (`LinkState::no_ack_only`: no receive errors, transmit at most 128): then the one first request goes, and
    its first error report ends the connect as any does. A recording's reopen (ICA-112) after key-off therefore asks
    once each try and goes on when a module answers; an interface at the wrong rate is left with receive errors or a
    transmit counter past 128 and is refused from then on, as is one whose counters the kernel does not give. A state
    report no worse than the level the controller was at (it is coming back down: error-passive, the warning level,
    error-active, which `trouble_in` reports as `Recovered`) is not trouble; the warning level reached from
    error-active is. What Icarus cannot do is stop the interface repeating one unacknowledged frame by itself: that is
    the controller's (one-shot mode is `ip link`'s to set). The Mongoose's frames and an ELM327 report none of this.
    The error classes and netlink attributes are the kernel's (linux/can/error.h, can/raw.h, can/netlink.h, checked
    against the installed headers).

## Writing a module (flash): the conditions

1. A spare ECU of the same part number on the bench (bench harness, bench power supply) for every first.
2. Before any write: a full backup read back and verified, checksums valid, battery voltage held up by a charger, the image
   matched to the ECU's identity.
3. After: read back and compare; a tested way back to the stock image.
4. Wired interface only: Bluetooth (the MX+) is for reading and logging, never flashing (a dropped link mid-write can brick
   the module).

### Which of these conditions are code now (ICA-155)

`crates/icarus-obd/src/preflight.rs` turns the rules above and these conditions into gates: pure checks over evidence
structs (`preflight::Evidence`) that name what they saw and say in words why each passed or blocked. A reading that cannot be
taken (`Reading::Unreadable`) fails its gate. No gate sends a frame, writes a file or asks a person, so a scripted yes, no or
no answer cannot change a report; nothing calls a write on the strength of it (the write paths and their allow-lists are as
they were, and the gates only add refusals once a write is built on them). What is code:

- Rule 1 (verified double read: two whole-module reads, SHA-256 equal), rule 2 (identity: part number, software number,
  calibration ID, plus VIN and serial for the truck), rule 3 (checksums trusted), rule 6 (calibration area only) and rule 7's
  "a tested way back to stock for this part number": the image gates.
- Parked, speed 0, engine off, ignition on: the vehicle gates.
- Rule 4 and ICA-97: the battery above 12.5 V, steady (under 0.5 V of spread, my own figure) over at least five readings
  across at least four seconds, never above 16.0 V (Toyota's window for this family is 13.5 V held, never below 11.8 V or
  above 16.0 V, T-SB-0134-16; a 14-16.8 V charger swing is refused); the computer's battery above 50% and on AC
  (`laptop_reading`: a computer with no battery reading, a desktop without a UPS reader, fails); the power guard held. During
  a transfer `preflight::run_blocks` reads the battery before every block and stops at the next block boundary, never inside
  one, when it dips to 12.5 V or under, rises above 16.0 V or cannot be read.
- Rule 5 and ICA-98: wired, by `Target::wired_on` (a Bluetooth, pty or symlinked-rfcomm target fails); no other tester (MX+
  unpaired, no talking Y-splitter device, no WiFlash, no foreign diagnostic request heard); rule 10: Read-Only off, the session
  floor included.
- Rule 8, every first on the bench: for the truck, at least three (`BENCH_PASSES`, my figure) passing bench write runs for this
  exact part number and family, found only as action-log lines starting `bench-write-pass` with `part=`, `family=`, `image=`
  (a SHA-256), all five screens (Review, Checks, Simulate, Write, Verify) and `result=pass` (`preflight::bench_runs`), the
  tag being the token right after the log's date and time (text embedded in another line never counts). One run is one
  (image, log time) pair: a line repeated counts once. What the write is for is one value, `Subject`: the truck (its VIN and
  serial, which both the module and the image must carry) or a bench session; it drives both the identity gate and this one,
  so neither can be skipped by the other's flag. A flag
  set by hand counts for nothing, nor do ICA-194's `bench-baseline` lines. ICA-22's bench write runs are what will write those
  lines; none exists yet. A bench session is recognized (`BenchSession`) when none of 7B0, 780, 7C0, 7C4 or 750 answered (all
  five asked), I confirmed, and its VIN (09 02 or F190) is no garage vehicle's (an ECU that gives no VIN cannot show that, and is refused); a 7E9 answer is data, not proof of a
  truck. The battery is read before each block of a transfer, not after the last.

Still words, not code: rule 7's read back after writing and the writing itself, rule 9's log of a write, and the tested way
back's own test (the gate takes its result as evidence).

## Whole-ECU backups and the immobilizer (ICA-156)

`icarus backup` and `crates/icarus-obd/src/backup.rs` keep what an outside tool read out of an ECU (the main flash, the Sub
CPU's or transmission MCU's flash, the EEPROM) in `~/Documents/Icarus/Backups/<label>/`, outside any repository (a vault that
would be inside one is refused, and `.gitignore` keeps `backup.toml` and `*.secret` out). This part sends nothing to any ECU
or adapter.

1. **Byte for byte.** Each dump is kept verbatim as a file of mode 0400 in a folder of mode 0700, with its SHA-256 in
   `backup.toml`, never replaced; `icarus backup import --tool NAME --label X PART=FILE...` (PART: main, sub or eeprom) adds
   reads to a label. `icarus backup export LABEL PART --out FILE` writes a verified part back out, a new file that is
   byte-identical (SHA-256 equal).
2. **Verified** only when two independent reads of each part match, the main flash is there, and every file on the disk
   still has its recorded SHA-256. A second read one bit different leaves it "unverified" (both kept). The same file given
   twice is not two reads.
3. **The identity record**: the label's part number, both calibration IDs and CVNs (main and Sub), the VIN, the MCU photo's
   path (not the photo), the MCU's marking and ICA-194's bench label (`--mcu-marking`, `--bench-label`, ICA-157), and the tool and
   its version. The VIN is shown masked.
4. **Secret.** The EEPROM and immobilizer area is kept byte for byte, never decoded or edited. It is stored as `eeprom-N.secret`,
   never exported, its SHA-256 never shown, and `backup::refuse_secret` is what a page asks before it opens a file: the one
   reader of a chosen image file, `identity::read`, asks it for every caller (set at the start of the window and the command by
   `backup::install_guard`): any file in the vault folder, whatever its name, is refused, and so is a copy anywhere with the
   same SHA-256 or the same bytes trimmed, padded (up to 16 bytes) or edited a little (90% alike). The hex view (ICA-149)
   must read through it, with a test when it lands. An import takes at most 4 reads of a part at a time and keeps 8, hashes and
   writes one file at a time, refuses one file given twice (even by hard link) and warns about two files of the same bytes and
   time; that two reads are independent is, in the end, my attestation. It never reaches `icarus mcp`, Norn, a report, a log or any repository (CONTRACTS.md; tests).
5. **Icarus's own whole read** (`memread.rs`, `icarus backup read`, ICA-283), on the simulated engine computer only: every
   link that reaches a real module is refused before anything is sent. ReadMemoryByAddress (23) in the extended session, by
   its own allow-list (10 03, 10 01, 3E 00, and 23 inside the image, to 7E0 and 7E1), so no unlock and no programming session.
   `lock::changes_vehicle` still counts 10 03 and 23 as changes. An answer to 23 does not name its address, so after a lost
   answer the module must answer a tester present before the block is asked again, and the two reads use blocks of different
   lengths, so a shifted answer cannot be the same in both. The engine speed, the vehicle speed and the battery (`preflight`'s
   limits) are read every 64 blocks. Reads that differ, or one repeated byte, are not kept; the simulated ECM's image never
   goes into the real vault. Next: a spare ECM on the bench (ICA-197), compared with an outside tool's read.

The immobilizer rules (my decisions, 2026-11-27), which every later write and tool follows:

- The immobilizer region is a secret: kept, never shown or decoded.
- It is written only by a whole restore of the vehicle's own verified backup, writing it back unchanged (ICA-157's gate; built
  for the simulator only, below). Nothing else ever writes it.
- No bypass. No virginizing. No editing immobilizer or key data.
- No creating a pairing or registering keys from scratch: that stays Toyota's Techstream/TIS.
- No reverse-engineered immobilizer security.
- Boot-mode writes only to calibration sectors or bench recovery.

## The write path, simulator only (ICA-157) and its timing (ICA-152)

`crates/icarus-obd/src/flash.rs` is the write path built and tried before any real ECU is written to. It compiles only for the
crate's tests or with the non-default `flash-sim` feature, which the `icarus-git` recipe never enables and no other crate turns
on, so `cargo build --release` holds no transfer code, restore gate or simulated ECU (a test checks that the feature is not
a default and that no other crate's manifest turns it on, and another that no `icarus mcp` tool names a flash or a restore).
Every path in it refuses a real link: `allowed_family` takes only the string `SIM` (a real family is added only under ICA-22,
M9, after M8 and ICA-161), and a link whose `kind()` is not `Simulator` is refused before a frame. `allowed_target` (`sim`,
`sim:bench`, `sim:j2534` only) is a predicate no entry point calls yet, because nothing opens a link from a `Target` for this
path; the entry that does (M9) must call it before the first frame, as the flow trusts the link's own `kind()` until then.

- **The flow**, each step in the action log with no VIN (`flash-write ecu=<bench label> step=...`): the session floor and the
  Read-Only switch; a verified vault backup (ICA-156); the whole main flash read twice, compared with each other and with the
  backup before anything is erased; every `preflight` gate (ICA-155) over what was read; the battery read before each block;
  the calibration area written (the boot loader never, the EEPROM and immobilizer region only by a whole restore, unchanged);
  read back and compared; the backup written back on any doubt; a dropped link or lost power leaves the made-up ECU in boot
  mode (no identity), and `recover` writes the stock image from the backup, matched by the identity recorded before the
  interrupted write and my confirmation, until the ECU reports that identity again. `recover` runs the vehicle, power and
  link gates (battery, mains, wired link, Read-Only) before its first erase. When the EEPROM region is intact (`eeprom_ok`), `recover` writes the calibration only and runs those
  boot gates but not the image gates (`preflight`, the backup-versus-image checks of a whole restore); the restore gate and the
  backup's identity match still apply. A rollback in the middle of a write that already
  passed every gate does not (stopping it would leave the module half-written). A backup or image that is not the ECU's size
  (4 KiB main flash and a 64-byte EEPROM region in the simulator) is refused before any frame, and a whole restore checks all
  four of its regions against its scope before the first erase. A whole restore whose read-back hash differs has no automatic
  way back (the backup is what was written, and the ECU may still report a sound calibration, so `recover` finds nothing to
  do): the log says to restore again from the same backup or use the outside tool. One request is given up on after ten times
  the policy's cap in all, however many "pending" answers come. A tuned calibration is an image made for the
  module: it carries the stock calibration ID it was made from, and that is what the identity gate compares.
- **The restore gate** (`restore_gate`, my decision of 2026-11-27): only the vehicle's own verified whole backup, unmodified
  (the image hashes to what the vault stored, the read-back hash is compared afterwards); (a) to the ECU it came from (VIN as
  read, MCU marking, part number, both calibration IDs and CVNs, and the bench label for a bench ECU, no garage vehicle needed
  there; on a vehicle, a garage vehicle I name and confirm); a calibration ID or CVN (main or sub, compared without regard to case) changed by a write the action log
  recorded (its line ends on all four values the ECU reports now) is shown, main and sub, and waits for my confirmation, one nothing explains is refused; a boot-mode ECU is matched by the identity
  recorded in the session plus my confirmation; (b) a same-part replacement for the same vehicle (the same label number while
  the family is unconfirmed, `family_confirmed` false until ICA-197 and ICA-193; then a number on ICA-195's list with the same MCU
  marking), unproven, so refused until a bench rehearsal has shown it (`rehearsal_proven`, false); it refuses another vehicle's
  backup, a donor bench backup onto the truck, a backup from one bench label onto another's ECU, an edited image and a hardware
  mismatch. The one named exception waits for my answer: with `rehearsal_yes` (not given) both spares must be bench-labeled with
  no garage VIN, the same hardware, and each with its own verified backup to be given back.
- **An outside tool's restore** (until a real family is added, my act in PCMflash 46 or 49): `outside_before` runs the same gate
  and lists the vault's hash of the main file (the secret part's is not shown) and the plan; `outside_after` compares the identity
  read over OBD with the backup's record and the tool's read-back hashes with the vault's, and a read-back that differs is a
  failure. It sends nothing and is never a permission.
- **Timing** (ICA-152, `timing.rs`, `simtime.rs`): a session answer's P2 and P2* record (`50 xx` and four bytes, P2 in 1 ms and P2*
  in 10 ms units) sets the wait after "response pending" to P2* plus a margin (250 ms), at most 60 s, else 5 s as before
  (`CanLink::note_session_answer`, `PassThruLink::note_session_answer`; `passthru::Timing` replaces its constants). Both links
  call it themselves: a positive answer (`50 xx`) to a `10 xx` sent through `request_to` sets the wait, with the default
  policy; a caller with another policy calls the method itself. The flash
  loop sends a request once, waits on 78 and never sends it again (service.rs's re-send after a 78 or a 21 is not copied: a
  re-sent 36 breaks the block counter and the ECU refuses it), and sends a tester present (3E 80) while it waits, so an erase
  longer than S3 keeps its session. The simulated module (`simtime::TimedEcu`) answers after half of P2, repeats 7F xx 78 about
  every 0.75 x P2* while busy (or at a gap a test sets), answers 7F xx 21 to a request while busy, drops the extended session
  and the security unlock after S3 of silence, and gives P2 and P2* in its `50 xx`; `SimBus::with_timed` and
  `SimPassThru::with_timed` release its answers at scaled real times (a frame's `at` is its release time). The existing
  simulator, and every test that does not ask for a clock, answers as before.
- **Not done**: no real family, no CLI or window entry (nothing reaches a real `Target`); the bench ECU's own `sim:bench`
  answers are as they were (the flash simulator is its own made-up ECU, `FlashEcu`, not `SimCar`'s `BenchEcu`, whose services
  stay refused); a whole restore is rehearsed on `FlashEcu` only (`ProgEcu` refuses it before an erase); `SimCar`'s answers stay instant (the timed module sits beside it on the link); the same-hardware family list
  stays an inference until ICA-197 and ICA-193; the rehearsal question (one spare's whole backup onto another) waits for my
  answer.

## ECM swap checklist, recovery ladder, bench acknowledge (ICA-195, ICA-196, ICA-198)

`crates/icarus-obd/src/ecuswap.rs` and `recovery.rs`, `icarus ecu`. Read-only by construction: every request goes through
`ecuswap::ReadLink`, which refuses what `lock::changes_vehicle` names, then anything off ICA-193's allow-list
(`bench::allowed`) plus UDS `19 02`, then any address but the engine computer's and the modules the profile names; a test
sends every kind of change at it and walks everything sent.

- **`icarus ecu swap before LABEL`**: the installed ECM's calibration IDs and CVNs, VIN (kept whole in a 0600 file, shown
  masked), ECU names, the label's part number as typed, a photo's path, codes from every module in the profile (a fenced key
  module is not asked, ICA-101), the immobilizer-related codes (`ecuswap::IMMOBILIZER_CODES`: B2799), any status read the
  profile lists for a key module (`--status TX:RX:DID`, identity reads only), and whether ICA-156's vault holds a verified
  whole backup of this ECM (else a warning). With `--replacement-part N --replacement-bench LABEL`: the label number must be
  in the same hardware family (`data/ecm-families.toml`, with bulletin sources: 2016-2017 automatic 89661-04K50 to 04K55,
  T-SB-0077-16 and T-SB-0062-18; the 6MT's 04K60 to 04K64 are another family, T-SB-0043-20; an inference from the reflash
  bulletins until bench identity reads confirm it, which ICA-157's same-part gate asks for; that gate is simulator only, so nothing here confirms it), a
  bench baseline must exist for it, and its calibration IDs are checked against Toyota's published IDs
  (`~/.config/icarus/ecm-calibrations.toml`, `ids = [...]`; Icarus ships none, and says so when there is no list).
- **`icarus ecu swap after LABEL`**: reads again and diffs against the before: "VIN differs: Toyota VIN write needed",
  "B2799: Toyota registration needed", then Toyota's steps (VIN written with Techstream, ECU communication ID registered per
  TIS, B2799 cleared). Icarus performs none; key and pairing registration stay Toyota's. The records and the diff (VINs
  masked) are in `~/Documents/Icarus/Swaps/LABEL` (0700/0600), refused inside a git working tree.
- **`icarus preflight --external LABEL`** (ICA-117, `extflash.rs`): the read-only checks around an outside tool's flash
  (the flash is my own act, after Icarus disconnects; never a permission). Measured: the battery's level and steadiness over
  a sampled window against Toyota's window (13.5 V held, never below 11.8 V or above 16.0 V, T-SB-0134-16), and CALID/CVN;
  each pass or fail, an unreadable reading failing (samples are stamped by the real clock; the 0.5 V tolerance around 13.5 V is Icarus's own, Toyota gives none; the before keeps the VIN masked and an after of another vehicle is refused). Everything that belongs to the flashing laptop and link is `confirm`.
  `--after` compares CALID/CVN, speed error and the limiter in words, and `--tires-changed` makes the saved tire factor 1.0
  (the ECU's own speed and odometer read true after such a flash, so a factor kept would correct twice).
- **Nothing of it reaches a model**: no `icarus mcp` tool, so no immobilizer status or code goes to Norn or an assistant
  (CONTRACTS test).
- **`icarus ecu recover`**: the recovery ladder's advisor, [RECOVERY.md](RECOVERY.md). It names the next rung from what the
  ECU answers (silent, tester present only, a wrong identity, codes, a dropped link) and performs none. The simulator's
  bench ECM can be left in each failed state (`sim:bench:fault=sag|interrupted-read|eeprom|boot`, `simecu::Fault`) and put
  back only by the act that fits (`simecu::EcuState::act`); the rehearsals in `recovery.rs` run each one to a recovered ECM
  with the identity expected.
- **A bench-only acknowledge mode** (ICA-198): a bus watch never acknowledges frames (`ATCSM1`, and `STCMM0` on an STN
  chip), so on a bench the ECM's own frames go unacknowledged and it sits error-passive, which is harmless.
  `Elm::acknowledge_on_bench` lets one watch send `ATCSM0` (`STCMM1` on an STN) instead, only in a bench session
  (`bench::on`) on the simulator's bench ECM alone on its bus (`Port::bench_ecu`), and `monitor_ids` asks both again before
  it sends it; on any other path it is refused with nothing sent (tests: the simulated vehicle, the bench ECM fitted in it,
  an OBDLink). The ELM327 data sheet says turning silent monitoring off is sometimes preferred for bench testing.
  `icarus bus watch --adapter A --ack` asks for it and is refused outside a bench session (`--bench LABEL`) and on a CAN
  interface or SLCAN; the guards on the adapter side stay as above, so a real adapter, which is never the simulator's bench
  ECM, is refused too. A truck watch is always silent.

## Which adapter the window connects to (ICA-233)

`crates/icarus-app/src/autoconn.rs` decides, `scout.rs` looks, `connlog.rs` keeps the record, and
`crates/icarus-obd/src/reclock.rs` keeps the window off a vehicle whose drive is being recorded. The rules it keeps:

- **Order at start**: named (`--adapter`, `ICARUS_ADAPTER`), remembered (`~/.config/icarus/adapter`), the one OBD adapter
  plugged in on USB, a paired Bluetooth OBD adapter (from the scout's list, off the window's thread), else the simulated
  vehicle, not connected to by itself.
- **Only an adapter that names itself one is opened by itself** (`Candidate::sure`, `autoconn::obd_name`: whole words
  such as OBDLink, ELM327, OBD-II, vLinker). A USB-serial chip `devices::KNOWN` marks as one an OBD adapter can be on
  (`Known::speed`, `Found::adapter`) counts only when its product string names an adapter; a bare CP210x or FT232R is
  listed and opened only when picked, since the same chips are in J2534 flashers, microcontroller boards (which a port
  opened resets), GPS receivers and radio sticks. A paired Bluetooth adapter counts only once it answers: an RFCOMM
  connection opened and closed (`scout::ThisComputer::reach`), nothing sent, asked at most once a minute. A device set
  to listen only, and the GPS source's port (`autoconn::same_port`, through symlinks), are never candidates. HUPCL is not
  cleared on open: a bare chip is opened only when picked, and the kernel raises DTR at the open itself, so clearing it
  would not spare a board its reset.
- **A round of tries** starts with the named, picked or remembered adapter (`origin`), the only one tried again every 10 s.
  When it does not answer (`after_failure`, `after_probe`), one other adapter there is taken two seconds later
  (`SWITCH_WAIT`), with the words saying which and why; several are offered, not picked; none is said with what was
  tried. One taken that way is tried once in the round (`tried`, cleared by a connection or something plugged in), so
  two that do not answer never take turns. An adapter named for the run, typed and connected, or picked is tried again
  rather than replaced, also when another is plugged in.
- **Remembered only when I chose it** (`autoconn::remember`, on the connection, never on a pick that was refused or
  did not connect): an adapter I named, typed or picked, or the first one ever connected; never one taken in another's
  place, since the `icarus-record` service reads the same file. While on such an adapter and not recording, the window
  goes back to the remembered one when it is plugged in again (the device, by its stable name, and only one that names
  itself an adapter) or, for a Bluetooth one, answers again (asked once a minute).
- **One program per adapter; no second adapter on a vehicle being recorded.** An adapter another program holds (a
  serial port's lock; an RFCOMM connection refused as busy, `port::rfcomm_refusal`) is said to be in use, and no other
  adapter is taken in its place. The recording lock (`reclock`, `recording.lock` in Icarus's state folder for every
  program) is held by whatever records a real vehicle: `icarus record` from a recording's start to the drive's end,
  through adapter drops and reopens (`drive::Config::lock`, none on a simulated vehicle; `take_in` asking for
  `TAKE_WAIT` past a look at it), never while it only waits; while another program holds it, `drive::run` sends
  nothing onto the bus (no look at the engine, no sweep), says so once, looks again each `LOCK_LOOK` and starts, taking
  it, once it is free (a recording that could not start lets go of it at once; a lock that cannot be had at all, a
  state folder that cannot be written, is said once and the drive recorded without it); the window's own Record drive (`rec_lock`; refused, with the reason, while another holds it);
  `icarus obd live --csv` (refused before its adapter is opened, `free_to_record`). While another program holds
  it, the window's automatic connects (start, tries again, switch, going back, plugging in) do not open a real adapter
  and say so, a pick is refused with the reason before the connection open now is ended, and a window on a real
  adapter lets go of it (`tick`, looking once a second) and connects again when the lock is free. Letting go is a
  disconnect, which ends whatever the worker was doing: a learning watch too, also a passive one through `can:` that
  sends nothing (its session saved as far as it got). Only a simulated
  vehicle or a replay is never kept off (`port::is_simulated`); an emulator on this computer is kept off like any
  adapter. `drivelog::recording_now` is the lock's answer, for `icarus mcp` and module data's pacer (`Pacer::real`,
  whose stop is not asked on a stand-in).
- **Without my say, only a device that names itself an OBD adapter** (`devices::may_open_by_itself`: the window's
  `gate`, `icarus record` and `icarus mcp` with the remembered adapter): a port is opened only while the device on it now
  names itself one in its USB product string, whatever the path remembered; a port with nothing at it is let through
  (the open fails), an unknown device is not; `openport:`, `mongoose:` and `slcan:` ports must hold their driver's USB
  IDs. A Linux CAN interface (`can:can0`, `vcan0`) is never opened by itself (ICA-67): its name says nothing of what is
  on it. The window lists the ones in `/sys/class/net` (link type 280, `devices::can_interfaces`) as opened only when
  picked, and does not remember one (`to_remember`). In the window the gate is asked of everything from memory, a button connecting the field as it was included; an
  adapter I typed, picked or named this session (`vouched`) is opened when I ask, and on its tries again only while the
  device seen then is still at the port (`device_at`; one named at start before any device was seen: the device that
  answered it). "Scan my vehicle" takes a typed adapter as Connect does. A USB adapter is remembered by its `/dev/serial/by-id/...` name,
  only once it has connected (`to_remember`), and only when it names itself one; a connection is known by that name
  from then on (an old-form remembered file rewritten to it, only while one OBD adapter is plugged in); comparisons of
  ports follow links (`port::same_port`), the listen-only roles' included (`Roles::is_listen`), which `icarus obd`
  (`connect_as`) and `icarus mcp` (`adapter_for`) ask as the window and `icarus record` do. A stand-in is never remembered, and one found in the file is not
  taken (`drive::remembered_adapter`); with nothing real to use, `icarus record --auto` waits quietly for one.
- **Plugging in and out** is seen by reading sysfs every 2 s on the scout's thread (the window never waits; the paired
  list comes after the first look at USB, through `systree`'s door, which ends `bluetoothctl` after a few seconds): an
  adapter plugged in while nothing is connected is taken (one) or offered (several); the adapter in use unplugged ends
  the connection, unless a recording holds it, which opens it again by itself (ICA-112).
- **The adapter list** (the sidebar, between Settings and the connection light) disconnects cleanly before it connects
  to the one picked, keeps it as the remembered one (never a stand-in, never in a guest session), waits for a probe in
  flight to answer, and is off while a recording runs or a connection is being made.
- **The connection log** (`$XDG_STATE_HOME/icarus/connections.log`): each attempt, its outcome (the adapter's name and
  protocol, never the VIN: every run of 17 VIN characters is masked), an unplugging and each probe's answer; the same
  line again counted on one line (`connlog::fold`); 64 KiB at most; not written in a guest session. Settings shows its
  last lines.
- **Tests** look at a made-up computer only (`scout::made_up::Desk`, a sysfs tree written into the temporary folder),
  never at this one's USB, Bluetooth or `bluetoothctl`.

## A parked vehicle (ICA-180)

- **The window leaves it alone.** The worker (`crates/icarus-app/src/worker.rs`) notes when a module last answered its
  reads (the live values, a recording's sweeps). After `PARKED_AFTER` (30 s) with none it is parked: it asks for no
  values, says "Parked" with how to read again, and every `PARKED_LOOK` (15 s) looks: the battery (`Elm::read_voltage`,
  ATRV) and, under the charging level, one engine speed request (01 0C). While a recording waits, the battery is read
  every `RECORDING_LOOK` (2 s: an adapter command, nothing on the bus), so the next drive's start is caught within
  seconds; the engine speed request stays every 15 s. It reads again on the first of: the battery rising to the
  charging level for the battery chosen (`charging::charging_level`, told to the worker at every connection: the full
  resting voltage plus 0.4 V, which a battery alone does not hold), counted only once a look since parking found it
  under the level, so a charger or maintainer holding it there (or the charge left just after a drive) does not
  unpark the window at every look (said once); any answer at all (`Elm::answered` counts the
  requests answered, so the look's engine speed request or a read I ask for, a scan or a report, ends it: the vehicle
  had been silent, so an answer means it woke, the key on whether or not the engine runs); live values or a recording
  started; a new connection. Stopping live values with nothing recorded ends it too. Any answer also gives the reads a
  fresh `PARKED_AFTER`, so a command that took a while (a charging check) does not park them at once; the cranking test
  is refused while a recording is on. The looks may keep an STN adapter such as the MX+ from sleeping (not checked on
  one).
- **No answer is not a failure.** NO DATA, UNABLE TO CONNECT and a CAN error (with the key off nothing acknowledges a
  request, and some adapters say CAN ERROR) are silence (`ObdError::is_silence`): a recording's sweep with nothing in
  it, the live values unanswered, a module read `Outcome::Silent` (never `Failed`, which drops a request for the run).
  So such a key off parks the window instead of letting the adapter go and connecting again all night. CAN ERROR or
  UNABLE TO CONNECT with the engine shown running (the vehicle answered the read just before, or the battery is at
  `drive::running_volts`, a flooded battery's charging level) is the adapter's trouble instead (its CAN side stuck):
  `SweepError::Running` in a recording, counted in the live values, and after `GLITCHES` in a row the adapter is let
  go and opened again by the worker (the live values' too, as a recording's: the window keeps its connection shown
  meanwhile), the status saying "the engine runs (14.1 V) but nothing answers (CAN ERROR): opening the adapter
  again". What the adapter said is named in the Parked and closed-part lines.
- **A charger is not a running engine (ICA-237).** A battery charger or maintainer holds the battery at the charging
  level with the key off, so the battery alone would keep a CAN ERROR key off "running" and the adapter opened again
  every few seconds all night. The tries at opening it again after such a let-go are counted (`drive::Reopens`, until
  a read is answered or a connection is made, which forgets them); at the `CHARGER_REOPENS`th (3) without either the
  battery no longer counts as the engine running (`Reopens::charger`, given to the recorder's sweeps and the live
  values' check). That try failing, the adapter is opened on the protocol it was on with nothing sent onto the bus
  (`elm::open_quiet`, set up as a listener is, the protocol only tried); the window holds it and parks at once, and
  `icarus record` holds it as it holds any silent link, its status saying "Nothing has answered (CAN ERROR) through 3
  openings of the adapter with the battery at 13.6 V: a battery charger or maintainer is the likely cause, not the
  engine running". The parked looks go on as for any key off (ATRV, one engine speed request every 15 s; every 2 s
  while a recording waits and the battery is at the running level, for `QUICK_LOOKS`, 5 minutes, after the adapter was
  held or the battery last moved 0.3 V either way, so an engine behind a stuck CAN side is caught as soon as it answers
  and a charger's night is looked at as any parked vehicle is); the first answer on the held adapter opens it again as
  a connection to read the vehicle, and the recording goes on. A charger's line of the parked looks ("a charger or
  maintainer on it") is not said after such a let-go: the openings say what the battery shows. An adapter stuck with
  the engine running is not left so: the held adapter is opened again as a connection after `HELD_FIRST` (30 s), then
  twice as long each time up to `HELD_MOST` (5 minutes), held again when that fails (a charger's night costs a dozen
  openings an hour), and at once when the battery rises `CHARGER_RISE` (0.3 V) over the highest it has read while held
  (the engine's charge, maybe) or reaches the charging level from under it. A rise that leads to no connection keeps
  the charger taken and the wait doubling, and the highest reading is kept, so a maintainer stepping from its float to
  its absorption charge and back costs one opening at its first step, not the wait started again. Opened with no vehicle answering, the held adapter carries
  no connection: a write confirmed before is refused, and the drive's code check asks nothing. The worker opens again
  only the device it last connected to, one the window's gate let through or I chose (typed, picked, named): opening
  that again is not opening a device by itself, so the gate (`devices::may_open_by_itself`, ICA-233) is not asked, and
  an adapter I picked on a bare USB-serial chip goes on recording through a drop. It opens no other device, ever; a new
  one is the window's to connect, through its gate. Each opening still keeps to the listen-only roles and, with no
  recording of the window's (while it records, the lock is its own), to the recording lock: another program recording
  keeps it closed. The live values' adapter that does not open again in three tries (gone, or kept closed so) is let go
  and the window told the connection is gone, so its own tries, switching and unplug handling take over. A connection I
  ask for that does not connect leaves the worker with the device it held (a recording's drop is opened again on that
  one).
  `icarus record --auto` waiting for the engine took CAN ERROR for a dead adapter at any voltage (three looks, then the
  adapter let go and opened every few seconds); it is the vehicle asleep now, as NO DATA is, unless the battery shows
  the engine running and is not taken for a charger's; and while CAN ERROR goes on it opens the adapter again after
  `waiting_first` (15 s), then every `waiting_reopen` (90 s), and at once when the battery rises `WAKE_RISE` (0.5 V)
  over its reading when the CAN ERROR began, held when that fails, since a CAN side latched in its error with the
  engine running (a clone reading the battery low, a smart alternator keeping it low) says the same.
- **No battery reading is no reading (ICA-67).** A Linux CAN interface has no ATRV: the window's connection
  (`conn::Conn`) gives no voltage for it, and the worker treats that plainly. No voltage is never "engine off" and never
  "a charger": the window parks on the silence alone (`PARKED_AFTER` with no answer), its looks are the engine speed
  request only, and it says so in the Parked line. Such a link is never held for a charger (`open_quiet` is an ELM327's
  only), and `Reopens::charger` is not given to the recorder for it. Everything else (the gates, the roles, the
  recording lock, the read-only floor, the VIN check) is the same as on an adapter, since the window opens a CAN
  interface through the command line's own code (`connect::adapter_or_can`, `canlink::CanLink`).
- **A device set to listen only is let go.** Set so on the Settings page while connected, it is talked through no more:
  the worker notices the roles saved (`Roles::generation`, counted in the program) or the roles file changed by another
  program (`Roles::stamp`, its time and length, looked at every `ROLES_LOOK`, 3 s), so the file is read only when it
  changes, and lets the adapter go at once, a recording ended, with the reason.
- **A dead adapter is not a sleeping vehicle.** A look whose link fails (`ObdError::Io`), or three failed looks in a
  row, lets the adapter go as a recording's sweeps do: a recording opens it again every few seconds (ICA-112); without
  one, the window is told the connection is gone and connects again by itself.
- **A recording closes its file through a long stop.** `icarus record --auto` already ends a drive once the engine has
  been off or the adapter gone for `--off-after` (120 s), letting go of the recording lock, and records the next drive
  when the engine runs; without `--auto` it records until stopped, as before. The window's Record drive had no such
  end: a parked vehicle's file stayed open. Its recorder (`Recorder::start_closing`) makes its first part with the
  first row answered, and closes the part being written once a stop has lasted `drive::STOPPED_CLOSE` (30 s): nothing
  answering (`Stop::Silent`), the adapter gone (`Stop::NoAdapter`, through `Recorder::idle`), or the engine under
  `RUNNING_RPM` with the vehicle standing (`Stop::Engine`). Engine speed alone is no stop: a hybrid moving on its
  battery, or start-stop at a light shorter than that, closes nothing. The next part begins when the stop ends
  (something answers, and the engine runs or the vehicle moves as read: a sweep that missed the speed ends nothing),
  headed with what ended it (`Stop::ended_by`: the engine started, the vehicle moved, the vehicle answered again, the
  adapter came back); what is said names what happened. The computer is kept awake and the recording lock held for as
  long as Record drive is on, a closed part included, as before. No rows are written while a part is closed: the
  stop's first 30 s are the closed part's last rows and the next part's `# began:` line dates its end, and idle time
  and fuel count only the engine running. Nothing changes until a new file is made: a part that cannot be closed stays
  the one written, a first part that cannot be made is made at the next row, and either is a `SweepError::File` (an
  error from `idle`), never taken for the adapter's: the window ends the recording with the reason and keeps the
  adapter, `icarus record` says it and tries again. A second file in the same second gets a number, up to 100 names.
  `icarus record`'s recorder is unchanged (its `off_after` is that end).
- **`obd data --every --csv`** closes its file only once no module has answered for 30 s, never for the engine being
  off (a key-on watch of doors and locks goes on), and sends no request of its own for it. A module silent three
  reads in a row is asked nothing more in a run (`moddata::Pacer`), so while the file is closed the silent modules are
  asked again every 15 s (`Pacer::ask_again`); one answering begins the next file beside it (`FILE-part2.csv`, the next
  free name when taken, up to 100, never over a file). Rows are flushed as written and a file synced when it closes; a file that
  cannot be written ends the run with why, after the module-data state is saved.

## Which cable a job needs (ICA-131)

`crates/icarus-obd/src/cables.rs` sets each device's capability record (`devices::Capability`) against a vehicle's
needs. The rules it keeps:

- **One record per kind of device**, in `devices.rs` beside the USB IDs it grew from (`Known::capability` for the
  Tactrix cables; `Found::capability` gives an OBD adapter's USB-serial chip a record only when its product string names
  an OBD adapter, an OBDLink EX's when it names one: a bare CP210x or FT232R, in a VF Tuner WiFlash or a microcontroller
  board as often as in an ELM327 cable, is claimed to be nothing): the CAN it reaches (`link::Reach`'s 11- and 29-bit
  IDs and MS-CAN), the K-line and J1850 (an ELM327's as its data sheet lists them, which a clone may lack), the pins it
  drives (`Pins`), J2534, wired (as `port::Target::wired` judges a port; the window uses the connected adapter's own
  `Link::wired`, and for another serial port whether the scout sees a USB adapter at it, by its by-id name or the port
  it found it at, `Candidate::port`; a CAN interface is wired only where Linux shows it on USB, a PCI card or vcan
  never), the voltage, talk and listen-only, how Linux reaches it, and `Support` (driven, recognized, untested, a
  stand-in: the simulated vehicle or a capture played back, each named as what it is). `devices::capability_of` finds
  the record for an adapter as written and what it calls itself.
- **Needs per job, built in only.** `vehicles/MAKE.needs` (TOML, compiled in with `include_str!`, `deny_unknown_fields`):
  each `[[vehicle]]` names the models and years it fits (matched as a maker's code meaning is, `CodeMeaning::fits`) and
  gives each job (`codes`, `module_data`, `bus_watch`, `ecu_read`, `ecu_flash`) its protocol, bus, extra pins, ECU
  family and bit width, and outside tools. A vehicle no entry fits gets `generic.needs`. They are never a field of a
  `Profile`, so a user's profile file is asked for nothing new (an older Icarus refuses a field it does not know and
  would lose that file's key-module fence), and no file in the home is read for them. Public facts only: the Tacoma's
  entry holds its bus at the OBD port and that its engine computer is reprogrammed over CAN, nothing read off a truck.
- **Reasons as `ModuleAddr::unreachable` words them**: one that rules a device out is said alone (a stand-in for the
  ECU's memory, the bus, no driver, talking or listening, for a flash not wired and a driver never tried with one in
  hand); for the ECU's memory every gap after that at once (pins, a block-transfer speed never measured, no ECU family
  known).
- **Advice, never a gate.** No write path, no lock and no check reads it: a test reads, by file name in every crate,
  `lock.rs`, the links that hold the floor under it (`elm.rs`, `link.rs`, `passthru.rs`, `canlink.rs`), `fence.rs`, the
  write modules and their allow-lists (`actuator.rs`, `clear.rs`, `settings.rs`, `service.rs`, `asbuilt.rs`, `uds.rs`),
  discovery and module data (`discover.rs`, `moddata.rs`), the window's `worker.rs` and `confirm.rs`, and any preflight,
  memory-read or flash source, and finds none of it there. Today every flash cell says "not capable", with its
  reasons (Icarus knows no ECU family's flash, and no adapter's block-transfer speed has been measured); one that ever
  says "capable" will point to the flash's own preflight, and none says "yes". Shown by `icarus cables [VEHICLE]` and
  beside each device's role in the window's Settings.

## Alerts during a drive (ICA-183)

- **A trail gauge held red** (`crates/icarus-app/src/gauges.rs`, `RedWatch`): the worker hands every value it reads (the
  gauges page's, Live data's, a recording's sweeps) to the watch. A value in its red band for `RED_FOR` (5 s) and read
  red at least twice, every reading since the first red one red as well, is said once: the stall's warning tone and a
  critical desktop notice (`Notifier::warning`), and the status line, the value in the units chosen. Five seconds passes
  over what is red for a moment with nothing to stop for (the voltage while the engine cranks, a hot restart's coolant
  reading, one reading out of line) and still says an overheating within seconds. The red values are not among a
  recording's fast ones, so it reads them in turn, about 5.5 s apart on a drive I logged; the watch learns each
  value's usual time between readings and starts its red time again only after a gap longer than three times that
  (no less than 5 s, no more than `RED_GAP_MOST`, 30 s): a value unread for longer may have been anything meanwhile. A
  reading in amber ends the red stretch without re-arming the gauge; only a reading back in its normal band does, so a
  value going back and forth at the red line says nothing more. Each gauge on its own; a new connection forgets them
  all, while parking or the worker opening the adapter again on the same vehicle forgets only the timing
  (`RedWatch::restart`), so a gauge still red is not said again.
- **New trouble codes** (`crates/icarus-app/src/codecheck.rs`): while live values are read or a drive is recorded, the
  vehicle answering them (within `FRESH`, 5 s) and not parked, the worker reads the codes again every `EVERY` (5
  minutes: a monitor sets a code within its run, once or twice a drive cycle, so a look every five minutes says it within
  minutes, for three requests among a recording's thousands). The read is the Vehicle page's own (`read_codes`: services
  03, 07 and 0A, reads only, through the link's gates); nothing goes out while parked, or when the device was set to
  listen only since it connected (`Roles::may_talk`, asked at each check). A code a module had not given since I
  connected (the connection's own read is the start, every module that answered it, with no code or some) is said once,
  as a notice with no tone (`Notifier::notice`) and in the status line. A module first heard at a check (asleep at the
  connection's read) is learned from that answer, nothing said of what it already had. The codes seen are kept through
  the worker opening the adapter again on the same vehicle (its VIN, or no VIN either time on the same adapter), and a
  code that connection's read finds is said at once (set while the adapter was gone); after a clear the codes read
  again are the start, so a cleared code that comes back is said; only a connection I make starts afresh.
  Nothing read is kept (the code history is written by the connection's read, as before), so a guest session or a
  stand-in keeps nothing more than it did.
- **Silenced** by the same setting as a recording's tones and notices (the window sends it to the worker as it starts,
  not only with a recording). Tests reach no desktop: the worker's notifier is given its desktop (`Outside::desktop`),
  and a test's (`TestDesk`) keeps what it was asked to run in place of running it. `icarus record` says neither.

## GPS in recordings (ICA-234)

- **Unknown is empty (ICA-250).** A negative speed or course in RMC/VTG is the phone's "not known" (an iPhone sends -1 m/s
  while standing), never a reading: the cell stays empty, and a log that already holds one reads as empty in `logs speedo`,
  the runs and the trip averages.
- **A setting, not a session's choice.** The GPS source and "record GPS" are kept in `~/.config/icarus/recording.toml`
  (`recsettings::RecSettings`, written whole or not at all; a file that does not read is said and left as it is). The
  window's Record drive and `icarus record` follow it; `--gps SOURCE` overrides it for one run, `--gps none` turns it
  off for one run (`recsettings::gps_for_run`). A source given to the window for one run (`--gps`, `ICARUS_GPS`) is used
  and never kept, unless I change it on the Tools page. The window never offers the GPS source's port as an OBD adapter.
- **Said, never silent.** A recording says at its start whether it has positions (`Recorder::gps_start`: the window's
  recording lines and a notice, `icarus record`'s start lines), and every part carries a `# gps:` line: the GPS in words
  and whether it had a fix as the part began, that it did not open and why, that the recording settings did not read
  (`Plan::settings_error`, with a notice: never taken for "none chosen"), or that none was chosen. The start waits up to
  `drive::GPS_FIX_WAIT` (2 s) for a fix and no longer: a GPS missing or without a fix never holds a drive up, and the
  drive is recorded without positions.
- **The header lines, in the order written:** `# adapter:`, `# stand-in:` (a stand-in only), `# vehicle:` (a named
  vehicle), `# module data:` (with module data), `# unverified:` (the columns, by name, whose module value its set marks unverified
  and I had not marked as checked on the vehicle; `icarus logs derived` and the charts say it), `# calibration:` (when
  read), `# began:`, `# fuel:` (a vehicle with a
  fuel log), `# gps:`, and in a second part and later `# part N of the drive that began in ...`. A `# fuel:` line worked
  out when a file is read (`fuel::with_line_at_read`) goes where the recorder writes it: before `# gps:`.
- **Elevation** is recorded with latitude, longitude and GPS speed (`gps::COLUMNS`, GGA's height above mean sea level,
  in meters as every value in the file is metric; shown in feet where US units are chosen, `units::customary`).
- **A GPS shared over the network** (`tcp:HOST:PORT`) that does not answer is said as a GPS, not as an adapter
  (`gps::open_tcp`).
- **A phone on the USB tether** (`phone[:PORT]`): the gateway, in the routing table (`gps::tether_in`, tested on
  routing-table text written for the test), of an interface whose driver is a phone tether's (`gps::TETHER_DRIVERS`:
  ipheth, rndis_host, cdc_ncm, cdc_ether; read from sysfs by `gps::net_driver_in`, tested on a made-up tree). Never a
  router's or a public network's default route: with no tether, "not tethered". Read over TCP on port 10110 (IANA's
  NMEA 0183 port) unless named (`gps::open_phone`). Nothing answering is said in plain words (no app running, another
  port, not tethered). The stream is only read: Icarus sends the phone nothing, and positions go only into the recording
  on this computer.
- **The phone connecting in** (`listen[:PORT]`, ICA-242, `gps/listen.rs`): for a phone app that only works as a
  client, over TCP (it connects out) or UDP (it sends datagrams out; two iPhone NMEA apps do, from the phone to the
  laptop's tether address, port 10110). Both are taken at once on the same port, so I never choose. The tether is found
  as for `phone`, but only on the iPhone's driver (`gps::listen_tether_in`, `gps::LISTEN_DRIVERS` = ipheth: the other
  tether drivers also drive docks and USB Ethernet adapters, which would put the listener on a home network). Then the
  laptop's own IPv4 address on that interface (`iface_v4`, the one whose network holds the phone; a network wider than
  /16 is refused). It binds a TCP and a UDP socket only there, never 0.0.0.0, and ties each to the interface
  (SO_BINDTODEVICE; an older kernel without CAP_NET_RAW refuses that, and it goes on bound to the address only, said
  once). Only the TCP socket gets SO_REUSEADDR: on UDP it would let a second listener share the port and split the
  phone's datagrams. No tether: it says so and looks again every `gps::RETRY` (5 s, the source's own limit). A new
  address closes both sockets, then binds again. Before it takes a connection, or the first datagram of a run, it
  checks the address is still on the interface; if not, it closes both and looks again at once. If only one protocol
  binds (the port taken for the other), it keeps that one, says which is missing and why, and tries the missing one
  again every `gps::RETRY`. Only the phone itself is let in: a peer whose address is the tether's gateway
  (`Here::admits`; an iPhone's hotspot clients share its /28). Anyone else is dropped unread (a connection closed at
  once, a datagram received only to be dropped) and logged once (`REFUSED_LOGGED_MAX` addresses, over both
  protocols). One TCP connection at a time: a new one replaces the held one only once that has gone quiet
  (`gps::REPLACE_AFTER`, 2 s). Lines are NMEA only (`$` or `!`, printable, at most `gps::MAX_LINE` = 256 bytes, a
  checksum of exactly two hex digits when present), read through a bounded buffer and one bounded queue for both
  protocols. A datagram is split at its line ends (LF, CR or both; its end ends its last line), each line through the
  same rules; the receive buffer is `gps::MAX_DATAGRAM` (2 KiB) and a byte, so a datagram that fills it was cut short
  and is dropped whole. Nothing valid for `gps::IDLE` (5 s) drops the connection, or ends "receiving" over UDP (a
  datagram from the phone with a valid line within the last 5 s, UDP's "connected"). Nothing is ever sent to the peer,
  over either protocol. The state (waiting, connected (TCP) or receiving (UDP) and from where, with a fix) is said on the
  Tools page, by `icarus gps`, at a recording's start, and in a recording's notes when a change has held 2 s (at most
  one such note every 10 s, `drive::GPS_NOTE_GAP`). A port another listener holds is said as "a recording (or another
  Icarus) is already listening for the phone". Icarus never touches the firewall: Heimdall's firewall drops incoming by
  default, and the rules letting the phone in (TCP 10110 and UDP 10110 on the tether, from its network: one for each
  protocol) are my own step.
- **Guest mode**: the GPS choice made in a guest session holds for that session only and is not kept, so a later
  recording (the service's included) never opens a source a guest named; a guest's drive is not recorded, so no
  position is written.
- **Elevation from pressure (ICA-243).** A vehicle that offers PID 33 gets its own column, "Elevation from barometric
  pressure (estimated) [m]" (standard atmosphere, `gps::elevation_from_pressure_m`), from the last reading (PID 33 is
  read on its own schedule, the first sweep and then every 60 s, taking the engine computer 7E8 answer, and kept out of the turn and the pruning, ICA-252), held 120 s (`derived::BARO_HOLD_S`) and cleared when a new part begins. It never replaces "GPS elevation [m]"; `icarus logs` gives its range in feet.

## Checking the setup (ICA-216)

`crates/icarus-obd/src/doctor.rs` checks this computer and says, for each check, a verdict and what to do; the command
(`icarus doctor`) and the window (Settings, Check my setup) show the same report. The rules it keeps:

- **Reads only, and through one door.** Every read of the computer goes through a `systree::SystemTree`: file reads,
  folder listings, symlinks, access(2) (which opens nothing), the PATH, environment variables and a few commands' output.
  It has no write. The commands are only those `systree::read_only_command` lists (listing and asking about Bluetooth
  devices, `rfcomm` with nothing after it, `pacman -Q`); `ThisSystem` refuses any other before it starts, and ends a
  command of its own that has not answered in a few seconds (bluetoothctl waiting for a daemon), nothing else.
  `devices::scan_in` and `port::holding_in` read through it too, so the doctor sees what the rest of Icarus sees.
- **Advice, never action.** No sudo, no group change, no install, no pairing or binding, no program stopped: what to do is
  text ("sudo usermod -aG uucp $USER, then log in again"). One exception, asked for by name and run instead of the
  checks (ICA-236): `--adapter A --reset-protocol` sends `ATSP00` (`elm::ERASE_STORED_PROTOCOL`, the ELM327 data sheet's
  "erase the Stored Protocol", which writes automatic into the adapter's memory) and says what the adapter answered. It
  is an adapter setting, not a vehicle write: the adapter is set up as for `--adapter` (no protocol command), then that
  one command; nothing goes to the vehicle. Refused with nothing sent for anything but an ELM327 or STN adapter
  (`elm::protocol_reset_refused`: a CAN interface, SLCAN, J2534, a replay), for a listen-only device, in a read-only
  session (the floor and guest mode are about changes to a vehicle; keeping to them for the adapter's memory is Icarus's
  own conservative choice) and while a recording or another program may have the adapter (`doctor::busy`, the same look
  as the adapter's check). For an STN chip the data sheet's
  behavior is unverified, and the answer says so.
- **Nothing private in full.** Every line goes through `doctor::scrub`: a MAC address keeps its maker's half, a VIN is
  masked as `vin::masked` does, a Bluetooth name's serial digits are hidden, a device's serial number is never read, and the
  Read-Only list is said by the vehicles' names.
- **The adapter only when asked.** `--adapter A` (never the default adapter) asks the adapter who it is
  (`elm::identify_target`: a reset, ATI, STI, STDI, ATRV; no protocol set, nothing onto the bus), and not at all while an
  `icarus record` that may use it runs, the recording lock is held (`reclock`: the window's Record drive and `icarus obd
  live --csv` hold it on any adapter, Bluetooth and Wi-Fi included, which no /proc look finds; never for a simulated
  vehicle or a replay, as `free_to_record`), or /proc shows another program with its port open. The window does not offer it,
  since it may be connected to that adapter itself.
- **Tests on a made-up computer.** `systree::MadeUp` holds files, links, devices, programs and commands' answers in memory;
  the tests run every check on a healthy one (all pass) and on each broken one (named with what to do), and hold every
  run to no write and no command off the read-only list. No test reads the real computer.

## What a drive log is tied to, and what is worked out from it (ICA-113, ICA-114, ICA-119)

Every rule here counts rows as well as seconds: I record at about two rows a second, and a rule that holds only at ten
is wrong for my drives. The tests are written at two rows a second.

- **The calibration** (`crates/icarus-obd/src/calibration.rs`). Read with two standard requests when Icarus connects
  (service 09 PIDs 04 and 06: reads, as `obd info` and a report make them), once for that connection: a recording
  started on it takes the line from that read and does not ask again. A recording carries it as a `#` line beside the
  adapter, the vehicle and the module-data set, in every part; the VIN stays out of the file as before. A set is its
  modules, calibration IDs and CVNs together: the same ID with another CVN is another calibration (an edit of the same
  software).
- **A read in part is not a new calibration.** An ELM327 that gives up on a slow answer says "no data", as a module
  with nothing to say does, so a missing module or missing CVNs cannot be told from the read itself. Each request is
  asked once more when it gives nothing; then the read is compared with the vehicle's folder. Only a value that
  *differs* from the set last seen makes a new set. A read that holds nothing the set last seen does not (`fits`) is
  that set: its `last_seen` moves, nothing is added, no change is said, and the recording's line marks what was not
  read ("(CVN not read)", "7E9 (not read)"), so the drive is not passed off as verified; such a drive is grouped with
  the one whole set it is a part of. A whole read after a first read in part fills the entry in. The change is said
  whenever the set is not the one last seen, a return to an earlier set included.
- **A changed module is asked again what it refused** (ICA-229). The vehicle's record spares a read a module refused
  for good (ICA-71), and it outlives a reflash or a module swap, after which the read may work. So when the set read
  at connect is another than the one last seen, each module whose calibration differs (by its answer ID: 7E0-7E7 for
  7E8-7EF, 18DAxxF1 for 18DAF1xx) has its refusals asked again, on this connection (`Link::forget`) and the next ones
  (`record::ask_again`, an entry marked `module_changed`). The same when a module's identity read (`uds::IDENTITY` but
  the VIN) answers otherwise than the record last saw: the record keeps each such answer as a 64-bit checksum
  (`record::identity_sum`, only of an answer that echoes the identifier asked), never the value, and the link drops
  that module's spared refusals the moment it sees another. A value that changes on two reads in a row changes by
  itself (a counter, a time stamp: `record::sum_changes`): the first change asks the refusals again, the later ones
  ask nothing until it reads the same twice in a row, so such a value cannot keep a module from being spared. Asked
  again once: refused again, it is spared again. Only the sparing is dropped; the request still goes
  through every gate and allow-list the caller's read goes through, and all of them are reads.
- **Full throttle** (`drivelog/wot.rs`). A stretch is found by the pedal or by the throttle plate, either one: the
  engine computer of a drive-by-wire engine may hold the plate short of wide open with the pedal down, and a pedal
  sensor's reading need not reach 90 % on the floor, so each alone can miss a pull; both are reported for every
  stretch, and the highest of each when none is found. What is judged is measured lambda against the commanded one in
  the same row, after the first two rows, and a bank is flagged only on three judged rows in a row (half a second or
  longer): one row never flags a stretch at any row rate, and a stretch too short for three says "too few rows to
  judge". Fuel cut is recognized by either sign (commanded lambda under 0.6, as this kind of engine reports it with the
  injectors off, ICA-86; or a sensor at 1.5 or more), and the rows a second either side of it are left out with it,
  since the sensor ramps into a cut and back out. The numbers (90 %, 70 %, 0.03, three rows) are general ones for a
  gasoline engine, written as constants and said in every summary, with `--pedal`, `--throttle` and `--margin` to
  change them: not this vehicle's own limits.
- **Derived values** (`derived.rs`). Arithmetic on values already read; nothing more is asked of the vehicle. An AFR is
  lambda x 14.7 and is named so wherever it is shown: it is a scale, and E10's own chemically correct ratio is near
  14.1. Its ranges leave fuel cut out by the full-throttle summary's rule. Manifold pressure is read in turn in a recording (not every row; the fast list is left as it is, since every
  value added there costs row rate), so the vacuum summary says how often it came.
- **The gear in use.** The transmission's own gear value is the gear in use wherever a recording holds it. By ratio
  (engine speed over corrected road speed, the axle ratio and the tire, each entered by me: what is missing is said,
  and no ratio is ever filled in from a make or a model), a gear is named only where the ratio seen stays within 2 % of
  one gear's for three rows in a row, which is what a locked converter does. That keeps a converter whose slip moves
  with the load from being named as the next lower gear, which a single moment within a wide tolerance did (sixth
  unlocked on a climb read as fifth). It does not, and no rule on the ratio can, tell a higher gear slipping *steadily*
  by the step between two ratios from the lower gear locked: the two are the same number row after row. So the gear by
  ratio is never called more than that: it is labeled "by ratio", every summary says what it cannot tell, and beside
  the transmission's own value it is only a cross-check whose disagreements are counted. Live data has the standard
  values only (the standard has a transmission gear value, A4, that Icarus does not read yet), so the live gear is by
  ratio.
- **The files** (`calibrations.toml`, `gearing.toml`, in the vehicle's folder) follow the fuel and maintenance logs: read
  and written with the folder locked, written whole or not at all, keys Icarus does not know kept, and a file that does
  not read reported and left as it is, never replaced.

## What a recording says besides its trims (ICA-115, ICA-116)

Two readings of a recorded drive, each in a module of its own under `crates/icarus-obd/src/drivelog/`, each offline (only
the file is read) and each under the summary (`drivelog::notes`: the Logs page, `icarus mcp`'s `drive_logs`):

- **What limited the vehicle** (`limits.rs`, `icarus logs limits FILE`). The rules it keeps:
  - *A verdict is "looks like", with its evidence.* One recording shows what happened, not why. Every stretch is said
    with its time, the vehicle's own speed (mph first), engine speed, the pedal and the throttle, and how many of its
    readings show each sign; the rules and their numbers follow in a line of their own (`limits::judged_by`).
  - *Nothing is named without a sign of the engine being held back.* The signs, with the pedal 30 points or more above
    its rest reading in the same recording: the throttle's rise above its rest reading a third of the pedal's or less;
    a cut (timing falling 4° or more between two readings with the pedal no further down and engine speed not jumping,
    or fuel cut by the full-throttle summary's rule: a front sensor at lambda 1.5 or more, or commanded lambda under
    0.6); and, for the rev limit, engine speed falling 100 rpm or more and coming
    back. A flat speed or a flat engine speed alone is all the engine had there: a grade held at 5,200 rpm, or a slow
    pull that ends with a lift at the recording's highest engine speed, is no limit.
  - *What the signs are taken for.* At the recording's highest engine speed (5,000 rpm or more), flat (under 100 rpm a
    second), over four readings and a second: the rev limit. At the recording's highest road speed (within 5 mph, so a
    limiter that hunts is one stretch): the speed limiter, since a limiter caps the speed. The same signs at a lower
    speed are the throttle held back (traction or stability control, torque management, a fault mode), and the
    recording does not say which. A rev limit at the recording's highest road speed too says it could as well be the
    speed limiter.
  - *Every rule holds whatever the pace of the rows.* Rows are a twentieth of a second apart through a fast adapter and
    more than a second through a slow one, so each rule asks for a count of readings and a time, and the tests run
    each case at 0.05, 0.3, 0.5 and 1.2 s a row.
  - *An empty result is not "none".* It says how long a limit would have had to last to show at that pace
    (`Found::shows_after`); a shorter touch falls between the rows. A recording without a pedal column says it cannot
    tell; one without a throttle, timing or lambda column says what could not be judged.
  - Not told: a diesel's rev limit under 5,000 rpm.
- **How far the speed the vehicle reports is off, over a whole drive** (`speedo.rs`, `icarus logs speedo FILE`). The
  speed is PID 0D, what the engine computer shifts and limits by; the dash needle is driven separately and may differ,
  and every line says so. Reported speed = k x GPS speed a lag earlier, k by least squares through zero over the GPS
  fixes above 19 mph, the lag tried from -0.5 to 1.5 s in 10 ms steps, the lowest residual kept. A recording repeats a
  fix in its rows for up to 3 s, so a fix is a row whose GPS cells changed since the row before; the same fixes are
  used at every lag, and none is read across a gap in the rows. The recorder stamps a row when its sweep begins and
  takes the GPS cells when it ends, so such a fix is timed halfway between its row and the next, and the lag is said
  with how far off it may be: half a row either way (25 ms at 20 rows a second, half a second through an adapter that
  gives a row a second, where the error itself still holds to a few tenths of a point). Fewer than 30 fixes give a
  message, never a figure; one steady speed gives the error and says no lag could be timed; a vehicle that reports no
  speed while GPS has it moving is a fault, not an error of 100 %. Positions serve only to tell one fix from the next.
  To time a fix better than a row, a recording would have to keep the fix's own time; it does not yet.

## Observed maps (ICA-264)

`crates/icarus-obd/src/drivelog/observed.rs`, `icarus logs observed [FILES... | --vin VIN] [--by-fuel] [--min-count N]
[--csv DIR]`, and the Logs page's Observed maps view. A picture of the stock tune without reading the engine computer's
software: read only, nothing is sent to a vehicle, only recordings are read. The rules it keeps:

- *Observed behavior, not the calibration.* Each table is what the engine computer did in the recordings, as it reported
  it, with every correction it was making then (knock, temperature, trims). It holds only the conditions driven, and it
  says so above the tables. It is never written back as, or called, a calibration's table.
- *Thin cells are not trustworthy.* Each cell is the median of its readings with its count; a cell under the minimum
  (`MIN_COUNT`, 10; a group of shifts `MIN_SHIFTS`, 3, or the minimum when lower) is blank with its count shown, never a
  value, and a difference between blends is given only where neither side is thin.
- *The comparison's machinery and conditions.* Rows are binned with `drivelog::samples` (the same cells `drivelog::cells`
  sorts rows into, keeping each reading for a median), warm as `compare::warm_rows` says (coolant at 176 °F (80 °C) or
  more, a reading held a minute at most, from `compare::coolant_column`: PID 05, else a coolant column in °C, never an
  "at ignition" or initial reading) and running (over 400 rpm); the engine maps leave out fuel cut too, and the rows
  within `wot::FUEL_CUT_AROUND_S` (1 s) either side of it (`LeftOut`'s coasting rule, and the full-throttle summary's
  lambda rule). Recordings are scanned as `compare --by-fuel` scans them (`drivelog::scan`) and pooled by blend with
  `compare::by_fuel`, from their `#` lines alone; the limits are `limits::find`'s.
- *Columns by name and PID, never by place, and one column a table.* A standard value is the column its PID names; a
  module value the column whose name begins as Toyota's does (a fallback cam angle bank 1 only; lock-up only a column
  with no unit whose every reading is on or off, never a duty). Each table reads one column over the whole run, chosen
  across every recording (`Prefer`: PID 0E before Toyota's ignition advance, an unscaled byte in some sets; the
  commanded throttle before the plate's position; otherwise the column with the most readings), and the pedal is chosen
  once for the pedal map and the shift points alike: PID 49 and Toyota's 1059 rest at different readings and are never
  mixed. A recording that holds only another column is not pooled, and that is said. The "From" line names the column
  read and its rows' and columns' own columns. A table whose columns no recording holds is skipped and said so, with
  what was looked for; a recording that lacks engine speed, load or coolant is named with what it lacks.
- *Each file once.* `reduce` reads a recording once (`series_keeping`: the numbers and, in the same pass, the cells of a
  state written as words) down to what the tables need, and its text is let go before the next file; the sides are
  pooled from those, so the window groups them by blend again without reading any file again, and a scan (`gather`)
  stops between files when a newer one has begun. A scan whose thread ends without a result says it failed.
- *Shift points as read.* The gear is read in turn, so a shift falls between two readings (none further apart than 5 s):
  its speed and pedal are the medians over those rows (the pedal as points above its rest: a band of the sensor's own
  percent would hold coasting and light-foot shifts in one), a change of two gears may be two shifts, and the road speed is
  corrected by the vehicle's saved tires (`trip::basis_for`) or said to be as reported.
- *Tables stay out of repositories, and nothing is overwritten.* `--csv DIR` is refused inside a git working tree (a
  relative DIR judged from the current folder: `backup::work_tree_of` makes it absolute first), asked before any file is
  read; the tables go in a new folder named for now, never over files written before. Recordings named on the command
  line count once each (`maintenance::one_copy_each`), and `--vin` with them is refused.

## Events in a recording (ICA-179)

`crates/icarus-obd/src/drivelog/events.rs`, `icarus logs events FILE`, under the summary (`drivelog::summarize_file`, as
`drive_logs` gives it) and on the Logs page. Only the file is read. The rules it keeps:

- **State-like, from how the value is written.** A recording carries no definition, but the recorder and `obd data`
  write a module value with named states or on/off bits as its words, and a number with its unit in the column's name.
  So a column is state-like when its name ends in no bracketed unit (the recorder writes every standard value with
  one, the empty `[]` included, and a module's raw answers end in `[hex]`) and its readings are all words, or all
  whole numbers that are not a counter, with at most 8 different ones. A counter is a value named for counting
  ("count", "counter", "cycles"), whether it only rises or starts again at every trip; a gear that only upshifts in a
  short drive stays a state.
- **Flicker.** A state counts once it holds for two reads of that value in a row, the first state too, and a change is
  listed at the first of them; a state read once between two of another (a read glitch, on the first read as much as
  later), or on the recording's last read, is no event and is counted as passed over, which is said. A state read once on
  the way to a third (a gear read every second and a half: 3, 4, 5) is an event: a glitch goes back where it came from.
- **Once each, and only what moved (ICA-270).** A value two modules answer to the same request is listed from the first;
  beside a change stand only the values that changed in the recording, with their age when it is over 5 s.
- **Bounded.** The file is read once, row by row; a column keeps only its few states and, for each reading, its row
  and which state, and is let go as soon as a reading rules it out. The Logs page works the events out beside the
  window, once each time the file is read and one at a time: a file read again meanwhile waits for the one in flight.
- **The moment.** Each event carries the speed (mph) and engine speed of that row when recorded, and every other
  state-like value's last reading. A value read in turn (every few seconds) changes when it is read: its event's time
  is that read's.
- **Any recording.** A drive recording and an `icarus obd data --every --csv` file alike; a file of module values alone,
  with no trims or speed to summarize, still gets its events in the summary.

## A drive's trip figures (ICA-181)

`crates/icarus-obd/src/drivelog/trip.rs`, in the summary (`drivelog::Summary::trip`, the Logs page, `drive_logs`), which
gives them for a recording with no fuel trim columns as well. Only the file is read, and the vehicle's own corrections
from its folder (`trip::basis_for`). The rules it keeps:

- **An estimate is called one.** Distance, fuel, mpg and the idle fuel are estimates, and each line says so and what it
  rests on: the speed's factor and where it came from, the fuel's source and blend, the fill-ups' correction or why
  there is none.
- **The speed is corrected before anything is worked out from it.** The vehicle's reported speed (PID 0D) times its
  saved tire factor (`garage::TireSetting::factor`, the one the gear by ratio uses); without saved tires the speed is
  used as read, and that is said. A recording with GPS has the distance between its fixes beside it (a stand's wander
  left out), never in its place.
- **A reading past what a vehicle does is left out** (`trip::plausible`). PID 0D comes from wheel or output-shaft
  sensors, so wheelspin and a locked wheel read in it, as does a reading gone wrong. A reading that would mean more than
  1.2 g speeding up or 1.5 g slowing down from the last one kept (one 1 km/h step allowed besides) is left out of every
  speed figure and counted; after a gap, or three left out in a row, the next is taken as it is. A row whose time is not
  a number or not after the row before is left out and counted.
- **Fuel from the engine computer first.** PID 5E (liters an hour) where recorded; else mass air flow / (stoichiometric
  ratio x commanded lambda) in grams of fuel a second, over the blend's density: physics on the published PID
  definitions, no one's formula. The blend is the drive's tank by the fuel log (`fuel::line_at_read`, else its own
  `# fuel:` line): ethanol's share by mass from its share by volume and the two densities (0.789 and 0.745 kg a liter),
  the ratio 14.7 x (1 - w) + 9.0 x w, the density by volume; with no blend known, gasoline, said. Nothing in fuel cut
  (commanded lambda under 0.6, ICA-86, or coasting as the summary tells it: `LeftOut`), nothing with the engine off.
  Commanded lambda not recorded (no column, or a column with nothing in it) is taken as 1, and said.
- **Each row stands until the next, and no farther than 5 s.** Fuel and idle time count a row's reading until the next
  row; distance is a straight line between rows. A value read in turn holds its last reading up to 5 s. Rows further
  apart are not read across, and the time left out is said.
- **Stops and the hardest moments are counted the same at any row rate.** A stop is a stand (under 1 mph) of two
  readings or more after 5 mph was reached, never measured across a gap; acceleration and braking are the speed's
  change over 3 s, the speed at the window's end read between rows, so the window is 3 s whatever the pace of the rows
  (the tests run at two rows a second).
- **The pump corrects the fuel, only where the recordings hold all of a tank** (`crates/icarus-obd/src/fuel_correction.rs`).
  Each fill-up fills the tank (the fuel log's own model), so a fill-up's gallons are the fuel used since the one
  before. The drives recorded between two fill-ups in a row (a drive belongs where its start falls, as `fuel::tank_at`
  has it) give the tank's ratio, the pump's gallons over their estimate. A tank counts only when both fill-ups give the
  odometer, the second above the first (a lower one is said as a typo), and the miles the recordings read are 90 % to
  110 % of the odometer's (both by the speed as read, so the tire error cancels), every drive in it has an estimate, all
  from one source (air flow with commanded lambda, air flow without it, the fuel rate), with no more than 2 % of their
  time in gaps, every drive says it is this vehicle's, no drive began on the day of a fill-up with no time or ran on
  past the second fill-up's time, and the ratio is 0.8 to 1.25. Any other tank is kept and listed with the first rule it
  misses, and moves nothing: a tank recorded in part, with no odometer to show it, would otherwise read every drive
  high. What coverage cannot see is said with it: the window lets a counting tank be off by up to about 10 %, and fuel
  burned unrecorded without moving (a warm-up, a remote start) reads as the estimate being low. The correction is
  worked out apart for each source, the counting tanks' ratios weighted by the gallons each estimated; none, and an
  estimate is x1.000 with what it takes. A tank counts only while the fuel log as it is now has its two fill-ups in a
  row with the gallons and odometer readings it was worked out from (`Tank::matches`, asked by `History::corrections`
  each time, so a fill-up added late between two, taken out, or edited by hand ends its tank before the file is written
  again). `icarus fuel add`, `icarus fuel list` and the Fuel log card (beside the window, as a fill-up is added and when
  it opens) work out only the tanks that do not count, reading only the recordings that began in them. Kept in `fuel-correction.toml` in the vehicle's folder, written whole with the
  folder locked like the fuel log; a counting tank stays after its recordings are gone, a tank of fill-ups no longer in
  a row goes, and a file that does not read is refused, never replaced, and said where the correction would be.

## Acceleration and braking times (ICA-121)

`crates/icarus-obd/src/drivelog/runs.rs`, in the summary (`drivelog::Summary::runs`, the Logs page, `drive_logs`):
0-60, 30-60, 40-70 and 50-70 mph, 60-0 with the stopping distance, the 1/8 and 1/4 mile with the speed at the line, the
best and the last of each. The rules it keeps:

- **Found by themselves.** A launch is the speed leaving a stand (under 1 mph) that held for more than one row; a rolling
  run starts where the speed rises through its lower mark; a stop from 60 starts where it falls through 60 and ends at
  a stand of more than one row.
- **A run, not a drive.** A run ends unfinished when the speed has gained less than 2 mph over the last 3 s (lost less,
  on the way down), or when it runs past 30 s from a stand, or 20 s rolling or stopping. Without it, a pull-away to a
  cruise that later picks up again read as a 0-60 of minutes, and any pull-away that covered a quarter mile as a
  quarter-mile time. A trailing window, not a gain a second from the last gain, so a shift's pause of a second or more
  does not end a run that goes on at 1.5 mph a second.
- **A time a vehicle can make** (`runs::possible`). A run whose mean rate is past what a vehicle does is no run: over
  1.2 g speeding up (0-60 under about 2.3 s), a 60-0 under about 1.8 s or shorter than v^2 / (2 x 1.5 g), about 80 ft,
  a quarter mile under about 8.3 s from a stand at 1.2 g. Nor is one with fewer than two points strictly inside it. One
  whose points are half its time apart or more is kept, marked as read from too few rows, and never the best.
- **What a vehicle can do.** The trace goes through `trip::plausible`: readings that break from the ones around them
  past 1.2 g speeding up or 1.5 g slowing down (one 1 km/h step allowed besides) are left out as a block and counted,
  a spike, a dropout of several rows or a wrong first reading alike, since PID 0D reads wheelspin, a locked wheel or a
  reading gone wrong as speed. A row whose time is not a number, or is not after the one before, is
  left out and counted; a time that is not a number is never given.
- **The speed that is right.** GPS speed when the recording has 30 fixes or more while moving, else the vehicle's speed
  times its tire factor (`trip::Basis`), which is what corrects a reading off on tires or gears that are not stock. A
  GPS fix, standing or moving, counts once, timed halfway between the row that first shows it and the next (as
  `speedo` times one), and stands for the rows that show it; a fix held on while standing is not read again at each
  row, which would time a launch late. A gap is one between rows, not between fixes.
- **Crossings between rows.** A mark is read on a straight line between two points. A launch is where the line through
  the first two rising points meets zero, kept between the last point at a stand and the first moving one; a stop the
  same way round; a launch or stop already rolling under 1 mph is carried to zero along its own line. Distance from a
  launch is the speed integrated along those lines, and a line is solved for the moment it reaches 660 or 1,320 ft. A
  constant acceleration makes all of this exact, which the tests hold at two rows a second (0-60 within 0.05 s, the
  quarter mile within 1 %), and at a GPS fix a second within 0.15 s.
- **Split, and never the best.** A run whose speed fell back more than 1.5 mph on the way (rose, on the way down) is
  timed and marked split: more than two of PID 0D's 1 km/h steps, so a shift's one-step blip is not a dip. The best is
  the shortest of the runs neither split nor read from too few rows; with none, "no clean run" and the last. One that falls back under its lower mark,
  or to a stand from a launch, is no run; nor is anything across rows more than 5 s apart.
- **How rough each time is.** Each time is given to a tenth of a second, with the rows (or GPS fixes) a second behind
  it and the widest spacing between two of the points its crossings were read from (not the stand before a launch or
  after a stop: a GPS fix held while standing can be long): a crossing falls between two points, so the time is good to
  about half that. A recording of GPS alone, with no vehicle speed or fuel trims, still has its runs.
- **What it does not know.** Road grade, wind and load are not taken into account; every listing says so about the
  grade. The live view does not time runs: the window's live page reads at its own pace for its gauges, and a time
  belongs to a recording whose rows can be counted.

## A table looked up, and a drive on its axes (ICA-120)

- **The lookup** (`crates/icarus-core/src/table.rs`). `Breakpoints` is an axis checked once: one breakpoint or more,
  all numbers, rising or falling, repeats allowed (a step). `Breakpoints::place` gives where an operating point sits:
  the two breakpoints it is between, how far along, and whether it was past an end. `Map` (a curve is a map of one row)
  gives the four cells in use with their weights (`in_use`) and the value, linear on each axis (`at`).
  `Definition::map` reads a table from an image as a `Map`; an axis of labels serves when every label is a number, and
  an axis with no numbers is an error, never positions passed off as breakpoints.
- **Past the ends** (`Ends`, carried by `Definition::ends`). Hold the end value or carry the last slope on. Families
  differ and neither definition format says, so a parsed definition holds the end value: an assumption, written as one
  where the field is, and nothing a command shows rests on it (no command looks a value up; the histogram only counts).
  The place always says a point was past an end, whichever was done about it.
- **The awkward inputs, each decided once.** On a breakpoint: that breakpoint, with no share of a neighbor. On a
  repeated breakpoint: the later of the two; just before it, the earlier. One breakpoint, or an end whose last two
  repeat: the value is held, since there is no slope. Not a number: no place and no value. A cell that weighs nothing is
  not read, so one that is not a number does not spoil its neighbors. Breakpoints as far apart as numbers go still give
  a place; a point carried so far past an end that its share is no number has none. A curve reads the same stored as
  one row or as one column (`Map::along`).
- **What a definition says of a table's size is checked against the image first.** A stored axis in an `.xdf` is
  `indexcount` breakpoints however its rows and columns are written (read as rows x columns, an axis written as N rows
  took N x N numbers). A table's last cell is read before room is made for the rest, so one said to be larger than the
  image is an error and not memory.
- **An edit previewed on a drive** (`crates/icarus-obd/src/drivelog/preview.rs`, `icarus replay`, the Maps page's Drive
  overlay; ICA-150). The drive's points are binned on the map's axes (`onmap::bin`, past-the-end points held in the edge
  cell) and the stock and edited tables compared there. It is labeled a table-level preview, not an engine simulation, and
  says only where the drive went and what the edit changes there. Columns are mapped to axes by the user and their units
  checked against the axis's; a unit that differs is refused. Flags: edited cells never visited, points outside the axes,
  a change over `LARGE_CHANGE` of the stock range, a step to a neighbor that grew by over `JUMP` of the edited range, a
  limiter raised past the top logged engine speed, and edited cells with open-loop (fuel system status 1, 4, 8),
  knock-correction or high-load points. A check whose column the recording lacks is said as not checked, never passed.
  Read only: nothing is sent to a vehicle.
- **A drive on a table's axes** (`crates/icarus-obd/src/drivelog/onmap.rs`, `icarus logs histogram`). `bin` counts each
  row of a recording in one cell and sums any values there (`Cell`, as the comparison uses it). A cell is picked by the
  nearest breakpoint (a map's cell holds the value at its breakpoint) or by the band that starts at a breakpoint. Four
  counts come back beside the cells and nothing is dropped without one: binned, past an end of an axis, without a number
  for an axis, turned away by the caller's rule. A row past an end goes in the edge cell only when asked (`Outside::Edge`)
  and is counted as outside either way. A row without the value counts in its cell and not in that value's mean, and a
  mean is given only where the minimum of readings had it (`Cell::mean_of`).
- **One rule for what trims leave out.** The engine warming up and fuel cut while coasting are one pair of functions,
  and the engine running is one number (`RUNNING_RPM`); the summary and `LeftOut` (what the histogram turns away) both
  use them, with the pedal's rest reading taken over the same rows, so the same recording gives the same warming-up
  and fuel-cut counts in both. The histogram also leaves out the readings with the engine at `RUNNING_RPM` or under,
  which the summary's conditions drop, and counts them.
- **The histogram's axes are said as the definition shows them**: each breakpoint with the axis's decimals, and the
  axis's unit beside the recording column's, or that the definition gives none. Nothing is converted.
- **The Logs page's table** over engine speed and load (`drivelog::grid`) is `bin` with bands every 500 rpm and 10 %:
  the same cells and means as before, held by a test written against the old code first. It is sized by the readings
  it counts and has 64 bands a side at most (`GRID_BANDS`): a reading past them is left out and the rest is shown, so
  one absurd number in a recording cannot make a table too large to draw.

## An adapter's logging rate (ICA-118)

`crates/icarus-obd/src/adapter_bench.rs`, `icarus obd bench --adapter A [--secs 30]`: what a recording reads every sweep
(`drive::FAST`, as far as the vehicle offers it, through `j1979::read_many` as the recorder calls it), read for N seconds
through a link that times every request (`adapter_bench::Timed`), and reported as values and requests a second, the
mean, 95th-percentile and longest answer time, timeouts, adapter errors, unanswered requests and unreadable answers, the
adapter and the protocol. Reads only (service 01). The clock is given by the caller: the command gives the computer's,
the tests one that the stand-in adapter counts forward by its own pace, so no test waits, and none asserts a rate or a
duration measured by the computer's clock (ICA-226).

**The response-count digit** (`Elm::request_counted`, `Link::request_counted`; `obd bench --digit`). An ELM327 from v1.3
takes one hex digit after a request (`01 05 1`): how many lines of data to receive before it prompts, in place of the
wait for more that ends every answer; its data sheet warns that a number smaller than the responses coming causes
trouble on the bus. It is an experiment, off unless a caller turns it on for a connection (`Elm::count_responses`), and
only the bench does, so it can be measured with and without on each adapter before anything else uses it. The rules it
keeps:

- only for a service 01 read (`Elm::request_counted` sends no count with any other service), whose answer's length the
  standard fixes: the count is the answer's CAN frames (`j1979::frames_for`), each a line with headers on, as Icarus
  keeps them. A count too large only waits as before;
- only on CAN, and only when one module alone answered the connection's first request, since with two the count would
  cut one short;
- a request that fails with the digit, or whose answer does not add up, is asked again at once without it, so no answer
  is lost to it; the bench counts that second sending as a request (`Link::take_asked_again`). Three such in a row turn
  the digit off for the connection, said once;
- requests to one module (UDS, KWP2000) never carry it: their answers' lengths are not known beforehand, and a
  "response pending" would be taken for the answer.

Tested on the simulated adapter only (one that knows the digit, a clone that answers it `?`, and `sim:engine`, a
vehicle whose engine alone answers); whether it helps is for the adapters in hand to say.

## A capture played back (ICA-127)

`crates/icarus-obd/src/replay.rs`. `--adapter replay:FILE` stands a capture where the adapter is: `ReplayCar` is a
`port::Port` that speaks an ELM327's language, as the simulated vehicle does, so the link above it is the ordinary
`Elm` and nothing above the port knows the difference. That is the point of it, and it sets the rules:

1. **Every safeguard is the adapter's own.** The Read-Only switch's check under every request (`Elm::read_only_check`),
   the allow-lists, the key-module fence, module data's gates and guest mode run unchanged, because the same code
   runs. A replay adds one refusal of its own beneath them and lifts none: a request `lock::changes_vehicle` names is
   answered only with a refusal the capture holds (7F, and never "response pending"), otherwise `NO DATA`. A capture
   of a dealer tool holds that tool's writes and the modules' "done"; said again, they would have Icarus report a
   change that happened to nothing.
2. **A replay is not a vehicle, and the link says so.** `Link::stand_in` (from `Port::stand_in`) is `Replay` for a
   replayed capture and `Sim` for the simulated vehicle, asked of the open link as `wired` is. `j1979::vin` gives a
   replayed link's VIN as seventeen asterisks (`replay::MASKED_VIN`) whether or not the capture holds one, so the
   stores, which are keyed by VIN, need no second way in: a VIN that cannot name a vehicle (`garage::storable`: 17
   letters and digits, not one character repeated) gets no garage folder (`garage::ensure`, `ensure_in`), no record
   of what the modules answered (one capture's refusals must not be spared the next one played), no calibration, code
   or health history, no fuel line, no module-data state beyond the run, and no entry in my settings (`garage::set`,
   `set_details`, `set_tires`, `lock::set`); a report goes where reports without a vehicle go, and what needs a Logs
   folder gets `~/.local/state/icarus/replay`, apart from the simulated vehicle's. The same rule keeps a bench ECU's
   filler VIN (all zeros, all F's) and anything a module sends in a VIN's place out of the garage: the VIN is a
   folder's name, so only letters and digits ever reach a path (`garage::folder_in`). The file is never the adapter
   remembered or connected to by itself (`port::stands_in`). The vehicle is not known from a masked VIN, so the make
   and the set are named by hand, as for a bench ECU.
3. **A drive recorded on a stand-in is nobody's drive.** The recorder writes `# stand-in:` under `# adapter:` when
   the link is one (`drive::Plan::stand_in`), and whoever gathers a vehicle's recordings leaves such a file out
   wherever it lies (`drivelog::made_on_stand_in`: `maintenance::recordings_for` and so the service comparison, the
   odometer offers and the pooled fuel comparison; `fuel::line_at_read`; `derived::vehicle_dir`). Recordings of the
   simulated vehicle from before the line are known by its calibration IDs (`ICARUS-SIM-`) or its module-data set
   (`sim`); one with neither cannot be told from a drive through a real ELM327 v1.5.
4. **The file is the one named.** No search, no default; a regular file, at most 256 MiB read (`replay::file_bytes`),
   text at most 32 MiB and a million requests at most (text is read into many times its size), in a form
   `capture::read` knows, else refused with the reason.
5. **Matching** is by the module asked (request ID and extended address byte) and the request's bytes; answers come in
   recorded order per request and start over at the end; the adapter's filters decide which senders show (the answer
   ID of a request to one module, the wide filter of a sweep's probe), and an answer a filter hid is still the next
   one. Long answers go out as ISO-TP frames, "response pending" as often as it was recorded (`Exchange::pending`).
   The link is set up as for listening, with the capture's own ID width for its protocol, so connecting uses up none
   of the recording. Nothing sleeps.

`--record FILE` (`replay::Recorder`, a `Link` around the link the command opened) keeps every request that went out
and what came back (a read the vehicle's record spared was answered from memory and is not on it, `Link::spared`), and writes it when the command ends as an adapter transcript (`capture::elm::transcript`). What
would lose a session is settled before the adapter opens (`replay::Destination::reserve`): only `icarus obd` and
`icarus record` take it; the folder must be there and writable, which is proved by making the file the session is
written into (its name not guessable, made only if absent, mode 0600); the file must not be there, or `--record-replace`
given; and the place must not be in a git working tree, since a recording is a vehicle's conversation. Ctrl+C is
caught once (`actuator::catch_interrupt_once`), so the command ends and the tape is written. The write is whole or
not at all, and without `--record-replace` it is a hard link or a rename that replaces nothing, so a file that
appeared meanwhile stays. Masking is `capture::mask_vins` and `mask_serials` and no more: it hides the identifiers
Icarus knows as identity, not everything that tells one vehicle from another, so a recording is private until read
through. The vehicle's record (`record.rs`) keeps only each answer's length (and an identity answer's checksum,
below), which is why a session could not be replayed from it.

`sim:replay=FILE` (`SimCar::replaying`) is the simulated vehicle, VIN and all, answering service 01 from a drive
recording through `drivelog::series`: a column is taken when it is one of the simulated engine's values, read by the
time gone by on a clock the caller gives (the computer's from `Target::open`, a counted one in the tests), an empty
cell or one that is not a number holding the last value, and encoded back to bytes by `j1979::Pid::encode`.

## A bench ECM, simulated (ICA-151)

`crates/icarus-obd/src/simecu.rs`, `--adapter sim:bench[:OPTION,...]`: a spare engine computer on a bench harness, for
trying the bench rules before a real one is on my bench. The rules it keeps:

1. **One place, every link.** It sits behind the simulated vehicle's module dispatch (`SimCar::bench`): the engine's
   addresses and OBD-II's broadcast go to it, so the simulated ELM327, `canlink::SimBus` and `passthru::SimPassThru`
   (and the OpenPort's and the Mongoose's stand-in cables) all reach it, and every safeguard above them runs
   unchanged.
2. **Only the engine computer on the bench.** The Main CPU answers on 7E0/7E8 and 700, a Sub CPU (fitted unless
   `nosub`) on 7E1/7E9 and 701, each with its own calibration ID and CVN; without a Sub CPU the Main CPU gives both.
   In the `bench` variant every other address is silent (7B0, 780, 7C0, 7C4, the gateway at 750), and a bus watch
   shows only the engine computer's own message (0 rpm), no other module and no other tool talking to it; the `vehicle`
   variant is the same engine computer in the simulated vehicle, its other modules answering as `sim` has them but for
   the transmission: its addresses (7E1/7E9, 701) are the Sub CPU's, or silent without one, and a bus watch there shows
   no other tool's requests to the engine computer. Icarus names 7E9 by its address, so the Sub CPU shows as the
   "transmission", its own module name (09 0A, "ECM2-EngineCtrlSub") beside it.
3. **Reads only.** A request that would change something is refused, never answered positively (`simecu::SERVICES`),
   checked in ISO 14229-1's order through the simulated vehicle's own `sim::iso_refusal` (an unknown service 11, a
   service kept to another session 7F, too short 13, an unknown sub-function 12, a wrong length 13). Then: another
   session 12 (it has none), clearing codes (14, and OBD-II's 04) and a reset (11) 22 (conditions not correct, as an
   engine computer answers when its conditions are not met), and security access, communication control, writing,
   output control, routines, the transfer services, writing memory and code setting 7F, service not supported in
   active session: that one is this simulation's choice, keeping every such service to a session it does not have,
   not a rule of the standard's. To a request sent to every module (7DF) the refusals 11, 12, 31, 7E and 7F are left
   unsaid, as ISO 14229-1 has it as I remember it (not checked against its text); OBD-II's 04 there is still refused
   22.
4. **What can be set**: the VIN (a made-up donor's, seventeen zero bytes, or seventeen bytes of FF; the last two read
   as no VIN), the two calibrations, the codes (B2799 and three open circuits by default; service 03 gives the P codes,
   the engine's own `19 02` every one), and the supply the adapter measures (13.5 V; sagging 0.3 V a reading from
   12.8 V; 16.4 V; or read at the connect and never again, so a write's own reading gets none).
5. **A bench session keeps nothing as a vehicle's fact**, by the rules a real bench ECU follows (ICA-222's bench make,
   rule 2 of a capture played back). The donor VIN is well-formed and names Toyota, so the Read-Only switch and a bench
   make treat it as any such VIN (a bench make is refused as needless, the VIN giving the make); but it is a
   stand-in's, so `garage::storable` names it no vehicle: no folder, no calibration, code or health history, no record,
   no module-data state beyond the run, no name, tires or Read-Only entry, no fuel log, experiment or gearing
   (`fuel::which_vehicle`, which `icarus fuel`, `logs experiment` and `garage gears`/`calibrations` ask, refuses every
   VIN that names no vehicle). A blank or unprintable VIN reads as none, so
   nothing is kept by VIN, and a bench make named for it is kept on the link, for that connection only. The adapter
   is never remembered (`port::stands_in`), and a drive recorded on it carries `# stand-in:` (`Link::stand_in`).
6. **Made up.** Its calibration IDs, CVNs, part numbers and donor VIN are invented; its addresses are OBD-II's and the
   simulated vehicle's own. Three of its codes are SAE J2012's own; B2799 is in the range J2012 leaves to the maker,
   and its meaning (the engine immobilizer system) is Toyota's.

The programming side is a separate made-up ECU (below), not in `sim:bench`. What a failed outside-tool task leaves behind is
here: `fault=sag|interrupted-read|eeprom|boot` (ICA-196), with `vin=truck` and `cal=other` beside them for ICA-195.

### The programming ECU (ICA-151)

`crates/icarus-obd/src/progecu.rs` (`ProgEcu`) is one made-up ECU to rehearse a whole programming session on. It compiles
only for the crate's tests or with the non-default `flash-sim` feature, as the write path does, so the installed Icarus has
none of it and no command, window or `icarus mcp` tool reaches it. The tests drive it over `canlink::SimBus` and
`passthru::SimPassThru` (`simtime::Timed`), and on a virtual clock.

1. **Generic and invented.** ISO 14229-1 from memory, no maker's sequence. The memory layout, the erase and check-memory
   routine IDs, the seed and key (`InventedKey`, replaceable through `KeyAlgorithm`), the part numbers and the image are
   made up.
2. **The session**: 10 03, 10 02 (only after 10 03 unless `extended_first` is off), 27, an erase, 34, the 36 blocks, 37,
   check-memory with the CRC-32 the calibration area should have, 11 01. After `51 01` it is silent for its reset time and
   comes back in the default session, locked, the transfer dropped. The memory is read back with 23 or 35. S3 of silence
   drops the session. The rev limiter in its own calibration is where its simulated engine cuts.
3. **Refusals** come from one place, in ISO 14229-1's order: 11, 7F, 33, 13, 12; then what the service itself checks (7E,
   22, 24, 31, 35, 36, 37, 70, 72, 73, 93, 14). A download longer than the whole memory is refused 70 with nothing
   allocated. Three wrong keys lock it out for a time a reset does not shorten.
4. **A repeated block counter** is answered again and written once (`Repeat::AnswerAgain`, ISO 14229-1's rule as I remember
   it: its text is not public, and AUTOSAR's public specification only points to it). `Repeat::Refuse` answers 73 instead.
   `flash.rs` works with both because it never sends a block twice: a write whose answer was lost ends, and `recover`
   erases and starts over.
5. **Boot mode.** An erase sets "programming incomplete", cleared only by a passing check-memory. A reset or a power-up with
   it set, or with a wrong checksum in the image, comes up answering only 10, 11, 27, 31, 34, 36, 37 and 3E.
6. **The protected area** stands for immobilizer data. A calibration write or a calibration-area restore cannot read, erase
   or write it. It is read only for a whole-module backup, and written only by a whole restore: `Grant::whole_restore` asks
   for the restore gate's own "go" (ICA-157) for the ECU the backup came from or a same-part replacement, and a byte that
   differs from the backup's is refused. The boot area is never written.
7. **Faults** are one-shot switches (`Fault`): power lost in a block or in an erase, the link dropped after a block, an
   erase that is pending for ever or goes silent, a voltage dip, a supply sagging below 11.8 V, a wrong identity, a flipped
   bit, a corrupt read, a 72 on one block, and a bench read cut short. The states of a failed bench task (ICA-196) are
   `simecu`'s own.
8. **My own image** (`ProgEcu::load`): an image file and its checksum description (checksum.rs's TOML), both named by path,
   with the layout given beside them. The files are only read and stay outside the repository.
9. **The write path rehearsed on it** (ICA-267, `flash/tests/prog.rs`): a calibration write, a rollback and a recovery
   through `flash.rs`, each fault at the first, middle and last request it can act on, with both answers to a repeated
   counter. Every one ends with the ECU running on an image read back whole, the new one or the stock one. What differs
   between the made-up ECUs is a `flash::Module`. The rehearsal changed the flow in five places:
   - A rollback opens a new session first: a refused block leaves its transfer open, and the ECU erases nothing then.
   - The module's own check can say "failed" in a positive answer, so its result is read.
   - After a write the module is reset and has to start before the write counts. Reading back comes after that, because
     a boot loader need not have a read service.
   - `recover` resets the module first, and does not call it fine while the action log's last erase of it has no good
     end: after a pulled cable it goes on running, and reporting its identity, with half a calibration in it.
   - A block is as long as the module's answer to 34 allows.

## Checking a bench ECM (ICA-193)

`crates/icarus-obd/src/bench.rs`, `icarus bench check --adapter A`: a look at a spare engine computer on a bench harness
before any work on it. It is read-only by construction, each part in code:

1. **Its own allow-list** (`bench::allowed`), which also asks `uds::check_read_only` and `lock::changes_vehicle`:
   service 01's support bit maps (00, 20 ... E0) and PIDs 01, 0C, 0D and 42; 03, 07 and 0A; service 09's 00, 02, 04,
   06 and 0A; tester present 3E 00 and 3E 01 (`uds::present`); and 22 with the identifiers of `uds::IDENTITY`. Only to
   the addresses it asks (`bench::ASKED`: 7E0, 7E1, 701 and the four below), or to every module at once. A test walks
   every request of one or two bytes and every 22 identifier through it.
2. **A floor of its own** (`BenchLink`): a request `lock::changes_vehicle` names is refused before the allow-list is
   asked, whatever `read-only.toml` says and whatever VIN the ECM gives; a hand-back (10 01, 2F .. .. 00) is not on the
   list either. It sits on top of ICA-192's session floor, which the command holds for the run.
3. **The adapter** named with `--adapter` on the line (`bench::target`): ICARUS_ADAPTER and the remembered adapter are
   never asked. Bluetooth and Wi-Fi are refused by kind, a serial port that is not a cable on USB (a pty, a link to an
   `rfcomm` port, a built-in port; rule 5's `Target::wired`) by where it leads, and every link but an ELM327 or STN
   adapter (or the simulated one) by kind, all before anything is opened. A drive being recorded (the recording lock)
   means an adapter is on a vehicle, and refuses the check too.
4. **My confirmations**, asked at the start and typed (`bench::Answers::ask`): the ECM's BOOT pin unconnected, the
   harness checked against the service information, the bench supply's current limit in amps, the vehicle's own port
   empty and every Bluetooth adapter off, the ECM out of any vehicle, and the part number on its label. Each "yes" must
   be typed; an empty line or the end of the input refuses. A meter's reading and the supply's current draw may be
   typed too.
5. **The protocol** tried, not set (`Elm::bench_protocol`: `ATTP6`, never `ATSP6`). The ELM327 data sheet (ELM327DSI,
   "TP h" and "M0 and M1"): TP h is SP h except that the protocol "is not immediately saved in internal EEPROM memory";
   but "if the memory function is enabled (AT M1), and this new protocol that you are trying is found to be valid, that
   protocol will then be stored in memory as the new default", and the memory function's default is pin 5's level at
   power-up. So `ATTP6` writes nothing at once, and an adapter with its memory function on may still store protocol 6;
   Icarus does not change that setting here. The adapter must take `ATTP6` and then answer `ATDPN` with `6` (a search's
   `A6` or any other is refused). It is checked once, after a serial adapter's speed is found with the adapter only set
   up (`elm::bench_serial`), so a refusal ends the check: no other speed is tried and the adapter is not reset again.
   Nothing goes onto the bus before it. The simulated adapter answers `ATDPN` as a real one does: the number alone
   after `ATTP6`, `A` first when the automatic search chose the protocol (also once it has found it).
6. **The supply** (`bench::supply`): ten fresh `ATRV` readings a second apart (the clock is the caller's: the tests
   count the waits), each inside a window and spreading less than a limit I set (`--volts`, `--spread`; the defaults,
   12.5-14.5 V and under 0.2 V, are Icarus's own, from no source, and said so). A reading that does not come fails, as
   does one outside the window or readings that spread too far. It is shown as the supply, not a battery's charge.
7. **A bench, not a vehicle**: a presence check at 7B0, 780, 7C0 and 7C4 (a vehicle's other modules); the first that
   answers ends the check, "this is a vehicle, not a bench", with nothing more sent. Then the
   engine computer must answer at 7E0. A Sub CPU answering (7E9, or 709 for 701) is recorded, not failed. Toyota's
   gateway (750) is not asked: it answers only a request carrying a module's address byte, which the check never sends
   (`BenchLink` refuses one), so a plain presence check there proves nothing; detection rests on the four above.
8. **What it reads** (`bench::Baseline`, kept as ICA-194 below has it): every calibration ID and CVN each CPU gives, its
   name, the PIDs its bit maps offer and the info types 09 00 lists, the VIN masked (`vin::masked`), the identity
   values (22 F187 on, the VIN's masked), engine and road speed (both must read 0), PID 42 beside the adapter's average, the stored, pending and permanent codes and each CPU's monitors (recorded, never
   cleared), and, for information, this computer's charger and battery from `/sys/class/power_supply`
   (`bench::laptop_power_in`, tested on made-up trees; a test build reads no real one).

Tests run it on `sim:bench` behind a rigged adapter that logs every command: every request that reached the adapter is
on the allow-list and a read, no clear, no `ATSP` but `ATSP0` (of which there is none); the floor refuses 10, 11, 14,
04, 27, 28, 2E, 2F, 31, 34-37, 3B, 3D, 23 and A8 with nothing sent, with the Read-Only list empty or naming the donor
VIN and with a donor or blank VIN; no adapter, Bluetooth, Wi-Fi, a pty and links to one or to an `rfcomm` port are
refused before anything is opened; `ATDPN` other than `6`, a supply unreadable, out of its window or unsteady, and the
`vehicle` variant each fail; the Sub CPU is recorded and both calibration IDs are in the baseline.

## Bench storage (ICA-194)

What a bench ECM answers is never a vehicle's, and never lands in the garage under its donor's VIN:

1. **Baselines under a label.** `icarus bench check LABEL` keeps its baseline in
   `~/Documents/Icarus/Bench/<label>/baseline-<UTC>.toml` (`bench::save_in`), never over another (a second of the same
   second gets `-2`), its first lines the SHA-256 of everything after its own line (`bench::seal`; `bench::unseal` and
   `icarus bench list` say when a file no longer matches it). The label is checked before anything is opened
   (`bench::label_ok`: 1 to 64 letters, digits, spaces, `-`, `_` and `.`, no `/`, no `..`, not starting or ending with a
   dot or a space), so the folder is always inside `Bench`. A label that reads as a VIN (seventeen letters and digits,
   both among them) is refused, so the donor's VIN never names the folder, and so is one that differs from a folder
   already there only by case (`bench::label_free_in`): a file system that ignores case would make the two one folder.
   A guest session shows the baseline and keeps none.
2. **The action log** gets one line a baseline, `bench-baseline (reads only, not a bench write): ...` with the label, the
   file's name and the start of its SHA-256, never the VIN. It says the check wrote nothing: a rule that asks for a
   write made on the bench first must look for its own line, and may never take this one for it.
3. **A bench session** (`--bench LABEL` on any `icarus obd` command, `bench::hold`; `icarus bench check` is one too)
   holds ICA-192's floor for the run and keeps nothing by VIN: `garage::storable` names no VIN a vehicle while it is on
   and `garage::keeps` keeps nothing for the simulated vehicle either, so no vehicle folder, record (`record::path`),
   code history, calibration history, health history, module-data state (`moddata::state_path`), name, tires or
   Read-Only entry is written, and nothing is sent to NHTSA (`nhtsa`'s fetch refuses). What the command prints (`obd
   info`, `codes`, `scan`, `module` and `module --discover`; the command line's `say!`) is kept as
   `<command>-<UTC>.txt` under the label's folder (`bench::keep_output`); other `obd` commands' printed output is not
   kept there. Its logs (`garage::logs_dir`) and a report saved without `--out` go there too. Every VIN it prints or
   keeps is masked (`bench::mask_vins`: each run of seventeen letters and digits, a letter and a digit among them, as
   `vin::masked` shows it): the `say!` lines, the kept files, the report (`report::save`) and the scan's note. `obd
   codes` offers a garage entry (`icarus garage VIN "..."`) only for a VIN `garage::storable` names a vehicle, in a
   session or not, so never for a bench ECM's donor VIN.
4. **Compare** (`icarus bench compare A B`, `bench::compare`; each a label, for its newest, or a file when it has a
   `/` in it or ends in `.toml`, never a file of a label's name in the current folder, `bench::find_in`): a
   module whose calibration ID or CVN changed is flagged "reprogrammed", the codes added and removed are listed by kind,
   and the supply's drift and the current draw I typed in are said.
5. **Not offered to a model**: `icarus mcp` has no bench tool, and a test fails if a tool's name or description
   mentions the bench.

Tests: a check on `sim:bench` through the command leaves no `Vehicles` folder and one sealed baseline under the label,
with one "bench-baseline" line and no VIN in the action log; `obd info`, `codes`, `scan` and `module` with `--bench`
write under the label and never `Vehicles`; on the simulated vehicle, whose code history and record are kept in the
state folder without `--bench`, a bench session keeps neither; in the library, a well-formed VIN (as a real donor's is)
names no vehicle in a bench session, so the garage, the record, the calibration and module-data state, the Read-Only
list and NHTSA all refuse it; compare on two baselines flags a changed CVN as reprogrammed and lists the codes added
and removed; the floor holds (`obd clear --bench` refused before the adapter opens). After `obd info`, `codes`, `scan`,
`module` and `report` in a bench session on the donor VIN, neither what they printed nor any file under the label holds
that VIN whole, and `obd codes` offers no garage entry for it (it still does for the simulated vehicle's); labels that
end with a dot, read as a VIN or differ from a folder only by case are refused, and a bare word given to compare is a
label, never a file.

## Discovery reads (ICA-125)

`crates/icarus-obd/src/discover.rs`: four cheap reads that say what a module has, once it is known what the module
is. `icarus obd module ID --discover` makes the three that go to one module, and `icarus obd info` shows the fourth.

| Read | To | What it gives |
| --- | --- | --- |
| `09 00` | every OBD-II module at once, as all of service 09 | the info types each module offers (`j1979::info_types`) |
| `19 0A` | one UDS module | every code it can set, and the status bits it supports (`uds::supported_dtcs`) |
| `22 F180` to `22 F1FF` | one module, one identifier a request | its identification block, without the VIN's identifier (F190), its serial number's (F18C) and the repair shop's two (F198, F19A) |
| `21 00`, then each map the one before lists, to `21 E0` | one module of a make that keeps such maps | bit maps of its local identifiers, then up to 16 neighbors the maps leave out |

The rules it keeps:

1. **An allow-list of its own, default-deny, and the only way out** (`discover::allowed`). Every request of the
   module goes through one link (`Allowed`) that passes on only what the list names, and only to the destination the
   call was vetted for (the same request ID, answer ID and address byte, or every module), so a request that is not
   on the list, or one to another module, cannot be sent from there, whichever function asks. The list is the table
   above byte for byte: `09 00` and nothing else of service 09; `19 0A` and no other sub-function of 19; `21` with one
   byte; `22` with one identifier from F180 to F1FF but F18C, F190, F198 and F19A. Each is a request
   `lock::changes_vehicle` already counts as a read, and the list asks that and `uds::check_read_only` again, so it
   can grow by reads only. No session change, security access, write, output control, routine, memory read, transfer
   or tester present is on it.
2. **Only a module that is known, and outside the kinds kept to identity** (`Vehicle::kept_to_identity`, asked before
   anything is sent, with no list of modules of its own). Known means the make's profile (built in, or my file for
   the make) names the address, or the module's file in the vehicle's module-data set gives it a kind. The fence has
   no maker's addresses built in and module data's caution about unknown modules holds only where a make's profile
   names no airbag module, so without this an immobilizer at an address nothing names would have been read like any
   module: an unnamed address is sent nothing by these reads on any make, and the reason says how to name it. Kept
   to identity besides: an airbag or occupant module, an immobilizer, smart-key or certification module (module
   data's gates and the fence, a 29-bit airbag address and a key module's answer ID included), a module that calls
   itself any of those in the identity values just read from it (`actuator::airbag_name`, `fence::Kind::of`), and a
   module of unknown kind where module data's caution holds. A request ID that a profile or the fence has a module
   behind by an address byte is refused without one: such a request is heard by every module behind the gateway.
   These rules know a module by what my files and the module itself say: one a profile names wrongly is asked as
   what the profile says.
3. **The gates of two makes when two are named** (`Vehicle::also`, `asbuilt::plan_under`). `--make` names the make
   where the VIN gives none. Beside a VIN that gives one it replaces nothing: both makes' gates hold, the stricter
   wins, and the command says so, for `obd module --discover` and `obd asbuilt` alike. A name typed by hand can add a
   refusal and never lift one.
4. **Per read**, module data's gates again (`Vehicle::plan`): a chassis or driver-assist module gets `19 0A` (one
   request, as its code read is) and has its identification block and local identifiers read only by what its own
   module-data file lists (`Gates::sweep`, ICA-100). The request ID must be one module's. A module is reached as
   module data reaches one: 11-bit CAN on the main bus, behind a gateway by its address byte; a 29-bit ID, K-line
   and a second bus are refused with that reason.
5. **Paced and bounded** by the caller's `moddata::Pacer`: its least gap after every answer (the first request that
   long after whatever the caller read just before, `Pacer::begin`), a busy module slowed, nothing more once reading
   must stop or the module left three reads in a row unanswered. One read is one request, and a second when the
   module refuses in a way that would be kept: as in module data, a refusal names no identifier and could be a late
   answer to the read before, so it is believed only when it comes again. The few more that `uds` sends by itself (a
   module still working on its answer, a late answer) come out of a spare of 16 a call, counted where the requests
   leave. One module is sent at most 8 requests for its codes, 264 for its identification block (124 identifiers),
   64 for its local identifiers (8 maps and 16 neighbors): 336 by `discover::module`. The identifiers the identity
   read has just asked (F187 and its like, `uds::Scanned::answers`) are not asked again: the block shows what that
   read brought (ICA-230). It counts with the pacer as a read's answer would, so three of them unanswered in a row end
   the module's reads; and a refusal that would be kept is confirmed by one request, as the block's own refusals are
   by their second.
6. **A refusal is a result.** Not there (11, 12, 31), there but locked (33, with no security access after it, which
   the list could not send), refused for now (the rest). A read ends early with what it has when the module is
   still busy after four tries (the reads of that module that would follow are then not started), when it refuses
   the service itself, or when it refuses three reads in a row the same way for now.
7. **No map is guessed, and the neighbors are few and explained.** A map is asked only when the map before lists it
   (`21 00` starts the walk), so eight at most. Beyond the maps only the neighbors of what they list are asked
   (`discover::neighbors`): the identifier just before and just after each listed one, where no map lists it and it
   is not a map's own identifier; the first 16. The maps are a module's own account and need not be a whole one, and
   makers number related values in runs, so a run's edge and a gap of one are where an unlisted identifier is
   likeliest.
8. **The maps are walked only where the make keeps them** (`local_id_maps = true` in the make's profile; the Toyota
   profile has it). Elsewhere four bytes at local identifier 00 mean something else, so the local identifiers are not
   read and the reason says so. The numbering is as I understand Toyota's maps (I have opened no document of
   Toyota's for it, and Icarus has not checked it on a vehicle): the one OBD-II's PID maps use, the top bit of the
   first byte the identifier after the map's own, the lowest bit of the fourth byte the next map
   (`discover::local_map` works a made-up example by hand). Each map's own bytes are shown beside what was made of
   them. The service 09 info types, `19 0A`'s layout and what F198 and F19A hold are SAE J1979's and ISO 14229-1's as
   I know them, from memory and not from the standards' texts; each doc comment says so.
9. **What names the vehicle.** The four identifiers left out of the block are the ones the standard gives to the VIN,
   the module's serial number and the repair shop. The rest of the block is the maker's and the supplier's to fill,
   and a value there can still identify the vehicle. A VIN in a value (the vehicle's own, or any run of 17 or more
   VIN characters, `capture::mask_vin_runs`: the rule a `--record` session masks by) is masked in the result;
   anything else is shown to me as read.
10. **Nothing is kept by these reads themselves.** Results go back to the caller. What each request did reaches the
    vehicle's record as any module read's does (an answer's length, a refusal's code), under that record's rules: not
    for a guest's vehicle, a replayed capture or a blank VIN.

Two things under these reads were put right with them. A `--record` session held the reads the vehicle's record
spares (ICA-71: a refusal answered from memory, nothing sent) as if they had been asked; a link now says how many it
spared (`Link::spared`) and the recorder leaves those out. And the pacer knew a module by its request ID alone, so
the modules behind one gateway shared each other's silence, slowdown and refusals; it now tells them apart by the
address byte too (`moddata::Key`), for module data and for these reads. The vehicle's `module-data.toml` keeps the
same key (ICA-228): each entry, and each value checked, carries the module's address byte (`ext`) where it has one, so
one module's refusal behind a gateway is not spared another; a file written before reads as it did, every entry a
module without one. The entries with an address byte are written to `module-data-gateway.toml` beside it
(`moddata::GATEWAY_FILE`), each file whole or not at all: an older build reads the main file refusing any field it
does not know, so an `ext` there would cost a rolled-back build all of the vehicle's module data. A recording rests a
busy module by its address byte too.

### The identifier sweep (ICA-126)

`crates/icarus-obd/src/discover/sweep.rs`: Icarus finds a module's identifiers itself. `icarus obd discover [MODULE]` walks
the bit maps (21 00, 20...) and the local identifiers they list, then the data identifiers (22) by priority (high bytes 01,
10-16, 1A-1F, 20, 23, 28, 2A-2B first, then the rest); `icarus obd find MODULE` asks 21 01 to 21 FF. Reads only, one module
at a time, through discovery's allow-list (`allowed(To::Swept, ..)`: ICA-125's reads, and `22` of any identifier but
FA00-FAFF, F200-F3FF, the VIN, the serial number and the shop's two), the pacer (50 ms or more) and the vehicle's record.
There is no opt-in: a module that is not listed, an airbag or occupant module, an immobilizer, smart-key or certification
module and a chassis or driver-assist module get identity reads only (`uds::IDENTITY` but the VIN). Listed means the profile
names it or the module-data set chosen for the vehicle gives its file a kind outside the fenced kinds.
Conditions: voltage from the link, else PID 42, stopping below 12.2 V; past 15 minutes a maintainer I attest (`--charger`,
logged), and with no voltage reading at all a charger I attest allows 15 minutes and none means it does not start; it pauses
while road speed is above 0 or unreadable; it ends on a module that goes silent or whose identity changed, and everything ends
on a trouble code that is new since it began (read before, every 20 requests, and after), Ctrl+C, or the session's 30-minute
cap. It never clears a code. Each identifier that answers is an unnamed placeholder in the set `found-MAKE` of my library
(under Bench/LABEL in a bench session), a refusal reaches the vehicle's record, a 33 is kept as "exists, locked", and a
second run goes on from the record. Only I start it; it is never an `icarus mcp` tool. `--range 1F00-1FFF` limits the
data identifiers. Along with it, the sweep asks a refusal that names no identifier once more only after a silence, a
timeout or a failed answer (or with no answer yet from the module), since only those can be followed by a late answer;
after a real answer it is the module's own and is believed at once. Module data's `fetch_request` keeps asking every time.
The bit maps are read again on a run that resumes (the record keeps no bytes), so the identifiers they list are rebuilt;
a refusal for now (conditions not correct, an incorrect length) is asked again on the next run, only a lasting one is not.
The conditions (voltage, codes, road speed 0) are checked before the first module's identity read, identity-only modules
included.

### Labels for found identifiers (ICA-129)

`crates/icarus-obd/src/labels.rs`, called by two commands. `icarus obd checklist` prints the steps, and with `--step N
--speed MPH [--who driver|passenger|afterward] [--at SECONDS]` enters a mark through `Checklist::enter`: locked (refused)
while the speed is above 0 or not given, a passenger may mark a drive step, and a shift or the door only a standing vehicle;
`--who afterward` adds one from the timeline. `icarus obd dbc [FILE] [--reads RUN] [--frames CAPTURE] [--store NAME]` loads
a DBC file and counts what it names, labels each unnamed byte of a run kept by `obd suggest` (`label_reads`: features,
scaling guesses, `propose`) and maps a candump or ASC capture's broadcast frames (`map_frames`, by the DBC's names where it
has them); every result is shown with its evidence and stored unverified (`store_in`). Nothing is written into a vehicle's
profile, and nothing is sent to a vehicle.

Confirming one is a step I type. `icarus data proposals` lists what is kept, numbered, each with the module-data set its
reads were made with (a later run keeps the numbers: the same proposal for the same set is replaced where it stands), and
`icarus data confirm SET N --name TEXT` writes number N into that set: the name typed is the confirmation, and there is no
default. The value is added to the request its bytes answer, with the proposal's bytes and scaling (`labels::layout`), and
checked and written as every naming is (`write_module`). Nothing compares it with the vehicle: it stays "not checked" until
I have seen it match a gauge or the app and mark it so (`icarus obd data --check`). Its ID is one that no other set has for
the module, nor any vehicle's checks: a check made before `module-data-checks.toml` was kept goes by the module and the ID
alone (one made since stands only for the value's name, request, bytes and scaling then: `moddata::made_on`). Refused, with nothing written: a
broadcast frame's proposal (nothing asks for it, so it belongs in no set), one read with another set of mine (it may be
another vehicle's), bytes a named value covers already (so confirming twice adds nothing, and one whose value is gone can be
confirmed again), and a set whose files are not Icarus's own (`capture::made_here`: a capture's, an adapter transcript's or
the identifier sweep's are; a database's or a hand-written one's are not). A proposals file that cannot be read is left as it
is, since it may hold confirmed ones.

What I name, lay out or confirm in a set Icarus made is mine, and stays: importing the capture again keeps those values
(`moddata::keep_named`), a file I wrote comments in is kept beside the new one (`7E0.toml.before-1`), and so is one that
cannot be read when an import writes the set anew (`moddata::write_set`). A sweep whose set cannot be read whole says so
before it asks anything. A sweep's set is one per make (`found-toyota`), so for two vehicles of a make its name does not tell
whose reads they were.

The design is: an identifier the sweep found needs a label without another tool. On top of typed marks
(`obd suggest`, ICA-89) and rules-first naming at r >= 0.98 (`naming.rs`, ICA-7) it adds per-field features (how often a
field changes, only rising or falling, a counter by a fixed step that wraps, zero while the engine is off, the lag at which it
follows a standard value), scaling guesses checked against the standard values (x-40 as degrees C or F, rpm as x/4, km/h or
mph against 0D, volts against 42, x/2.55 as percent, kPa or psi), a fixed checklist for marks (`icarus obd checklist`:
P-R-N-D with a foot on the brake, the parking brake set and the wheels chocked; during a short drive a passenger enters
marks or they are added afterward from the timeline; `Checklist::enter` locks while speed is above 0 or cannot be read), and
passive mapping of broadcast frames, with a DBC file I downloaded myself (`icarus obd dbc FILE`: opendbc's Toyota file): read
at runtime from my own copy only, outside any repository, after its license is checked (whole SPDX identifiers; a license
file counts only in its own folder or up to the project's root and only when it names opendbc), never bundled. Every result is a
proposal with its evidence, marked "unverified", kept in the state folder (`~/.local/state/icarus/proposals`), never in the
repository or a vehicle profile; one made from a DBC names the file's name and SHA-256, never its folder, as its source. It stays unverified until I confirm it; confirming in the window (ICA-73) and Norn's ranking of the
ambiguous ones (ICA-72) are not built yet. Nothing there sends a request.

The simulated vehicle answers all four reads with made-up content: each module's info types, the codes each UDS
module can set, more identification values at the cluster (one holding the VIN, one behind security access), and at
the engine a chain of bit maps from 00 to C0, each listed by the one before, an identifier that answers though no
map lists it and one that is locked.

## Suggested names for unknown bytes (ICA-7, ICA-89, ICA-128)

`crates/icarus-obd/src/naming.rs`, `icarus obd suggest`. The rules it keeps:

1. **It sends nothing new.** A live run reads the standard values (service 01) and the set's own requests through module
   data's gates and pacer (`moddata::fetch_request`), as `icarus obd data` does; `--from` opens no adapter at all.
2. **A suggestion stays a suggestion.** Nothing becomes a named value in a set until I name it (`icarus data name`).
   Every suggestion says the way its bytes were read (`u8`, `s8`, `u16`/`s16` high or low byte first), its evidence
   (r and reads, or the J1979 scaling and its median error) and how strong it is; a per-cylinder set is "guessed",
   never asserted. The J1979 scalings tried are written from memory of the standard as generally known, not from a copy
   of it, and the code says so.
3. **Movement within a run, never between runs.** Every run's own means are taken out of both the field and the value
   before r and the scale are worked out, and a value's movement (10th to 90th percentile, median absolute deviation)
   is measured within each run: a byte steady at one number one day and another the next, beside coolant steady at one
   temperature one day and another the next, follows nothing. Nothing is drawn between two reads more than 3 s apart.
4. **Evidence before a match.** A value that moved less than its unit's minimum between its 10th and 90th percentile
   (600 rpm, 15 km/h, 6 °C, 15 kPa) is not matched by correlation and is said so, whatever a scaling finds. A scaling
   is tried only against the PIDs it belongs to (a test holds each to `j1979::pid`'s decoder), and matches only when the
   scaled field follows the value within each run (r 0.9 or more), changes when it changes, and is off by at most half a
   step (or 2 % of its range) and at most half the value's median absolute deviation, which must itself be over that
   tolerance: noise sitting at a value that hardly moves is not evidence. A pair is taken over a byte inside it only
   when it leaves less than half of the byte's error unexplained, so a value's byte beside a noisy one is not read as a
   pair.
5. **Sets agree, or are none.** Neighboring fields are counted at their own width (a pair every two bytes, from either
   start), each following one value the same way with r 0.9 or more, their fitted scales within 10 % of their median and
   their offsets no further apart than the value moves within a run. A field that follows another value closely (r 0.98
   or more, better than here) is never taken into a set. A set is 4, 6, 8, 10 or 12 fields: a run of seven or more
   gives its best stretch of the longest such length, and a run of three or five gives none, so a three- or
   five-cylinder engine gets no set.
6. **The vehicle's files.** A live run's timed reads go into the vehicle's Logs folder under the per-vehicle rules
   (`garage::no_vehicle`: none for the simulated vehicle, a replayed capture or a blank VIN; none in a guest session,
   `guest::writes` asked by the writer), as a new file written whole (a hidden file linked to its name, which replaces
   nothing), named `.txt` so the Logs page never takes it for a drive. Identity reads (`1A`, `22 F180`-`F1FF`: the VIN,
   serial and part numbers) are neither read for a comparison nor kept nor taken from a file, and a VIN-like run in any
   other answer is masked first.
7. **`--from` reads only what it is given**: each file named, a regular file of 32 MiB at most, as text, in the
   transcript's columns (a file of timed reads, or a capture's transcript CSV); an answer longer than ISO-TP's 4095
   bytes, or a line it cannot read, is counted and passed over, never a panic, and a named span starting past byte 4095
   is dropped. Only an answer's first 128 bytes are compared, one field at a time, so memory stays bounded.

## A definition's sidecar and recipe files (ICA-139)

`crates/icarus-core/src/sidecar.rs`: the schema for the small files that belong to one definition file (an `.xdf`, a
checksum description), with its reader and writer: a sidecar (`kind = "sidecar"`) for what belongs to the
definition itself, a recipe (`kind = "recipe"`) for the family of ECUs the definition is for. The rules it keeps:

1. **Versioned.** Every file starts with its `format_version` (1, or 2 since ICA-138). A file of a newer version is
   refused with the reason (written by a newer Icarus, nothing in it read), before anything else in it is looked at. A
   file is written as the lowest version that holds it, so one without favorites is still version 1.
2. **Keyed to the definition's bytes.** `definition_sha256` is the SHA-256 of the definition file (lowercase hex). A
   file whose hash is not the definition's is refused as another definition's, so a sidecar is never read for a
   definition that was edited or replaced since it was written.
3. **Every key known.** Version 1 has `format_version`, `kind` (`"sidecar"` or `"recipe"`), `definition_sha256` and an
   optional `note`; version 2 adds an optional `favorites`, the maps I marked on the Maps page (ICA-138), each a table
   of the definition's own `id` where it gives one and the map's `title` (`{ id = 1, title = "Spark" }`, or `{ title =
   "Spark" }`); any other key, a key of a favorite other than these two, or `favorites` in a version 1 file or in a
   recipe, is refused by name.
4. **Where it lives.** Beside the definition (`<file>.sidecar.toml`, `<file>.recipe.toml`), or, when the definition's
   folder cannot be written to, in my config folder under `definitions/<sha256>/` (`~/.config/icarus/definitions/`),
   which is read when there is none beside it. The caller passes the config folder, as `icarus-obd` finds it.
5. **Never lost.** A file is written whole or not at all: into a new file beside it, flushed to the disk with its
   folder, renamed over it and the folder flushed again; the new file is taken away on any error. One that is there and
   does not read is left as it is and the write refused, and so is another definition's in a folder that can be written
   to (it is mine to move), and a write to the config folder while this definition's file beside it in a read-only
   folder would hide it.
6. **A stale file does not hide a good one.** Another definition's file beside a definition in a read-only folder
   cannot be moved or replaced, so it is passed over, and said (`Loaded::passed_over`): the write goes to the config
   folder and the read takes it from there.

### Guard rails between a definition's limits and a save (ICA-135, ICA-140)

- **Emissions-classified tables (ICA-135, my decision: the editor stays general).** `crates/icarus-core/src/emissions.rs`
  holds, per image (by the SHA-256 of its bytes), the byte ranges of every element a loaded definition marks as
  emissions equipment or monitoring: by title, description and category (an A2L FUNCTION is one) with a list of words held
  in code (EGR, DPF, particulate, catalyst, monitor, readiness, MIL, DTC, code enable, evap, secondary air). A class is only
  ever added: a re-export that drops the category, a rename, a sidecar or a changed category never removes it. It covers
  every byte the element reads, so a table that shares an axis, a paste and a block edit over those bytes are found by the
  bytes they change. It catches only what something has classified. An edit that touches those bytes shows a plain-words
  warning before it is saved and is logged (the version file's `emissions` ranges, and the action log; the command's
  `set` and `version` paths log and print the Review too); nothing stops it, and there is no delete recipe, preset or
  one-click feature, ever. Tasks and recipes refuse such tables in code (`tasks::refuse`, ICA-144, with its tests). The ranges are also appended to
  `emissions-held.txt` in the config folder (per image hash, merged on load, 1 MiB cap), so the class outlives the
  process; in memory at most 256 images are held. Words are matched after splitting camelCase (`KfEgrDuty`).
- **Sidecar version 3 (ICA-140).** `maps = [{ title = "Spark", soft_min, soft_max, level, live, does, raise, lower,
  usual }]` (by `id` where the definition gives one): a warning band that needs a typed reason to cross (the reason is
  kept in the version file's note; the hard limits still hold whatever the sidecar says), a sub-level inside Tuning
  (`guided`: a verified recipe and a band exist; `expert`: everything else and untagged maps), the live value that traces
  the map and plain-word help. A sidecar only narrows (`guard::check_sidecar`): a band outside the hard limits or a level
  lower than the map's base refuses the sidecar's map notes whole, said on the page.
- **Verified by hash.** A definition's limits are untrusted until I verify it (Review's button); the mark is kept in my
  config folder under `definitions/<sha256>/verified`, never in a file that travels with the definition. Review says
  so for an unverified one; no Task uses it.
- **Review.** A save for a module (checksums known) is possible only after the Review has been shown for the edits as
  they are: every changed map, old to new and percent (`review::build`, from `Rom::changes`), emissions-classified maps
  marked, changed cells that stick out from their neighbors named (`review::odd_cells`, ICA-281: outside the neighbors'
  range by more than twice that range and a twentieth of the map's), a note kept in the version file with the Review's lines. The Review is built once per change of the edits (not
  every frame). A soft-limit reason is used up by the edit it covered; crossings are worked out again from the image after
  any change (hex edit, undo, redo), so one whose bytes were put back is dropped and one made outside the cell box says
  no reason was typed. "Shown" means on screen for a frame at least.
- **The command (ICA-257).** `icarus set` and `icarus version new|image` print the same Review before a save and read the
  definition's verified mark by its file's hash, so they say whether it was verified. A save that changes
  emissions-classified bytes needs `--reason TEXT` or `--emissions-ok`; one that crosses a sidecar's soft limit needs
  `--reason TEXT` (the flag does not stand in). Refused saves write nothing; the reason goes in the action log and the
  version's note (for emissions too). A limits file that is there but does not read, or widens a limit, refuses the save
  (the limits were not checked). The window's rev-limiter wizard (ICA-259) keeps its Review in the version and logs the
  save; the Tasks page reads the vehicle's calibration IDs once per connection, and a check before a flash ends with a
  note when the connection is replaced or lost.

## OBD on UDS (ICA-188)

`crates/icarus-obd/src/j1979_2.rs`: a vehicle whose emissions-related modules answer SAE J1979-2 (ISO 27145) in place
of OBD-II's own services. The rules it keeps:

1. **Looked for only by the commands that read it, and only where OBD-II finds nothing.** `icarus obd info`, `codes`
   and `live` connect with `Search::AlsoUds` (`Elm::connect_or_uds`, `elm::connect_target_as`); every other
   connection (the window, the recorder and its tries again, `icarus mcp`, reports, the rest of `icarus obd`) searches
   with `01 00` alone, as before, sends nothing more, and where it finds no vehicle says that a newer vehicle on OBD
   over UDS answers those three commands (`elm::UDS_HINT`), so no reader of OBD-II's services alone takes such a
   vehicle's silence for "no codes". With `AlsoUds`, only when the search ends in no data or "UNABLE TO CONNECT", and
   saw no errors on the bus (an `ERR..`, `BUS ERROR` or `CAN ERROR` line: the bus may run at another rate, and nothing
   is then tried at 500 kbit/s, which is said), `22 F400` is asked on protocol 6 (CAN, 11-bit, 500 kbit/s) and then 7
   (29-bit). Each protocol is only tried (`ATTP`): `ATSP` with a protocol writes it into the adapter's memory as its
   default at once (the ELM327 data sheet), which every try would wear and other programs would find. `ATTP` makes no
   write of its own, but with the adapter's memory function on (`AT M1`, or its pin 5 high at power-up) a tried
   protocol found valid is stored as the new default all the same (the data sheet's "TP h" and "M0 and M1"). Icarus
   never sends `ATM0` or `ATM1` (`elm::MEMORY_COMMANDS`): the ELM327 data sheet makes the setting last until a reset,
   but the OBDLink reference (FRPM) does not say whether an OBDLink keeps it. A positive answer is
   confirmed by asking `01 00` again on that protocol: answered now (a module still starting at the first search), the
   vehicle is an OBD-II one on that protocol; still no data, `Link::obd_on_uds` is turned on for the connection. Any
   error on the way counts as not found; with nothing found the search is set back (`ATSP0`, which since the ELM327's
   v1.3 writes nothing itself; with memory on, the protocol its search finds later is stored, the search kept on),
   asked again once when the adapter does not take it (a "STOPPED" after a late answer), and the error is the one the
   search gave (and says so when the adapter never took it back). Only the ELM327 link finds out; the CAN interface,
   J2534 and replay links read OBD-II's own services.
2. **Reads only.** Every request goes through `j1979_2::ask`, which puts it to `uds::check_read_only` and
   `lock::changes_vehicle` before it is sent; the link asks the second again underneath. It sends `22 F4xx` (live
   values), `22 F8xx` (vehicle information) and service 19's `42`, `55` and `56` of the emissions group, to every
   module at once as OBD-II's requests go. J1979-2's clear is not added to `clear.rs`'s allow-list.
3. **The same formulas.** `F4xx` is read by `j1979::pid`'s formula for PID `xx`; the VIN (`F802`) goes through
   `j1979::vins` (and so `j1979::vin`), so the Read-Only switch, the modules' VIN check and everything kept by VIN
   know the vehicle.
4. **Codes as service 19 gives them.** Stored are the codes with the confirmed bit, pending the ones with only the
   pending bit, permanent the ones `19 55` lists; each J2012 code carries its failure type byte, said beside it. The
   check-engine light is said as asked for by the codes whose status asks for it. Readiness is read a group at a time
   (`19 56`): a group is complete since the clear when none of its codes has bit 4 set, this drive cycle when none has
   bit 6; a group a module lists no code in is left out. A module that refuses one of these reads (`7F 19`) is listed
   with the refusal's meaning (`j1979_2::Read::refused`), never dropped as one with no codes; `obd codes` then saves
   no code history from that read, and `obd info` says the light for every module any read found.
5. **From memory, said so.** J1979-2 and ISO 27145 are paid documents I have not read: the identifiers, the layouts of
   the service 19 answers and the readiness groups' numbers and names are written from public descriptions as I
   remember them, and each doc comment says so.

`icarus obd live`, `codes` and `info` read such a vehicle; `--adapter sim:j1979-2` (`SimCar::on_uds_obd`) is the
simulated vehicle on it, a stand-in like every `sim:` form, and the tests run the command on it and on `sim`.

## Vehicles over Ethernet: DoIP (ICA-191)

`crates/icarus-obd/src/doip.rs`: DoIP (ISO 13400-2), for vehicles whose modules are reached over Ethernet: newer VW
and Audi (MQB-evo, MEB), Volvo's SPA cars and, unconfirmed, some newer BMW G-series. BMW's F-series Ethernet (ENET) is
not DoIP but BMW's own HSFZ (TCP 6801, UDP 6811), which is not supported. Read-only first. The rules it keeps:

1. **Nothing broadcast by default.** `icarus doip find HOST` sends one vehicle identification request to that address
   on UDP 13400, and takes only that host's answer. Only `--broadcast` sends one to the whole local network. Without
   it, `doip::identify` refuses the broadcast address (also as an IPv6-mapped one), multicast, and any IPv4 address
   ending in .255 (`unasked_broadcast`: a /24's broadcast address; the interfaces' own are not read).
2. **A link like every other.** `doip:HOST[:PORT][#TARGET]` parses into `Target::Doip` and opens a `DoipLink`, a
   `Link`. A name is looked up on a thread for 5 s at most (`doip::resolve`); an address needs no lookup. Routing is
   activated once, as tester 0E80 unless `ICARUS_DOIP_TESTER` says another: ISO 13400-2 gives testers 0E00-0FFF, and,
   as I remember it, 0E00-0E7F is for legislated (OBD) diagnostics and 0E80-0EFF for the maker's own, which UDS reads of
   modules' identity and codes are. A refused activation, or one answered for another tester's address, is said in
   words with its code, and nothing more is sent. A target in the testers' range (0E00-0FFF) or the functional range
   (E000-EFFF) is refused, in the adapter and in `obd module`, as 7DF is on CAN.
3. **Reads only, before the socket.** Every request passes `uds::check_read_only` before a byte is written, then
   `lock::changes_vehicle` and `lock::writes_allowed`, as on every link. A write (2E), a routine (31), a session change
   (10), a reset (11) and clearing (14) never reach the vehicle. No write path is wired to DoIP.
4. **Every length bounded.** A header is checked before its payload is read: the version against its inverse, the
   payload length against 64 KiB (`MAX_PAYLOAD`), and the length against what its type can hold. A bad header gets a
   generic negative acknowledgment back, and the connection is closed and refused from then on.
5. **The protocol's own waits.** The diagnostic message acknowledgment is waited for (2 s); a negative one is said in
   words, and "unknown target" or "unreachable" counts as no answer, noted once. An acknowledgment counts from the
   module or from the entity (a gateway acknowledging for a module behind it), for this tester. "Response pending"
   (7F xx 78) is waited through, up to 20 times, without sending again. The entity's alive checks are answered, five
   for one request at most; a sixth ends the connection. Every send has 2 s to go, or the connection is ended: an
   entity that stops reading cannot hold the link.
6. **One answer, to its own request.** Before each request, whatever the entity sent before it is set aside, alive
   checks still answered (`DoipLink::drain`); after a request that ran out of time, the next first waits 200 ms for its
   late answer and sets it aside too. An answer counts only when it echoes the request (`doip::answers`: the
   identifier for `22`, the sub-function for `19`, and so on), so a late `62 F18A` is never the answer to `22 F18B`.
7. **Modules by logical address.** On DoIP a module is a 16-bit logical address, not a CAN ID (`Link::doip_target`).
   The VIN is read with `22 F190` (`j1979::vins`). `obd info`, `obd codes` and `obd module ID` ask one module in UDS.
   The commands built on OBD-II's own services (live data, Mode 06, readiness) are not wired to it.
8. **The VIN is what the network says.** A DoIP vehicle's VIN is whatever answers at that address: anything on the
   network can claim any VIN. Each request's outcome kept in the vehicle's record (`record.json`) carries the link's
   name, which gives the network address and says the VIN came from it. Writes over DoIP, when they come, must not
   rest on the VIN alone: the Read-Only switch is found by VIN, so a hostile entity could pose as a vehicle that is not
   switched. They need more than the VIN to know the vehicle (the cable, the EID, my confirmation).

`doip::sim::Entity` is a simulated DoIP entity on 127.0.0.1, at ports the system picks: the tests run discovery,
activation, the reads and every refusal against it. A real vehicle (read-only, with an Ethernet OBD cable) comes
later.

## A definition written as an XDF (ICA-148)

`xdf::write` in icarus-core writes a `Definition` as a TunerPro XML definition (XDFFORMAT 1.70), and `icarus def export
DEF --xdf OUT.xdf` uses it. So a definition I fixed can be saved, and an A2L's maps can be opened in TunerPro once the
checks they rest on are done. The rules:

1. **Whole or refused.** It writes the header (title, description, base offset, image size, categories), values,
   tables with every kind of axis (positions, labels, stored breakpoints, a link to another element), switches,
   formulas with their other values (`VAR` of type `link` or `address`), units, decimals and limits. Anything an XDF
   cannot hold is refused by the element's name, all of them in one message, and no file is made: a stored axis that
   is a block rather than one line, a number that is not finite, a character XML cannot hold, more than 9 decimals, an
   address past 2^53, lookups past a table's ends that are not the default. Nothing is left out quietly.
2. **Reads back equal.** Reading a written XDF, writing it and reading it again gives an equal `Definition` and the same
   text. An element with no id (an A2L's) is given an id no element has (the one after the highest, or the first free
   one from the start when the highest is the last there is; refused when none is free), since TunerPro links elements
   by id. A stored axis kept as a column is written as a row of the same cells. A formula is written with only the
   parentheses it needs; `a + (-10)` is written `a-10`, the same value.
3. **No element that rests on an open check.** Icarus shows such an element but does not edit it (ICA-199: an A2L's
   `ImageBase`, `ValueOrder`, an EcuFlash map's `RomTableOrder`). Nothing in an XDF would stop TunerPro editing it, and
   the image could then be flashed. So `write` refuses it by name, with the check, and `--partial` writes the XDF
   without it (and without anything that uses it: a linked axis, a formula's linked value), listing each. While ICA-55
   is open, no A2L element is exported. Once a check is listed in `CHECKS_DONE`, its elements are written. The reader
   still reads the `icarus_unchecked` children the first writer wrote, so such a file keeps its gate in Icarus.
4. **Emissions words kept.** A `Definition` carries no emissions class of its own: `emissions` (ICA-135) works it out
   from the words. What it classifies by (each element's title, description and categories, which hold an A2L's `FUNCTION`s) is written
   unchanged and read back the same, so a re-export cannot drop a class.
5. **Never over a file it came from, nor over another by surprise.** `xdf::save` refuses an output that is one of the
   files the definition was read from (the definition and each base it was built from), however the path is written
   (the same file by device and inode, or the same name in the same folder). It refuses a symbolic link, anything but
   a regular file, and a file already there unless `--force`. A new file is written in the same folder, flushed, and
   linked into place, which fails if the name was taken meanwhile; with `--force` it is renamed over the old file and
   keeps the old file's permissions.
6. **What would be missing stops the export.** When Icarus did not read some elements of DEF, or some rest on an open
   check, `def export` lists them and writes nothing, unless `--partial` says to write the XDF without them. With
   nothing left to write, it writes nothing.

The text is ASCII: every other character is written as a character reference, so the file's encoding is never in
doubt. The sidecar is keyed to a definition's bytes, so an exported XDF starts with no sidecar of its own (favorites
included).

**The XDF reader reads numbers as written** (ICA-148's review). Before, it read every number through a 64-bit float and
cut it to fit: a size of 272 bits was read as 16, an id past 32 bits was cut, an address of 16.5 was 16, a word where a
limit belongs dropped the limit, and a stride backward was read as packed. Now each is refused with the reason: in an
element, that element is left out; in the header, the file. "12.000000" is still 12. A table whose count is past any
image Icarus opens (`Definition::oversized`, 32 MiB) is left out at load by name, in every format. `Definition::table`
reads the values before it numbers the axes, so a huge count is refused by the image's size before any label is made.

## Looking into an image with no definition (ICA-149)

The Tacoma has no public definition, so `crates/icarus-core/src/hunt.rs` searches the data itself (not disassembly).
`icarus find IMAGE VALUES... [--cell u8|u16|u32] [--be|--le] [--tolerance N]` lists the offsets where a run of numbers
sits, in the byte order asked (both when none is); `--copies OFFSET:LENGTH` lists where the same bytes appear again.
`icarus find-maps IMAGE` and the Candidates list on the Maps page propose maps: a strictly rising run of u8 or u16
breakpoints (either byte order) for the columns, another for the rows (or none, for a curve), then rows x columns cells
of the same width that are smooth (the mean step between neighbors small against the range, no step far beyond the
usual one). Overlapping readings (a table also reads smoothly a cell or a byte off) are reduced to one, aligned
ones first, then the earliest. It is a guess: a flat table is never proposed, and a table whose axes are not stored
right before it is not found. `--vs TUNED` (or "Candidates the second image changed") keeps those a change falls in and
lists the changed runs in none. A candidate is read only and becomes a definition only when saved as a new XDF
(`hunt::to_definition`, `xdf::save`: never over a file, stored numbers, no units, titled "Candidate 0x...").
The Maps page opens an image with no definition (leave the definition box empty). Its "Bytes, Find and candidate maps"
panel shows the bytes with go-to-address, each defined element's own cells shaded (`Definition::owners`) and bytes
changed against stock in amber, Find, and "Find copies of this map"; the Raw checkbox shows each cell's stored number in
decimal and hex of the stored bits under its value (a signed cell: `-2 / 0xFE`, the two's-complement bits the image
holds; a float cell: `bits 0x3F800000`). A Find value the cell cannot hold (70000 in u16, a negative number) is refused,
not searched as another number. Bounds: the candidate search spends at most `WORK_BUDGET` cell reads (a third for each
reading) and a fixed share at any one start, skips starts inside a candidate already found, and stops with what it has
(a note says so) when out of budget; on the Maps page it runs on a worker thread with a progress line and Cancel. The
hex view walks only the elements whose bounds reach the 384 bytes shown. "Find copies" takes only a packed block of
cells (`Definition::packed_block`), never a strided or interleaved table's span. `propose` looks changes up by position
and lists at most `MAX_RUNS` changed runs. Images stay outside the repository; the tests use small made-up ones. The
false-positive bounds in the tests (a few candidates in 8 KiB or 64 KiB of one fixed pseudo-random filler) say nothing
about real code or data, where the 8-bit reading may list far more; checking it on a real Denso image waits for a real
image (M8).

## EcuFlash and RomRaider definitions (ICA-147)

`crates/icarus-core/src/romxml.rs` reads the ROM definition XML that Subaru and EcuFlash users share (root `<rom>`), and
RomRaider's form of it (root `<roms>`, several ROMs in one file). `def::load` tells it apart by its root element, so
`icarus def`, `show`, `set`, `diff`, `def export` and the Maps page take it like an XDF or an A2L. The Maps page's
Definitions list offers `.xml` files too. The rules:

1. **Bases from the same folder, each once.** A ROM names its base with `<include>XMLID</include>` (EcuFlash) or
   `<rom base="XMLID">` (RomRaider). The base is looked for in the same file, then as `XMLID.xml` beside it, then in
   the `romid` of every `.xml` file in that folder (the folder is read once for the whole load; for a bare file name
   it is the current folder). A base's tables and scalings come first, and the ROM adds to them and changes them: a
   table by its name, an axis by its `type`, its name, or EcuFlash's short names `X` and `Y`. Each base is read and
   merged with its own bases once, however often it is included; a base included twice, directly or through another
   base, is merged once. A loop of bases, a base not found, a base that does not read, bases deeper than 16, and more
   than 256 bases are refused with the reason. Read from bytes alone (no path), a ROM with a base is refused, since
   there is no folder to look in.
2. **Scalings through Icarus's own formula reader.** The expression to the real value (`toexpr`, `expression`) and
   the one back (`frexpr`, `to_byte`) go through `expr`, as the XDF and A2L formulas do; nothing is evaluated any
   other way. The two must agree across the cell's range, or the table is left out: EcuFlash stores through the
   second, Icarus by turning the first around. When no stored number tried gives a real value, nothing was compared,
   and the table is left out too. An expression Icarus cannot read leaves that table out, by name; the rest of the
   file loads.
3. **Nothing guessed.** Left out with the reason: a table wider than a byte that does not say its byte order, a switch
   of byte patterns, a list of named values (`bloblist`), a table that carries `flipx` or `flipy` (what it changes is
   not confirmed), a table its ROM describes twice, a table with more than one `<scaling>` of its own, an axis whose
   `elements` disagrees with the table's `sizex` or `sizey`, a table whose count is past any image, and any type not
   listed in romxml.rs. A nonzero RomRaider `ramoffset` refuses the whole definition: what it does to an address is
   not confirmed. A base's table the ROM gives no address is not in this ROM: counted (`Loaded::unplaced`), not
   listed.
4. **The romid is kept.** `romxml::load` returns `RomId` (`xmlid`, `internalidaddress`, `internalidstring`), so a
   later check that an image is the ROM a definition is for (ICA-143's) can use it. Nothing uses it yet. It also
   returns the files its bases came from, which `def export` never writes over.
5. **Bounded.** A definition file and each base are read only when they are a regular file of at most 256 MiB (an A2L
   can be large; a base has the same bound as the file that names it). So a pipe is not read either (`<(...)`,
   /dev/stdin): a definition is saved as a file first. XML of either kind (XDF too) may nest at most 64 deep
   (`xdf::read_xml`); roxmltree refuses a DTD, so no entity can grow.
6. **One ROM a file.** A RomRaider file of many ROMs is refused, with the ROMs it describes named: which ROM is meant
   is not guessed. Picking it by the image's internal id would be ICA-143's check, which is not wired here.

## A rough dyno and live values to a dashboard (ICA-122, ICA-245)

`icarus-obd`'s `dyno` works a pull (engine speed and road speed, recorded by `record_pull` with service 01 reads only, or
found in a drive log) into wheel hp and lb-ft: power = (effective mass x acceleration + air drag + rolling resistance) x
speed, acceleration the slope of speed over a 1 to 2 second window, an SAE J1349-style air factor from PIDs 0F and 33, bins of
100 rpm. Speed comes from engine speed through the saved tires and gear ratios (ICA-119) when one gear holds by ratio, else
from GPS, else from PID 0D. Each run carries an error band (5 % model plus the speed step's effect), and `compare` calls a
change real only when it is larger than the two bands together. Inputs are entered per vehicle (`dyno.toml`) and runs kept in
its `Dyno` folder; nothing is sent to the vehicle beyond reads Icarus already does. It is labeled a rough estimate everywhere
it appears, and says to use a closed course and never run past the limiter.

`realdash` serves the live values as RealDash 0x44 CAN frames over TCP (format from RealDash's published protocol
description). It binds only the address named (loopback by default), reads and discards what a client sends, and its only
traffic towards the vehicle is the ordinary service 01 reads (tested: every request recorded on a simulated vehicle is a 01).

## EGR diagnosis (ICA-96)

`crates/icarus-obd/src/egr.rs`: reads only, through service 01 (2C, 2D, 69, 6B with coolant and engine speed), Mode 06
(MIDs 31-34) and the code services. Each part is judged by a named rule of thumb (`FOLLOW_POINTS`, `ERROR_OK`,
`ERROR_BAD`, `NEAR_LIMIT`, `HEAT_RISE_C`), said as such: the engine computer's monitor decides pass or fail. Each EGR code
has a note (`CODES`) saying what the computer checks and where to look first. The answer feeds `icarus obd egr` and the EGR
card on Live data (`Cmd::Egr`). The test-stand checklist (`STAND_CHECKLIST`, kept in step with docs/EGR-STAND.md by a test)
lists what a factory computer expects outside its vehicle. Live values are read only where the PID bit maps offer them; the error lines (2D, 69) are not judged with the valve commanded closed; the temperature line is a Watch only when the actual opening also falls short (the sensor may be before or after the cooler); a section that cannot be read becomes its own finding. PIDs 69 and 6B have no `data_len` (layouts unchecked) and are read alone, never in a batch. `sim:diesel` (`SimCar::diesel`) is the test vehicle.

No EGR delete, disable, bypass or monitor suppression exists in any form (public, gated or private), and no EGR valve
actuator test: declined (my decision, 2026-11-27). The row's mention of a valve test is not built.

## Known limitations

- OBD on UDS (ICA-188) is tested on the simulated vehicle only, and written from memory of J1979-2 rather than its text.
  It is found and read through an ELM327 or STN adapter only, by `icarus obd info`, `codes` and `live`; the window,
  recordings, reports, the health check and `icarus mcp` read OBD-II's own services and do not connect to such a
  vehicle, and the freeze frame (a code's snapshot records), Mode 06 and the in-use counters are not read from it. Clearing stays as `clear.rs` has it: OBD-II's `04`, which such a vehicle does not
  answer, and UDS `14` to one module; J1979-2's own clear request is not on its allow-list. A diesel's readiness groups
  are not asked.

- DoIP (ICA-191) is tested on a simulated entity only and is read-only. Only the command line connects to it (the
  window, recordings, `--record` and `icarus mcp` do not), and only `obd info`, `codes` and `module` read it. TLS
  (port 3496) and activation types other than the default are not done, nor BMW's F-series HSFZ. A real vehicle,
  read-only with an Ethernet OBD cable, comes later.

- The window's choice of adapter (ICA-233) is tested on a made-up computer only; a USB adapter is recognized by its
  chip's USB IDs, so a cable on a chip `devices::KNOWN` does not list is neither offered nor noticed when unplugged, and
  an OBD adapter whose USB product string does not name it is connected to only when picked.
- A phone on the USB tether as the GPS (`phone`) is tested on a stand-in on this computer's loopback only: no phone
  app has been tried with Icarus. A USB Ethernet adapter or dock on the cdc_ether or cdc_ncm driver with a gateway
  would be taken for a tether; the source says which interface and driver it took.
- The phone connecting in (`listen`) has been used on my own drives with one phone app, over the USB tether and UDP; a
  connection over TCP and other apps are tested on this computer's loopback only.

- The bench check (ICA-193) is tested on the simulated bench ECM only: no real ECM has been on my bench yet. Its
  supply limits are Icarus's defaults, from no source, and the addresses that tell a vehicle from a bench are the
  simulated vehicle's (Toyota's); a make whose other modules sit elsewhere would need its own.
- The discovery reads are tested on the simulated vehicle only. A module on 29-bit CAN gets none of them (as it gets
  no module data).
- A changed module is asked again what the vehicle's record spared it (ICA-229), not what its `module-data.toml`
  keeps as refused: `icarus obd data --all` asks those again. A calibration names a module by its OBD-II answer ID
  only, so a module's other request ID (Toyota's engine at 700 beside 7E0) learns of the change by its own identity
  read.
- The automated tests use the simulated vehicle and adapter (`sim`) and captures written for them. On a real vehicle
  Icarus has only been used on my own Tacoma: connecting, live values, module data, codes and drive recordings. No other
  make has been tried, and each make's module addresses are marked "not yet checked".
- No maker's actuator test, setting or service routine IDs are known yet: they are learned on a vehicle by watching
  another tool. The pages and commands that run them are built, and the built-in profiles hold no entry for them.
- The installed Icarus does not read or write an ECU's memory: the write path (ICA-157) is simulator only and is not in
  that build, and the vault (ICA-156) keeps what an outside tool read. No ECU family's checksum description is known yet
  (edited images are saved as files only).
- A module's snapshot record is split only by a definition's sample answer (a length). Imported module-data sets carry
  no sample answers, so with one of those a record is decoded as far as its first identifier's values and the rest
  stays raw; a sample comes from a capture, or is written into the definition by hand. Every record of a code is read
  in one answer (`19 04 <code> FF`), so whatever ends the splitting in one record leaves the records after it raw as
  well. KWP2000's freeze-frame service (12) is not read.
- A drive's fuel is an estimate until a tank between two fill-ups counts; the correction assumes every fill-up fills the
  tank, and a tank counts only where both fill-ups give the odometer.
- The simulated vehicle gives the counters since a clear (PIDs 21, 30, 31, 4D, 4E) only when a test asks for them
  (`SimCar::since_clear`), so on `sim` the "codes recently cleared?" verdict reads "cannot tell".
- Not supported yet: clearing
  the codes of one module behind a gateway (Toyota's give their identity, codes and module data, read only) or on 29-bit
  CAN; module data on 29-bit CAN (Honda), on Ford's medium-speed CAN and on K-line (DDT2000's modules among them): those
  modules give identity and codes at most.
- Built, and unverified on hardware: 29-bit modules on an 11-bit vehicle, GMLAN's codes, Mode 06 on the older protocols,
  and Ford's medium-speed CAN, which needs an adapter that can switch to it and a module written down with
  `bus = "ms-can"` (no built-in profile names one). An `slcan:` adapter only watches the bus.

## Interfaces

What each tuner and interface is on the wire, and how Icarus reaches it from Linux: [INTERFACES.md](INTERFACES.md).

## Reaching more vehicles through an ELM327 (ICA-64, ICA-65, ICA-171)

All of it read-only, tested on the simulated vehicle, and every protocol is *tried* (`ATTP`), never set (`ATSP n` writes
the adapter's memory).

- **29-bit modules on an 11-bit vehicle (ICA-64).** `uds::at_module` switches an ELM327 to protocol 7 (`ATTP7`) for such a
  module and back to 6 (`ATTP6`) afterwards, also when its requests fail, as it does for Ford's MS-CAN. SocketCAN needs no
  switch. An adapter that answers "?" is remembered (`Reach::switch29` goes off) and the module is reported unreachable; a passing
  error (BUS BUSY) is not. Finding and reading a module are each a switch and its way back. With the adapter's memory on, 7
  may stay stored if a session ends right after the module's answer (the same as MS-CAN).
- **GMLAN (ICA-65).** A module the profile marks `kind = "gmlan"` that answered some request but gave no codes to UDS or KWP2000
  is asked GMLAN's `A9 81` last (the exact three bytes), its identity `1A 90`; no other make's module is sent either; both are reads (`lock::changes_vehicle`), no other `A9` goes out, and clearing a GMLAN module is
  refused. The layout is from memory (unverified on hardware) and no GM module address is in any profile: the simulator
  alone has one.
- **Older vehicles (ICA-11).** Mode 06 on J1850, ISO 9141-2 and K-line KWP2000 is one result a message (`46 TID TLT/CID value
  limit`), read into the same `TestResult` (`mode06::parse_legacy`; unverified on hardware), from the module that gave the support
  map, shown only as "Component NN" and "test NN": CAN's monitor IDs are another identifier, so its names are not put on
  these.
- **The K-line without an ELM327 (ICA-169, simulator and transport only).** `kline::KwpLink` is a `Link` for ISO 9141-2
  (`68 6A F1`) and ISO 14230-4 (`C0|len 33 F1`) over a `Transport` (a fast init or a five-baud init, bytes with the cable's
  echo taken off, the waits P2, P2* after a 7F xx 78, P3 and a TesterPresent inside it, a new init when the session ran out).
  `FtdiKline` carries it on a generic FTDI cable (10400 baud through termios2, a 1 ms latency timer, a fast init as one 0x00
  at 360 baud, a five-baud init on the break line, 200 ms a bit), tested only over `FakeSerial` with `SimEcu` behind it, on
  a virtual clock: nothing opens a real port, and no real vehicle has confirmed it. Known gaps: the sync byte after a five-baud init is read at a fixed 10400 baud (its timing is not measured, and no B4800 is set), so an ISO 9141 module at 9600 baud or Subaru's 4800 fails the init on real hardware; `LinuxSerial` has never run against a cable. A garbled message is skipped and the good answers kept; an ISO 9141 message is cut at 260 bytes and a request reads at most 16 answers. `KnownBus::resolve(profile, record)` is the rule: CAN or J1850 from either source wins over K-line, and a record's protocol number is only a hint (it can come from another vehicle's session). The link refuses what
  `lock::changes_vehicle` names before it reaches the line, as every link does, and never starts an init for a vehicle that
  is not known to be on the K-line (`KnownBus`: its profile or record says so): a CAN vehicle's pin 7 is not for init patterns
  (Toyota's is the SIL, tied to occupant-detection and transponder-key modules), nor is a J1850 vehicle's. Modules by their
  K-line addresses (`ModuleAddr`, `Reach`) wait for ICA-108's fence, so `request_to` is refused and the link reaches no module
  by ID. No flashing, no writes.
- **CAN FD (ICA-190).** `isotpfd` holds the data length codes (8, 12, 16, 20, 24, 32, 48, 64) and ISO 15765-2:2016's
  single frame escape (`00 LL`, up to 62 bytes on a 64-byte frame), first frame (12-bit length, or `10 00` and a 32-bit one past
  4095) and consecutive frames. A SocketCAN interface with mtu 72 gets CAN_RAW_FD_FRAMES (`socketcan::open` asks; a classic
  interface stays classic) and `CanLink` then sends and puts together messages in frames of up to 64 bytes
  (`Frames::fd_len`). The bus watch counts FD frames (`Analyzer::fd_frames`, `IdStats::fd`) and puts their messages together.
  Tested on `SimBus` as an FD bus (62-byte and 4000-byte messages); a real vcan0 with mtu 72 waits for ICA-69.
- **Finding the protocol (ICA-171).** `Elm::connect_hinted` takes a `ProtocolHint` from the vehicle's record
  (`record::Record::hint`, the protocol that last answered, kept in the garage folder): that protocol first (`ATTP`), then
  `ATSP0`, then, only for a vehicle recorded as older than CAN, the K-line and J1850 protocols one by one with `ATPC`
  between and 20 seconds for a K-line wake-up. A vehicle known to be on CAN is never sent another CAN rate by Icarus's own tries (`ATSP8`/`ATSP9` on
  a 500 kbit/s bus is ICA-107's wrong-rate transmission) or a K-line or J1850 protocol; the automatic search (`ATSP0`)
  that follows a failed remembered protocol is the adapter's own and may initialize those lines itself. Nothing answering
  says "the adapter answers, but no vehicle does", after the OBD-over-UDS probe where the caller reads such a vehicle.
  **Wired:** every adapter the window and the command open goes through `elm::connect_target_as`, which passes
  `record::last_used_hint()`: the VIN is not known before connecting, so a small pointer (`.last-vehicle.json` at the top of the vehicle library, in the garage where VINs
  are kept, never printed) names the last vehicle a connection answered on (`record::merge` writes it: not for a silent
  or failed connect, not for the simulated vehicle). The next vehicle plugged in may not be that one, so only its
  500 kbit/s CAN protocol (6 or 7) is tried first, falling back to `ATSP0`; never an older protocol, never the older
  protocols' one-by-one tries, never a 250 kbit/s one. With no pointer, no record, a guest or bench session, or a record
  naming no such protocol, the hint is the default and a connection is `ATSP0` alone, exactly as before (`Elm::connect`
  itself never takes a hint). The full hint (`Record::hint`) is for a connection known to be to that vehicle.
  With the adapter's memory function on, a protocol found valid may be stored as its default as before
  (ICA-238); nothing here sets one or changes that function.

## Tasks (ICA-144)

The **Tasks** page (Tuning level) is the easy path for common jobs, `icarus_core::tasks` and `icarus-app/src/tasks.rs`. Nothing
on it sends a write or flashes anything.

- **Definition-free tasks**, ready now: Check my speedometer (opens Tools), Fuel trims by airflow (opens Logs), Before and
  after an outside tool's flash (ICA-117, `icarus_obd::extflash`, reads only), Read my ECU's identity. The last two read the
  connected vehicle through the worker (`Cmd::Task`, `icarus_obd::taskrun`).
  Every read goes through `ecuswap::ReadLink` (ICA-258: `ReadLink::over` guards the adapter the worker keeps, the same
  guard as `icarus preflight --external`), and the flash check's six seconds of battery readings are taken a second apart
  between the worker's other commands, not by holding it.
- **Definition tasks** (Change my rev limiter, Change my speed limiter, Speedometer for tires and gears, Fix fuel trims from a
  drive, Compare two tunes, Go back to stock) are task kinds held in code. A per-family recipe (`<definition>.taskrecipe.toml`)
  only sets their parameters (the table, a band, the factory redline), and is offered only when the definition's SHA-256 and the
  recipe's own SHA-256 are ones I verified (`guard::verify`), the recipe is for that definition and a calibration ID of the
  ECU is one it names. With none, no definition task is offered. The write method is picked from the ECU's identity (the
  recipe), never from an OK/Cancel question.
  The window (ICA-259) looks for `<definition file name>.taskrecipe.toml` beside the definition open on the Maps page, for the
  calibration ID the connection kept, through `Recipe::check` (both SHA-256s marked verified in the config folder); with none
  the wizards stay grayed and the page says why in words ("Check again" looks again). Only the rev-limiter wizard is in the
  window so far: a rev limit within the recipe's band and the factory redline, kept as a new version beside the image
  (`tasks::save_version`); nothing is written to the vehicle or over a file. The other verified tasks say their wizard is not
  in the window yet.
- **Grayed**: Back up my ECU and Write my tune, each missing condition in words. The gates (ICA-155) and the vault
  (ICA-156 part 1) are built; Icarus's own whole-ECU read (part 2) and a write to a real ECU are not.
- **Emissions rule**: no task kind, recipe or preset deletes or disables emissions equipment or monitoring. `tasks::refuse`
  refuses, by code, an element whose words name emissions equipment, a diagnostic switch, a monitor enable or the odometer,
  or whose bytes `emissions` classifies (shared axes included) or holds for the image; a recipe naming one is refused whole.
- **Caps**: rev limit at most the factory redline (above it Expert only); speed limiter below the tires' speed rating less
  5 mph; speedometer factor within 2% of tires.rs's correction (suggested figures); trim fill by closed-loop cells with 30
  hits, at most 5% a pass, never leaning a cell with open-loop, knock-correction or high-load data, wide-open throttle only with
  commanded and actual lambda. A wizard's result is a saved version, never a write.
