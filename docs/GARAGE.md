# The garage

Each vehicle's folder, the Read-Only switch and guest mode, fuel, maintenance, tires and gears. Back to the [README](../README.md).

## Vehicle folders

Every vehicle connected (with a VIN) gets a folder in `~/Documents/Icarus/Vehicles/`, named after the name it was given
(else its VIN; renaming the vehicle renames the folder): **OEM tunes**, **Custom tunes**, **Definitions**, **Reports**
(the vehicle's reports go here) and **Logs**, and its maintenance log (`maintenance.toml`, below). A stock image imported as OEM is copied in read-only and never replaced: it is
the way back. Beside them, once made: `fuel.toml` (the [fuel log](#the-fuel-log)), `fuel-correction.toml` (the fuel estimate
against the pump, with the fuel log) and `experiments.toml` (A/B experiments). A vehicle
connected as a guest gets no folder ("Guest mode", below).

### Taking a vehicle to another computer

`icarus garage export VIN FILE` writes the vehicle's folder (reports, recordings, tunes, services, fuel) and what I told
Icarus about it (name, details, tires, live values, its Read-Only switch) as one new file, and `icarus garage import FILE`
brings it into the garage of another computer, byte for byte, dates included.

- **`--encrypt`** asks for a passphrase, twice and unseen (`--passphrase-file FILE` takes the first line of a file). The
  file is then of use to nobody without it, me included. **Without it the file is an ordinary `.tar.gz`** anyone can open:
  it holds the VIN, and where I drove if a recording holds positions. The command says which of the two it wrote.
- **Never in it:** module backups, which stay in this computer's vault, a copy of a backup's EEPROM or immobilizer area
  lying in the folder, and links. What was left out is listed.
- **Nothing of mine is written over.** A file that is here already with other contents stops the import before anything is
  written, and is named; `--keep-mine` keeps mine and brings only what is missing. A name, details or tires I already gave
  the vehicle here stay, and its Read-Only switch is only ever turned on.
- A wrong passphrase, a damaged file and an archive that names a path outside the vehicle's folder are refused whole. A
  guest session imports nothing.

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
before, and the pump's gallons over what the drives recorded between two fill-ups estimated ([Trip figures](DRIVES.md#trip-figures)) is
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

`compare` runs the drive comparison ([Comparing drives](DRIVES.md#comparing-drives)) around a service: the last 3 recordings before it pooled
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
