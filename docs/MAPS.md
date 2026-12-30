# Maps and tuning files

Opening an image with a definition, editing maps, checksums and versions. Back to the [README](../README.md).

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

**A map from another image.** A map can be copied from another tune, a version, or another version of the same computer:

```sh
icarus set IMAGE.bin FILE.xdf "Spark" --from-image OTHER.bin --dry-run                  # what it would do, nothing written
icarus set IMAGE.bin FILE.xdf "Spark" --from-image OTHER.bin                            # theirs, read at my breakpoints
icarus set IMAGE.bin FILE.xdf "Spark" --from-image OTHER.bin --with-axes                # their breakpoints come too
icarus set IMAGE.bin FILE.xdf "Spark" --from-image OTHER.bin --from-def OTHER.xdf --from-map "Ignition"
```

In the window it is "Copy this map from another image" under the map: theirs, mine, the result and the difference are shown
before anything changes, and the copy is one edit to undo. With the same breakpoints the values go over cell for cell.
Where they differ, theirs are read at mine (a straight line between their breakpoints); a cell outside their range takes the
value at its edge and is marked. With its axes, their breakpoints are written over mine, and the other tables that read them
are named. A value past what my table takes is held at its limit, with both numbers said. Maps or axes in different units,
and a map whose values rest on an open check, are refused. `--rows` and `--cols` (or the cells chosen in the window) copy
only those.

`--dry-run` works with every `icarus set`.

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

**From WinOLS.** Icarus reads the map list WinOLS exports (Project, Export CSV/JSON map list; pick all columns) and a WinOLS
script (`begin_insert_map`), as a definition like any other. Its map pack (`.kp`) and DAMOS files (`.dam`) have no public
description, so Icarus does not read them: WinOLS opens both and exports the list. The list holds no map data, only where each
map is, so it needs the image it was made for; a map that uses what the manual does not explain (a reciprocal, an inverted
map, a mirrored axis) is left out by name.

**Edits refused while a check is open.** A value shown wrong would be stored wrong, so an element whose reading rests on
something not yet checked against the program its format comes from is shown but not edited: `icarus set` and the Maps
page (Set, - and +, a switch, and every edit of many cells: the whole edit, nothing written) refuse it, saying why and
naming the check. Four such checks are open:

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
- **ICA-311**, any map from a WinOLS map list or script: its maker's manual gives neither the order of a map's values nor
  an example of the list. I have not yet compared one with what WinOLS shows.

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
