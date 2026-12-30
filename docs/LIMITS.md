# What Icarus will not do

The lines Icarus does not cross, in full, and whose ideas it uses. Back to the [README](../README.md).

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

## Design and limits

What Icarus is built to do, the rules every write follows, and its known limitations: [docs/DESIGN.md](DESIGN.md).

## Notices

The reference projects I looked at are GPL or proprietary: Icarus takes ideas and
file formats from them, never code. The projects I share are references in the same way, whatever their license: nothing is
copied from them, and [docs/REFERENCES.md](REFERENCES.md) credits what Icarus learned from each. The one exception I
chose is OBDex's public-domain (CC0) trouble-code texts, which Icarus bundles.
