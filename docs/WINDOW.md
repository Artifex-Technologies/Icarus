# The window

The pages, the levels Basic, Advanced and Tuning, which adapter it connects to, and pictures. Back to the [README](../README.md).

## Screenshots

On the simulated truck (`sim`) and a made-up demo engine; nothing from a real vehicle.

| | |
|:--|:--|
| ![Vehicle](screenshots/vehicle.png) **Vehicle**: Scan my vehicle, identity, battery and protocol; codes, freeze frame and readiness follow a scan | ![Modules](screenshots/modules.png) **Modules**: every module's identity and codes, dealer-tool style |
| ![Live data](screenshots/live.png) **Live data**: a card for each value, with its last minutes and its limits | ![Tests](screenshots/tests.png) **Tests**: actuator tests, hold to run |
| ![Bus](screenshots/bus.png) **Bus**: every ID and changing byte, and what is asked and answered in words | ![Maps](screenshots/maps.png) **Maps**: a spark table, cells another image changed outlined |
| ![Tools](screenshots/tools.png) **Tools**: tires and gears, speedometer check | ![Tuning](screenshots/tuning.png) **Tuning**: live values beside the map in use, its cell marked |

Maps shows, compares and edits tables (fuel, spark, limits): click a cell, type a value or step it, and save the result as a
new file (never over the original), its checksums corrected where they are known. Writing an image to an ECU comes only after
the rules in [docs/DESIGN.md](DESIGN.md), on a bench ECU first.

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

## Basic, Advanced and Tuning

The window starts at **Basic**: the vehicle, its modules' codes, live data, logs, the garage and the tools, for diagnosing and troubleshooting. On the Vehicle page, **Scan my vehicle** is one button from connecting to every module's trouble codes, each in plain words with how soon it needs attention (serious, check soon, can wait) and what to check first, most urgent first: a starting point, not a diagnosis. Under the codes it says which cylinders misfire and how sure (the misfire summary), or that the vehicle does not give enough to tell. The gear at the bottom of the side bar opens Icarus's own settings: **Advanced** adds the pages that control modules (Tests, Module settings, Learning, Bus), and **Tuning**, shown only while Advanced is on and turned on only after a yes, adds Tasks and Maps; inside it, the Maps page's **Expert** level shows the maps a definition leaves without a category too (kept with the levels). The same page holds the **units** (Imperial, Metric, both side by side, or as the system has it: Live data then shows "190 °F 88 °C"), the **theme** (the desktop's, dark or light), and what Icarus works with: the adapters and protocols, and the tuners and interfaces it recognizes by their USB IDs (the table in docs/INTERFACES.md). The choices are kept per computer in `~/.config/icarus/window.toml`. The levels only show and hide pages: every change to a vehicle keeps its own checks, and a vehicle set to Read-Only in the Garage stays read-only at every level. The command line has everything. `icarus-app --page settings` opens the gear's page, `--page module` the Module settings page.
