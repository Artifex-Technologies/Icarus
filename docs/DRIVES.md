# Drives

Comparing recorded drives, a rough dyno, GPS, and live values in RealDash. Back to the [README](../README.md).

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
Each recording is shown with the fuel it ran on, worked out from the [fuel log](GARAGE.md#the-fuel-log) as it is now: "87 E10 tank, blend 88 E8",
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

### Values of my own

```sh
icarus channels add Boost psi "({0B} - {33}) * 0.1450377"     # manifold less barometric pressure, kPa to psi
icarus channels                                               # the list; icarus channels remove Boost
```

A value the vehicle does not give, worked out by a formula from ones it does. In braces goes a standard value's number in hex
(in metric units, as the vehicle gives it), or a recording's column by its name (`{Oil pressure}`), a derived value or an
earlier channel included. The rest is numbers and `+ - * / ^ ( )`. They are kept in `~/.config/icarus/channels.toml` for every
vehicle, and show on the Live data page ("My own values", where they can be added too), in the charts, `logs derived`,
`logs mlg` and `obd live --derived`.

A recording reads its values in turn, so each one is used for two seconds after it was read (barometric pressure for two
minutes). When a value is missing, the channel says which one and shows nothing; it never fills in a number.

### A recording for MegaLogViewer

```sh
icarus logs mlg drive.csv                    # drive.mlg beside it; --out says where, and no file is written over
icarus logs mlg drive.csv --with-gps         # with the positions and elevation too
```

The recording goes over with every value in the unit it was recorded in. Where I was (GPS position and elevation) is left out
unless I ask for it, and so is everything on the recording's `#` lines. That format has no empty cells: a value not read in a
row repeats its last reading. It is written from the format's own document; I have not yet opened one in MegaLogViewer.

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
| Gear in use | the transmission's own gear value where a recording holds it; else by ratio: engine speed against road speed corrected for the tires, the axle ratio and the transmission's ratios ([Gear ratios](GARAGE.md#gear-ratios)) |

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
  of a gallon are the blend's the drive ran on, from the [fuel log](GARAGE.md#the-fuel-log): gasoline is 14.7:1 and about 6.2 lb a gallon,
  ethanol 9.0:1 and about 6.6 lb; the ratio is mixed by ethanol's share of the mass and the weight of a gallon by its
  share of the volume; with no blend known it is gasoline, and the line
  says so. Without commanded lambda it is taken as 1, which reads low under load, and the line says that too. The
  vehicle's correction from the pump (the [fuel log](GARAGE.md#the-fuel-log)) is applied when it has one, else the line says why not.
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
