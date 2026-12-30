# Tests, services and settings

What Icarus can make a module do or change: actuator tests, relearns and resets, module settings. Back to the [README](../README.md).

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
