//! `icarus`: the command line of the Icarus tuning tool. Files first (definitions, images, what a tune changed), then the
//! vehicle through an OBD adapter, read-only.

use icarus_core::block::{Block, Line, Op};
use icarus_core::def::{fmt_num, Definition, Kind};
use icarus_core::mapunits::Shown;
use icarus_core::rom::{self, Rom};
use icarus_obd::elm::{Elm, Search};
use icarus_obd::j1979::{self, DtcKind};
use icarus_obd::link::Link;
use icarus_obd::port::Target;
use icarus_obd::{
    actuator, benchmake, bus, charging, clear, dtc, folders, garage, lock, lookup, mode06, nhtsa,
    report, settings, sim, slcan, socketcan, uds, vehicles, vin,
};
mod accel;
mod backup;
mod bench;
mod data;
mod doip;
mod dyno;
mod ecu;
mod fuel;
mod garage_move;
mod gps;
mod hunt;
mod image;
mod maintenance;
mod mcp;
mod preflight;
mod realdash;
mod record;
mod tuning;

use std::io::Write;
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// What an `icarus obd` command printed in a bench session (ICA-194, `--bench LABEL`), kept for its file under the
/// label's folder (`bench::keep_output`).
static BENCH_OUTPUT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Prints a line of an `icarus obd` command's answer, and keeps it in a bench session, where every VIN in it is masked
/// (`bench::mask_vins`) both ways.
fn say_line(line: String) {
    let line = if icarus_obd::bench::on() {
        icarus_obd::bench::mask_vins(&line)
    } else {
        line
    };
    println!("{line}");
    if icarus_obd::bench::on() {
        if let Ok(mut kept) = BENCH_OUTPUT.lock() {
            kept.push(line);
        }
    }
}

/// `println!` for an `icarus obd` command's answer: kept as well in a bench session (`say_line`).
macro_rules! say {
    ($($t:tt)*) => {
        say_line(format!($($t)*))
    };
}

const HELP: &str = "icarus: vehicle tuning, learning and diagnostics

Files (nothing is sent to a vehicle; DEF is a TunerPro .xdf, an ASAM .a2l, an EcuFlash or RomRaider .xml
definition, whose bases are read from the same folder, or WinOLS's map list (Project, Export CSV/JSON map list, all
columns) or script; a regular file of at most 256 MiB, so not a pipe such as
<(...) or /dev/stdin):
  icarus def DEF [--find TEXT]               what a definition describes (with --find: the matching maps)
  icarus def export DEF --xdf OUT.xdf [--partial] [--force]
                                             the definition written as a TunerPro XDF (a fixed definition saved; an
                                             A2L's opens in TunerPro once its checks are done). Never over DEF or a
                                             file it was built from, nor over another file without --force; written
                                             whole or not at all; an element the XDF cannot hold is named and nothing
                                             is written. Elements Icarus did not read, and elements resting on an
                                             open check (TunerPro would let them be edited), stop it; --partial
                                             writes the XDF without them, listing each
  icarus show IMAGE.bin DEF NAME [--tsv [--rows A-B --cols C-D]]
                                             one map or value from an image, in real units: mph, °F, psia/psig where
                                             those are the custom (ICARUS_UNITS=us|metric), with the definition's own
                                             beside them, else the definition's own; --tsv: a
                                             table (or the rows and columns given, from 0) as tab-separated text with its
                                             axes, always in the definition's own units
  icarus set IMAGE.bin DEF NAME VALUE [--row R --col C] [--out NEW.bin | --version NAME [--note TEXT]] [--checksums FILE]
                                             change one value, table cell (from 0) or switch (on/off) and save a NEW file
                                             (never over one), its checksums corrected where they are known
                                             (<definition>.checksums.toml beside the definition, or --checksums); with
                                             --version the change is kept as a named version of the image instead. For a
                                             map whose unit show converts (°C, km/h, kPa abs...), VALUE and --add N must
                                             name their unit, either one (70mph, 113kph, 158F, 70C): a bare number is
                                             refused whatever ICARUS_UNITS or the locale says, since show prints such a
                                             map in either unit. Other maps take a bare number in their own unit. Stored
                                             as the nearest value the cell holds; both units are said
  icarus set IMAGE.bin DEF NAME [VALUE] [--rows A-B --cols C-D] --add N | --scale P% | --smooth | --interpolate h|v|plane
                                             the same for a block of a table (the whole table without --rows/--cols):
                                             VALUE in every cell, N added, P % of each value (as the definition keeps
                                             it, whatever unit show prints), smoothed, or interpolated
                                             between the ends kept; refused as a whole when any cell is
  icarus set IMAGE.bin DEF NAME --from FILE.tsv
                                             the values in a tab-separated file with axes (as show --tsv writes it), put
                                             where its axes say; axes that are not the table's are refused, and so is a
                                             file whose first field (its unit) is empty for a map shown in mph, °F...
  icarus set IMAGE.bin DEF NAME --from-image OTHER.bin [--from-def DEF2] [--from-map NAME2] [--rows A-B --cols C-D]
                                             the same map copied from another image or a .version.toml: another tune, or
                                             another version of the computer (--from-def when its addresses differ,
                                             --from-map when the map has another name there). Same breakpoints: cell for
                                             cell; others: theirs read at mine, or with --with-axes their breakpoints
                                             written too. Held at the edge outside their range and at the limit past what
                                             a cell takes, each marked with both numbers; other units are refused.
                                             --dry-run (with any set) shows it and writes nothing
  icarus find IMAGE.bin VALUES... [--cell u8|u16|u32] [--be|--le] [--tolerance N]
                                             where a run of numbers (decimal or 0x hex) sits in an image, as cells of
                                             that size (u16 and u32 in both byte orders unless one is asked for), each
                                             within the tolerance; offsets in hex. Read only, for an image with no
                                             definition
  icarus find IMAGE.bin --copies OFFSET:LENGTH
                                             where those bytes appear again (a map kept twice)
  icarus find-maps IMAGE.bin [--vs TUNED.bin] [--xdf OUT.xdf [--force]]
                                             places that look like maps (rising breakpoints, then a block of smooth
                                             cells; 8 or 16 bit, either byte order), with their axes; with --vs, the
                                             ones a tuned image changed, and the changed runs in none. Guesses: they
                                             are never edited, and --xdf saves them as a NEW XDF to check
  icarus checksums IMAGE.bin CHECKSUMS.toml  whether an image's checksums are right
  icarus diff ORIGINAL.bin TUNED.bin|VERSION.version.toml [--def DEF]
                                             what a tune (or a version) changed: byte ranges, and with a definition each
                                             map, cell by cell
  icarus version new ORIGINAL.bin TUNED.bin NAME [--def DEF] [--note TEXT]
                                             keep what a tune changes as a named version of the original: a small file of
                                             changes beside the vehicle's files (Custom tunes), never over another file
  icarus version list ORIGINAL.bin           \"stock\" (the original) and the versions kept for it
  icarus version image ORIGINAL.bin VERSION.version.toml [--out NEW.bin] [--def DEF | --checksums FILE]
                                             a version's full image as a NEW file, its checksums corrected where known
  icarus version rename ORIGINAL.bin VERSION.version.toml NEW_NAME
                                             give a version another name (never over another version)
  icarus version delete VERSION.version.toml remove a version's file (stock, the original, is never one)
  icarus image id IMAGE.bin [--vehicle VIN]  what an image says it is: its size and CRC-32, the runs in it shaped like
                                             calibration IDs and Toyota part numbers (8966x) with their offsets, the ECU
                                             family when markers make it certain (else unknown); with --vehicle (or for
                                             an image in a vehicle folder's OEM tunes or Custom tunes, that vehicle),
                                             whether one of the calibration IDs kept for that vehicle is in it as text
                                             (only the ID is compared, not the rest of the file; an ID too short or
                                             plain to look for is said). Read only; a file over 32 MiB, or one that is
                                             not a regular file, is refused
  icarus image list [VIN]                    each vehicle folder's images (OEM tunes, Custom tunes) with the calibration
                                             IDs found in them, and whether each holds one of that vehicle's

Vehicle, through an OBD adapter (read-only: nothing is cleared or written):
  icarus obd info  --adapter A               adapter, protocol, VIN, modules, calibration IDs, check-engine light, monitors
  icarus obd codes --adapter A               stored, pending and permanent trouble codes, per module
  icarus obd pids  --adapter A               the live values each module offers, and what they mean
  icarus obd live  --adapter A [PID...] [--every MS] [--count N] [--csv FILE] [--gps SOURCE] [--all] [--derived] [--raw]
                                             watch live values (PIDs in hex, e.g. 0C 05 06 07); Ctrl+C stops. --derived
                                             adds what the values asked for give: manifold vacuum in inHg (33 and 0B),
                                             AFR as lambda x 14.7 (44, 24/34, 28/38), each bank's total fuel trim
                                             (06+07, 08+09) and the gear by ratio (0C and 0D, with the vehicle's garage
                                             gears: named once the ratio has held for 3 readings). With --csv on a
                                             real vehicle it holds the recording lock while it writes (refused
                                             while another recording holds it)
                                             --raw asks each value once and shows the answer's bytes, also of a value
                                             Icarus has no formula for (e.g. 6D)
  icarus record [--adapter A] [--auto [--off-after SECS]] [--quiet] [--gps SOURCE|none] [--no-modules]
                [--watch-list NAME] [--watch NAME]... [--accel SOURCE [--mount x=right,y=forward,z=up]]
                                             record a drive (~/Documents/Icarus/logs, as the window's Record drive):
                                             every value the vehicle offers, the fast ones every sweep, and each
                                             module's own values (the set obd data would choose) in turn, their answers
                                             kept. The module values on a watch list are read every sweep, two requests
                                             a sweep: the list --watch-list names (everyday, hills, snow or one of mine
                                             in the window's Settings), else the one marked for every recording; --watch
                                             adds a name to it (whole words of a name, again for each), or alone
                                             watches only the names given (none alone: nothing). Said at the start,
                                             with the rows a second after 10 s. From now until Ctrl+C or SIGTERM;
                                             --auto waits for the adapter and for the engine to run, and ends each
                                             drive once the engine has been off
                                             or the adapter gone for SECS (120). The adapter is held by this program
                                             alone, and while a drive is recorded (through adapter drops, not while
                                             it waits for the engine) it holds the recording lock, which keeps the
                                             window off every other real adapter (the window's Record drive and obd
                                             live --csv hold it too). Without --adapter or ICARUS_ADAPTER, the
                                             remembered adapter is opened only while the device there names itself an
                                             OBD adapter; name one by its stable name
                                             (/dev/serial/by-id/...@115200). With none to use, --auto waits for one.
                                             While another program records the vehicle, it waits (no polling) and
                                             starts once that recording ends. Adapter glitches do not end it; an
                                             engine started again goes into a part file. A sound and a desktop
                                             notification when it starts, stalls (no rows for 10 s), resumes and
                                             stops, unless --quiet or ICARUS_QUIET=1. GPS
                                             positions, elevation and speed as the window's GPS setting says;
                                             --gps SOURCE (as icarus gps takes it; --gps listen waits for my phone to
                                             connect or send over the USB tether, TCP or UDP) for this run, --gps
                                             none for none.
                                             Whether it has positions is said at the start and in the file's # gps:
                                             line; a GPS missing or without a fix never holds the drive up.
                                             --accel records a phone's accelerometer too (phyphox, free, with its
                                             remote access on: phyphox for the phone on the USB tether, or
                                             phyphox:HOST[:PORT]), every sample in a file of its own in the
                                             Acceleration folder beside the drive. Its
                                             service: systemctl --user enable --now icarus-record
  icarus accel [--accel phyphox[:HOST[:PORT]]|sim] [--mount x=right,y=forward,z=up] [--seconds N]
                                             checks a phone's accelerometer at rest (about 9.81 m/s2 in all) and
                                             whether the mounting named fits what it reads
  icarus record redecode FILE.csv [--set SET] [--year YYYY] [--out NEW.csv]
                                             a recording's module values decoded again from its kept answers with the
                                             set as it is now (a better definition), into a new file
  icarus obd scan  --adapter A [--make NAME] [--sweep]
                                             find every module (ABS, airbags, cluster...): identity and trouble codes,
                                             as dealer tools do. The make comes from the VIN (or --make, see icarus
                                             vehicles); --sweep tries every request ID from 700 to 7F7 (slower;
                                             never 7DF, a known answer ID such as 7E8-7EF, or an answer ID heard in
                                             the sweep: a module is found wherever it answers from, not only at +8)
  icarus obd asbuilt ID[/ANSWER] --adapter A [--set SET]
                                             one module's as-built configuration block (22 DE00 on, read only), saved
                                             in the vehicle's folder: the backup before any configuration change;
                                             never an airbag module ([--make NAME] when the VIN does not say it; beside
                                             a VIN that says another make, both makes' gates hold); a
                                             chassis or driver-assist module (ABS, steering, radar, camera...) only
                                             by the identifiers its file in the vehicle's module-data set lists
  icarus obd module ID[.ADDRESS][/ANSWER] --adapter A [--discover [--set SET] [--make NAME]]
                                             one module (request ID in hex: 7B0, 713/77D, 18DA30F1; 750.40 is the
                                             module behind the gateway at 750 with address byte 40): identity and codes.
                                             --discover also asks what it has, with reads only (paced, 336 more
                                             requests at most): every code it can set (19 0A), its identification block
                                             (22 F180 to F1FF without the VIN's, the serial number's and the repair
                                             shop's identifiers; a VIN in another value is masked) and, on a make whose
                                             profile says its modules keep them (Toyota's), its local identifiers by
                                             their bit maps (21 00, 20, 40...) with up to 16 neighbors the maps leave
                                             out. Only a module Icarus knows: one the make's profile names or the
                                             vehicle's module-data set gives a kind. A module at an address nothing
                                             names, one known or calling itself an airbag, occupant, immobilizer,
                                             smart-key or certification module, and one of unknown kind where it could
                                             be the airbag module get identity and codes only, with the reason; a
                                             chassis or driver-assist module has the block and the local identifiers
                                             read only by what its file in the set lists. --make names the make where
                                             the VIN does not; beside a VIN that says another, both makes' gates hold
  icarus obd data [MODULE...] --adapter A [--set SET] [--year YYYY] [--find TEXT] [--every MS --count N] [--csv FILE]
                  [--all-years] [--all] [--refused] [--raw] [--variant MODULE=FILE]
                                             each module's own values (a dealer tool's data list: transmission fluid
                                             temperature, knock correction...) from a module-data set (icarus data), in
                                             US units where those are the custom (ICARUS_UNITS=us|metric). Read-only:
                                             services 21 and 22 only, paced, never 7DF or an answer ID, airbag modules
                                             identity only; requests that need a session are listed, never sent. --all
                                             asks again what the vehicle refused before. --raw adds each answer's
                                             bytes (they can hold a serial number). A value that cannot be true of
                                             this vehicle (its fuel, its distance, its temperatures) says why. The
                                             set is chosen by the
                                             VIN's make, the model year and the model (icarus garage); with one of them
                                             unknown, none is guessed: --set. Ctrl+C ends --every, keeping what was
                                             learned. A module with several files in the set (variants) is read by
                                             the one its identity matches; with none, by the one chosen with
                                             --variant MODULE=FILE (kept for the vehicle)
  icarus obd data --check MODULE VALUE_ID [--note TEXT] --adapter A
                                             mark a value as checked on this vehicle (it read right against a gauge)
  icarus obd suggest [MODULE...] --adapter A [--set SET] [--seconds N (60)]
                                             what a set's unnamed bytes (a capture's placeholders) are: the standard
                                             values and the set's requests read in turn (the same gates and pacing as
                                             obd data), and each byte or pair of bytes (unsigned or signed, a pair high
                                             or low byte first, the way named) that rises and falls with a standard
                                             value (r 0.98 or more over 20 reads) suggested as it, with its scale and how
                                             strong the guess is; a value that hardly moved (under 600 rpm, 9.3 mph,
                                             10.8 °F, 2.2 psi between its 10th and 90th percentile) is said so instead. A
                                             byte that J1979's own scaling (A-40, A*100/255, (A*256+B)/4...) turns into a
                                             value is suggested by scaling; neighboring bytes each following one value
                                             with offsets of their own are a guessed per-cylinder set; the rest are
                                             classed (constant, counter, a few bits, analog). Each line typed while it
                                             reads is a mark (\"driver door open\", then Enter): a bit or byte that
                                             changed near every mark of a name and at no other time is suggested as
                                             that. Guesses to check; nothing is named. The run's timed reads go into the
                                             vehicle's Logs folder (suggest-DATE.txt). Keep the engine running and the
                                             values moving; do each marked thing twice or more
  icarus obd suggest [MODULE...] --from FILE... [--set SET]
                                             the same over runs kept so, or a capture's transcript CSV (icarus import
                                             btlog|buslog --transcript), pooled, with no adapter: short runs on several
                                             days add up. --set names the bytes the set already covers
  icarus obd dbc [FILE] [--reads RUN] [--frames CAPTURE] [--store NAME]
                                             labels proposed for the unnamed bytes of RUN (a file obd suggest kept, or a
                                             capture's transcript CSV): a counter, a total, or a standard value under a
                                             usual scaling, each with what it rests on. With CAPTURE (a bus log of the same
                                             drive) also for the bus's own frames, by the names of FILE, a DBC file you
                                             downloaded, where it has them. Kept as the list NAME (\"latest\") for icarus
                                             data proposals and confirm; no adapter is opened
  icarus obd checklist [--step N --speed MPH [--who driver|passenger|afterward] [--at SECONDS]]
                                             the safe list of things to do and mark while reading; with --step, one mark
                                             (locked while the vehicle moves)

Module data (definition files; nothing is sent to a vehicle):
  icarus import obdb FILE.json [--name SET] [--make NAME] [--model WORDS] [--dry-run] [--replace]
                                             import a vehicle's OBDb signal set you downloaded (github.com/OBDb, e.g.
                                             Toyota-Tacoma/signalsets/v3/default.json) into ~/.config/icarus/data/SET.
                                             OBDb's data is CC BY-SA 4.0: Icarus ships none of it, and shows its
                                             attribution wherever its values appear
  icarus import abrp FILE.json [--name SET] [--make NAME] [--model WORDS] [--dry-run] [--replace]
                                             an electric or hybrid vehicle's PID list from A Better Routeplanner
                                             (github.com/Iternio-Planning-AB/ev-obd-pids, e.g. hkmc/Ioniq5.json):
                                             battery charge, health, current, voltage, temperatures (Apache-2.0)
  icarus import btlog FILE [--name SET] [--make NAME] [--transcript OUT.csv] [--keep-vin] [--dry-run] [--replace]
                                             learn from another app at work: a phone's Bluetooth log (idevicebtlogger,
                                             pcap or PacketLogger .pklg) of an app talking to its ELM327/STN adapter.
                                             Each identifier a module answered on a data read (21, 22) becomes a
                                             request with one unnamed placeholder value, not verified, its answers kept
                                             as samples (icarus data SET --sample); everything else the app sent
                                             (identity reads 1A, writes, tests, routines, clearing, security access) is
                                             listed, never imported. --transcript writes the timed requests and answers
                                             as CSV (- for stdout, the summary then on stderr), to match against a
                                             screen recording. Kept: only the OBD conversation; Bluetooth addresses,
                                             device names, link keys and other channels are never written; VINs are
                                             masked unless --keep-vin
  icarus import buslog FILE [the same options]
                                             the same from a bus log: icarus bus watch --raw (through a Y-splitter, while
                                             another tool works) or candump; either name reads either kind of file
  icarus import ddt ECU.xml [--name SET] [--make NAME] [--dry-run] [--replace]
                                             a DDT2000 ECU file you have (Renault, Dacia, Nissan; Renault's material,
                                             never shipped): its reading requests (22, 21, 1A) and their values, all
                                             marked unverified; K-line modules and anything that writes are left out
  icarus data [SET] [--module ID] [--find TEXT] [--sample] [--refused]
                                             the sets, or one set's modules, requests and values (--sample decodes the
                                             sample answers a file carries, and with three or more puts each byte in a
                                             class: constant, counter, a few bits, analog)
  icarus data get MAKE [MODEL] | --adapter A   gets a vehicle's set from OBDb (github.com/OBDb, CC BY-SA 4.0) and
                                             imports it; only the make and model are sent, never the VIN
  icarus data get --all                        keeps every set of OBDb's, for use without the internet and for guests
  icarus data check FILE.toml [--make NAME]  whether a hand-written module file is right, and what Icarus would send
                                             (with the make's profile, as on the vehicle)
  icarus data name SET MODULE VALUE_ID --name TEXT [--id NEW_ID] [--keep] [--byte N] [--bit N] [--bits N]
                   [--signed|--unsigned] [--low-byte-first|--high-byte-first] [--mul X] [--div X] [--add X]
                   [--unit U] [--kind number|text|hex]
                                             name a value of a set learned from a capture (its placeholder RAW_...):
                                             where it sits in the answer and how it scales (--low-byte-first: whole
                                             bytes, 16 bits or more from bit 0, kept low byte first; --unsigned and
                                             --high-byte-first undo them); --keep keeps the placeholder
                                             and adds the named value beside it (one answer, several values). The file
                                             is checked and written back; the samples show what it decodes to
  icarus data proposals [--store NAME]       the labels icarus obd dbc proposed for unnamed bytes, numbered, each with what
                                             it rests on (NAME: the list icarus obd dbc --store kept; all without it)
  icarus data confirm SET N --name TEXT [--id NEW_ID] [--store NAME]
                                             keep proposal N of a list (\"latest\" without --store) under the name you type:
                                             the value is added to SET with the proposal's bytes and scaling. SET is one
                                             made from a capture or a sweep. It is not checked: compare it on the vehicle,
                                             then mark it (icarus obd data --check)

Bus (watching only: nothing is sent onto the bus):
  icarus bus watch (--adapter A | --can can0) [--seconds N] [--raw] [--diagnostic] [--dbc FILE]
                                             every ID with its rate and changing bytes, diagnostic messages in words, and
                                             actuator tests another tool runs, as entries for the vehicle's file. A is also
                                             slcan:/dev/ttyACM0[@baud][#bitrate] (an SLCAN adapter, opened listen-only);
                                             --diagnostic keeps only IDs 700-7FF (another tool's requests and the answers),
                                             for a bus busier than an ELM/STN adapter's serial link carries; --dbc names the
                                             signals of a CAN database (.dbc) in each ID's last frame
  icarus learn (--adapter A | --can can0) [--seconds N] [--ask-sarina]
                                             learn from another tool working on the vehicle (a Y-cable on the OBD port):
                                             type what you are about to do in it and press Enter (a mark), then do it;
                                             \"stop\" or Ctrl+C ends. The settings and tests it changed come out named by
                                             your marks, saved with everything seen in the vehicle's Logs folder;
                                             --ask-sarina (only when Sarina is installed) has Sarina read the session
                                             and say what Sarina makes of it

Recorded drives (~/Documents/Icarus/logs and each vehicle's Logs folder; only the files are read):
  icarus logs compare A B [C...] [--min-rows N]
                                             two drives or more at matching conditions (warm, closed loop, engine
                                             running): each bank's total fuel trim by air flow, and timing by engine
                                             speed and load, side by side with each group's row count and the difference
                                             from the first. A group under N rows (10) is thin, never summarized. A
                                             recording is a file's path or its name in the logs folders; each is shown
                                             with the fuel it ran on (worked out from the fuel log by its # vehicle: and
                                             # began: lines; else its # fuel: line)
  icarus logs compare --by-fuel [A B...] [--vin VIN] [--min-rows N]
                                             the same with the drives pooled by their estimated blend (91 E0, 88 E8...),
                                             the highest octane first: the recordings given, else the vehicle's (its
                                             Logs and the shared folder, another vehicle's drives left out)
  icarus logs compare --by-calibration [A B...] [--vin VIN] [--min-rows N]
                                             the same with the drives pooled by the calibration each ran (its
                                             # calibration: line: the calibration IDs and CVNs read when it was
                                             connected to), the one that ran first the one the others are measured
                                             against: before and after a tune or a dealer reflash
  icarus logs wot FILE [--vin VIN] [--pedal 90] [--throttle 70] [--margin 0.03]
                                             each full-throttle stretch (the accelerator pedal at 90 % or more, or the
                                             throttle position at 70 % or more, for a second or longer) with commanded
                                             lambda beside what each bank's front wide-band sensor measured, as lambda
                                             and as an AFR (lambda x 14.7), and the pedal and throttle during it; a
                                             bank 0.03 lambda or more leaner than commanded in 3 judged rows in a row
                                             (half a second or longer) is flagged LEAN, a stretch with fewer rows says
                                             too few to judge; a limiter's fuel cut and the rows a second either side of
                                             it are left out; a drive with no such stretch says so
  icarus channels [add NAME UNIT FORMULA | remove NAME]
                                             values of my own from a formula, for every vehicle, as
                                             icarus channels add Boost psi '({0B} - {33}) * 0.1450377': in braces a
                                             standard value's number in hex (metric), or a recording's column by its
                                             name. They show in the charts, logs derived, logs mlg, Live data and obd
                                             live --derived; one with an input missing says which
  icarus logs mlg FILE [--out OUT.mlg] [--with-gps]
                                             a recording as a MegaLogViewer log (.mlg), beside it unless --out says
                                             where, never over a file; where the vehicle was (GPS) is left out unless
                                             --with-gps is given
  icarus logs derived FILE [--vin VIN]       values worked out from a recording: manifold vacuum (barometric less
                                             manifold pressure, inHg), AFR (lambda x 14.7), each bank's total fuel
                                             trim, and the time in each gear: as the transmission reports it when the
                                             recording holds its gear value, the gear by ratio (engine speed, corrected
                                             road speed and the ratios entered with garage gears; never guessed) as a
                                             cross-check, or alone when it does not
  icarus replay --def DEF --stock STOCK.bin --edited EDITED.bin --log FILE --map TABLE --x COLUMN [--y COLUMN] [--limiter TITLE]
                                      a drive's points through the stock and the edited table, risks flagged (a preview, not an engine simulation)
  icarus logs histogram FILE IMAGE.bin DEF TABLE [--x COLUMN] [--y COLUMN] [--value COLUMN] [--min-hits 10] [--clamp]
                                             a recording on a map's or a curve's own axes, as the image has them: how
                                             many readings fell in each cell (each counted in the cell whose breakpoints
                                             it is nearest to) and, with --value, that column's mean in each cell with
                                             --min-hits readings of it or more; --x and --y name the recording's columns
                                             along the table's columns and rows (each said with its unit beside the
                                             axis's own; nothing is converted); readings warming up, in fuel cut while
                                             coasting or with the engine at 400 rpm or under are left out and counted,
                                             readings past the ends of the axes are counted and left out (--clamp:
                                             counted in the edge cells), a reading without an axis value is never a cell
  icarus logs experiment NAME A B [--min-seconds 60] [--vin VIN]
                                             an A/B question (A and B each a fuel tag, \"91 E0\" or \"87 E10\", matched on
                                             each drive's estimated blend, or recordings separated by commas), kept in
                                             the vehicle's folder: for each engine speed and load group, the seconds each
                                             side has at those conditions and what driving is still missing (\"40 s more
                                             at 60-80 % load, 1,800-2,600 rpm, on 87 E10\"), or done.
                                             icarus logs experiment NAME runs it again; without NAME, the kept ones
  icarus logs observed [A B... | --vin VIN] [--by-fuel] [--min-count 10] [--csv DIR]
                                             observed maps: what the engine computer did in the recordings given (each
                                             drive once; else the vehicle's, as compare --by-fuel scans them),
                                             reconstructed from the values it reported, never its calibration itself:
                                             ignition timing and knock retard, intake and exhaust cam timing, commanded
                                             and measured lambda by engine speed and load; the commanded throttle by
                                             pedal and engine speed (the drive-by-wire map); shift points (road speed at
                                             each shift and lock-up change, corrected by the vehicle's saved tires, by
                                             pedal band); the speed limiter and the rev limit seen. Warm, running rows
                                             only; each table reads one column over every recording; each cell is a
                                             median with its count, blank under --min-count readings (not trustworthy).
                                             --by-fuel shows each table per blend side by side with the differences;
                                             --csv writes each table to a CSV file in a new folder in DIR, named for now
                                             (never over files written before; refused inside a git repository). A
                                             table whose columns no recording holds is skipped and said so. Only the
                                             files are read
  icarus logs speedo FILE                    how far the speed the vehicle reports (PID 0D; the dash needle may differ)
                                             is off, over a whole drive recorded with GPS (the GPS setting, or
                                             icarus record --gps):
                                             reported speed = k x GPS speed a moment earlier, fitted by least squares
                                             over every GPS fix above 19 mph with the lag tried from -0.5 to 1.5 s; the
                                             error in percent, the lag (good to half a row) and the spread in mph. Too
                                             few fixes: a message, no figure
  icarus logs limits FILE                    what limited the vehicle with the pedal held open, each as what it looks
                                             like, with its time, speed in mph and the readings that say so: the speed
                                             limiter (the throttle held back, or cuts, at the recording's highest
                                             speed), the rev limit (engine speed flat at its highest, bouncing, cut or
                                             throttled), the throttle held back anywhere else. None found says how long
                                             one would have had to last to show at the recording's pace. Also in a
                                             drive's summary
  icarus logs events FILE                    each change of a state-like value (a lock, a door, the gear, 4WD, cruise,
                                             the A/C clutch: read as words, or a whole number with no unit, at most 8
                                             values, not a counter) with its time, the speed, engine speed and the other
                                             states then; a change counts once it holds for two reads. A drive
                                             recording or an obd data --every --csv file. Also in a drive's summary

Pulls (a rough dyno from the engine speed and road speed the vehicle gives; reads only; nothing is sent beyond what Icarus reads
anyway, ICA-122): an estimate with a stated error band, for comparing runs, never for a number to quote. Pull only on a closed
course, and never run past the rev limiter.
  icarus dyno setup [--vin VIN] [--weight LB --area SQFT --cd CD] [--crr 0.012] [--rotating PCT] [--limit RPM]
                                             the vehicle's weight with driver and fuel, frontal area, drag and rolling
                                             resistance, kept per vehicle (dyno.toml in its folder); with none given, shows them
  icarus dyno pull --adapter A [--vin VIN] [--label TEXT] [--gps SOURCE] [--seconds N] [--no-limit]
                                             polls only engine speed and road speed, as fast as the link answers (1 to 300 seconds, 40 without
                                             --seconds), stops 300 rpm under the rev limit saved with setup --limit (needed, or
                                             --no-limit; the limit cannot stop the driver, who lifts), and works the
                                             pull into wheel hp and lb-ft against rpm (speed from rpm through the saved tires and
                                             gear ratios when the gear holds), corrected for air (IAT and baro, SAE J1349 style)
  icarus dyno log FILE [--vin VIN] [--label TEXT] [--prefer-gps] [--nosave]
                                             the same for each pull found in a drive recording
  icarus dyno list [--vin VIN]               the runs kept, with their error bands
  icarus dyno compare BEFORE AFTER [--vin VIN]
                                             two runs side by side: whether the change is larger than the bands together

RealDash (live values to a dashboard app over TCP; read-only towards the vehicle, ICA-245):
  icarus realdash serve --adapter A [--bind ADDR[:PORT]] [--every MS] [--count N]
                                             RealDash CAN frames (0x44, ids 3200 to 3203) to RealDash on a phone, tablet or Pi dash.
                                             Binds only the address I name, 127.0.0.1 without --bind
  icarus realdash xml [--out FILE]           the channel description file RealDash loads

Fuel (a vehicle's fill-ups, in fuel.toml in its folder; nothing is sent to a vehicle):
  icarus fuel add [--vin VIN] --grade 87 --ethanol 10 --gallons G [--odometer MI] [--date \"YYYY-MM-DD HH:MM\"]
                  [--note TEXT] [--tank GALLONS] [--before \"91 E0\"]
                                             log a fill-up (now unless --date). Each is taken to fill the tank, so the
                                             blend in it is estimated from the gallons added and what was left; the
                                             tank's size (--tank, once; a 2016-2023 Tacoma's 21.1 without it) is kept.
                                             --before, on the first fill-up logged only: what was in the tank before it,
                                             when I know (else that leftover is said to be unknown).
                                             A drive recorded after it names that tank and the blend (# fuel: line)
  icarus fuel list [--vin VIN]               the fill-ups, each with the tank's estimated blend after it

Interfaces:
  icarus doip find HOST[:PORT] [--seconds 2]
                                             the DoIP entities (a newer VW, Audi or Volvo gateway on an
                                             Ethernet OBD cable) at that address: each one's VIN, logical
                                             address, EID and GID. Read-only; a vehicle identification request
                                             on UDP port 13400, nothing else
  icarus doip find --broadcast [--seconds 2] the same asked of every host on the local network: a broadcast goes out
                                             only with --broadcast
  icarus devices                             the tuners and interfaces plugged in (SCT, COBB, HP Tuners, CP210x/FTDI
                                             cables...), what each is and whether Icarus can open it; nothing is sent
  icarus --version                           which Icarus this is (icarus version is the versions of a map)
  icarus doctor [--adapter A]                check my setup in one go: adapters and who may open them (the uucp
                                             group, the udev rule), Bluetooth and a paired OBD adapter, who holds an
                                             adapter, notices and tones, the installed version, units, the Read-Only
                                             list and where the files are; each with a verdict and what to do. With
                                             --adapter, the adapter's own ID, chip and serial speed (reads only;
                                             refused while a recording or another program has it). Changes nothing
  icarus cables [VEHICLE]                    which cable each job needs: codes and live data, module data, bus
                                             watching, ECU read and ECU flash, \"capable\" or \"not capable\" with why
                                             for each adapter Icarus knows (its buses, pins, J2534, wired, voltage,
                                             listen-only, how Linux reaches it, driven / recognized / untested).
                                             VEHICLE: \"2018 Toyota Tacoma\" or a VIN in the garage; none: any OBD-II
                                             vehicle. Advice only: nothing that writes reads it, and a flash's own
                                             preflight decides
  icarus doctor --adapter A --reset-protocol sets an ELM327 or OBDLink adapter's stored protocol back to automatic
                                             (ATSP00) and says what it answered: an adapter setting, not a vehicle
                                             write; nothing goes to the vehicle and none needs to be connected. Only
                                             an adapter named here, one that talks (not listen only), never a CAN
                                             interface or J2534 cable, never in a read-only session

Tools:
  icarus gps [--gps SOURCE] [--seconds 15] [--position]
                                             what a GPS receiver hears: the fix, each satellite's signal, and what that
                                             says about the receiver and its antenna. SOURCE: /dev/ttyACM0[@baud] (USB,
                                             9600 unless given), bt:MAC, tcp:HOST:PORT (a phone sharing its GPS),
                                             phone[:PORT] (a phone on the USB tether: its address found in the routing
                                             table, port 10110 unless given), listen[:PORT] (a phone on the USB
                                             tether that connects or sends to this laptop: Icarus waits on the
                                             laptop's tether address, TCP and UDP, port 10110 unless given, and says
                                             whether it is waiting, connected (TCP) or receiving (UDP), and from
                                             where; the firewall rules letting the phone in, TCP and UDP, are mine
                                             to add) or sim; ICARUS_GPS sets a default.
                                             Positions only on screen, and only with --position
  icarus gps speed --adapter A [--gps SOURCE] [--seconds 10]
                                             GPS speed against the vehicle's own (PID 0D), once a second, then how far
                                             the vehicle's reads off (the speedometer check without typing)
  icarus tires STOCK NEW [--gear 3.909] [--speed 65]
                                             what new tires do to the speedometer and gearing, and which regear restores it

For an assistant:
  icarus mcp [--adapter A]                   a read-only MCP server on stdin/stdout (codes explained, a vehicle check,
                                             every module's codes, tires and gears) for Sarina or another assistant; the
                                             adapter is --adapter, else ICARUS_ADAPTER (an OBD adapter or a CAN interface,
                                             can:can0). Nothing that clears or tests is offered

Vehicles:
  icarus vin VIN [--nhtsa]                   what a VIN says: where it was built, maker, model year, check digit;
                                             --nhtsa adds model, engine and drive from NHTSA (sends the VIN to NHTSA)
  icarus recalls \"2017 Toyota Tacoma\"        recalls on record at NHTSA (sends only year, make and model)
  icarus vehicles                            the makes Icarus knows (one editable file each)
  icarus garage [VIN \"2017 Toyota Tacoma 3.5L V6\"]
                                             name a vehicle (searches and parts links use it), or list the named ones
  icarus garage tires VIN STOCK INSTALLED [--at wheels|transmission] [--gear 3.91 --installed 4.88]
                       [--measured 1.05]     save a vehicle's tires (and regear) for its corrected speed in obd live
                                             and Live data; --measured: real speed over its reading, by GPS or a measured
                                             mile, in place of the sizes' figure; VIN off forgets it
  icarus garage gears [VIN] FIRST SECOND... [--axle 3.91] [--tire 265/70R17] [--revs-per-mile 640]
                                             enter a vehicle's transmission ratios (first gear first) and axle ratio
                                             from its service manual, kept in gearing.toml in its folder: the gear
                                             by ratio is worked out from them (logs derived, obd live --derived, Live
                                             data). Without ratios: what is entered; off forgets it
  icarus garage pedal [VIN] PERCENT|off      what the accelerator pedal reads once it counts as floored on this vehicle
                                             (many sensors stop near 70 %, not 100): used by logs wot, the Drive logs
                                             page and dyno log in place of 90
  icarus garage calibrations [VIN]           every calibration this vehicle's modules have reported (calibration IDs
                                             and CVNs, read each time Icarus connects), with when each was first and
                                             last seen (calibrations.toml in its folder)
  icarus garage history VIN                  when each trouble code came and went on this vehicle (every reading of its
                                             codes is kept in its folder, Logs/codes-history.tsv)
  icarus garage export VIN FILE [--encrypt | --passphrase-file FILE]
                                             the vehicle's folder (reports, recordings, tunes, services) and what I told
                                             Icarus of it as one file for another computer; --encrypt asks for a
                                             passphrase, without one the file holds the VIN for anyone to read. Module
                                             backups are never in it
  icarus garage import FILE [--passphrase-file FILE] [--keep-mine]
                                             bring such a file into this computer's garage. Nothing of mine is written
                                             over: a file here with other contents stops it, --keep-mine keeps mine and
                                             brings only what is missing
  icarus garage read-only VIN on|off         a vehicle's Read-Only switch: on, Icarus clears, tests and changes nothing
                                             on it (the same switch as on the Garage page)
  icarus garage session-reads VIN on|off     on, icarus obd data reads the module data that needs the extended session
                                             (10 03) inside it, then puts the module back (10 01); never the programming
                                             session, never on a Read-Only vehicle or in a guest session; off by default
  icarus garage service [VIN] add KIND [--miles N] [--date YYYY-MM-DD[ HH:MM]] [--note TEXT]
                                             log a service in the vehicle's maintenance.toml (KIND: oil, spark-plugs,
                                             air-filter, fluids, brakes, tire-rotation, sensor, fuel, other with a note);
                                             the VIN may be left out when the garage holds one vehicle
  icarus garage service [VIN] list | interval KIND --miles N --months M | due [--miles N]
                                             the services logged; a kind's interval (KIND off: none); what is due by
                                             miles or months
  icarus garage service [VIN] compare KIND|DATE [--drives 3] [--min-rows 10]
                                             the last drives recorded before a service against the first ones after it
                                             (as logs compare: trims by air flow, timing by speed and load; misfire
                                             counts when the recordings carry them)
  icarus garage service [VIN] odometer [--adapter A]
                                             odometer readings to confirm (a recording's; the vehicle's own with
                                             --adapter: A6 or its module-data set's). Read only, never changed

Head units (nothing is sent to a vehicle):
  icarus headunit [TEXT] [--vehicle \"2017 Toyota Tacoma 3.5L V6\"]
                                             which head unit a model ID, software version, part number or update file's
                                             name tells of, as its own version screen shows it: who made it, how it is
                                             updated, whether owners have a tool for it, what to be careful of, each
                                             with its source. --vehicle: the units its maker lists for it. Alone: every
                                             unit Icarus knows. It is only named, never opened or changed
  icarus headunit file FILE.kwi [--unit MODEL_ID]
                                             what a Toyota Entune 3.0 update file is for: Model ID, version, notes, parts,
                                             and whether its contents look encrypted; --unit: whether it is for that unit
                                             (one for another unit ends in an error). Only looked at, never unpacked

Trouble codes:
  icarus dtc CODE... [--vehicle \"2017 Toyota Tacoma 3.5L V6\"] [--make toyota]
                                             what a code means, where to start, the parts usually involved, links to look
                                             it up and to find parts (no vehicle needed)
  icarus obd codes --adapter A               the vehicle's codes, each explained, and the freeze frame
  icarus obd tests --adapter A               actuator tests known for this vehicle (fan, throttle, pumps...)
  icarus obd services --adapter A            service routines known for this vehicle (relearns, resets, TPMS, coding)
  icarus obd service \"NAME\" --adapter A --yes
                                             run one (its conditions, the battery and the Read-Only switch checked
                                             first; coding only over a cable; logged)
  icarus obd test NAME --adapter A [--value PERCENT] [--seconds N] [--yes]
                                             run one: asks first, checks its conditions, stops after N seconds or Ctrl+C
                                             and hands control back to the module (sim:off = the simulated engine off)
  icarus obd settings --adapter A            module settings known for this vehicle and their values now (reads only)
  icarus obd setting NAME VALUE --adapter A [--yes]
                                             change one to one of its named values, or a numeric one to a number with
                                             its unit (45mph, 72F; bare only where the unit does not convert, such as
                                             seconds; refused outside its range): asks first, needs
                                             a wired adapter, engine off and parked; the value before is kept in the
                                             vehicle's Logs folder and the new one read back
  icarus obd setting-undo NAME --adapter A [--yes]
                                             put it back to what it was before its last change
  icarus obd selftests --adapter A           on-board test results (Mode 06): each monitor's last measurement and limits,
                                             misfire counts per cylinder
  icarus obd charging --adapter A [--battery agm|flooded] [--seconds 20]
                                             battery and charging voltage judged for the battery fitted (engine running:
                                             charging; engine off after sitting: state of charge)
  icarus obd charging --crank --adapter A [--battery agm|flooded] [--maker-min V] [--seconds 30]
                                             a cranking test: engine off, then start it when told; the lowest voltage
                                             and the drop, judged by the battery maker's figure or rules of thumb, kept
                                             in the vehicle's folder; only voltage reads while cranking
  icarus obd clear --adapter A [--module ID] [--yes]
                                             clear codes (every OBD-II module, or one): saves a report first, engine off
  icarus obd report --adapter A [--scan] [--out FILE] [--low-battery]
                                             everything in one Markdown report (~/Documents/Icarus/reports); --scan adds
                                             every module. With the engine off and the battery under 11 V no long read
                                             starts (report, scan, data, live...); --low-battery reads anyway
  icarus obd health --adapter A              how everything looks, beside this vehicle's own earlier checks: failed
                                             codes (OBD-II and each module's), monitors not yet run, misfire counts
                                             (Mode 06, and the module data's), total fuel trim per bank at a warm idle
                                             (and at a cruise, when driving) and the gap between banks; drift said in
                                             words (a trim moved 5 points or more). Reads only; kept in the vehicle's
                                             folder (Logs/health-history.jsonl)
  icarus obd egr --adapter A                 EGR diagnosis: commanded against actual EGR (PIDs 2C/2D, or 69 on newer
                                             diesels), EGR temperature (6B), the engine computer's own EGR test results
                                             (Mode 06) judged, and each stored, pending or permanent EGR code explained
                                             in plain words with what it checks. Reads only
  icarus obd egr --stand                     what a factory engine computer expects outside its vehicle, so its EGR
                                             works on an engine stand (no adapter needed; docs/EGR-STAND.md)
  icarus obd ssm --adapter A [--csv FILE] [--secs N]
                                             a Subaru's own values over its SSM protocol: knock correction, learned
                                             timing, boost, wastegate... those its engine computer says it has, beside
                                             OBD-II's where it gives the same one. Reads only, on a Subaru's VIN only,
                                             over CAN or the K-line. --csv records them until Ctrl+C or for --secs seconds
  icarus obd bench --adapter A [--secs 30] [--digit]
                                             how fast this adapter logs: for N seconds it reads what a recording reads
                                             every sweep, then says the values and requests a second, the mean, the
                                             95th-percentile and the longest answer time, timeouts and adapter errors,
                                             the adapter and the protocol. --digit (ELM327/STN) sends the response-count
                                             digit with the standard reads (010C1), to measure whether it helps; a
                                             request that fails with it is asked again without, three in a row turn it
                                             off (sim:engine, a simulated vehicle with one OBD-II module, tries it)

Bench ECM (a spare engine computer on a bench harness; read-only by construction):
  icarus bench check LABEL --adapter A [--volts LOW-HIGH] [--spread V]
                                             a check before any work on it, its baseline kept in
                                             ~/Documents/Icarus/Bench/LABEL/baseline-<UTC>.toml (sealed with its
                                             SHA-256; never under the donor's VIN; LABEL: letters, digits, spaces, '-',
                                             '_', '.', 64 at most, no '..' or '/', not starting or ending with a dot,
                                             never a VIN, and not one that differs from a folder there only by case).
                                             Asks first, each typed: the ECM's BOOT pin
                                             unconnected, the harness checked against the service information, the
                                             bench supply's current limit, the vehicle's own port empty and Bluetooth
                                             adapters off, the ECM out of any vehicle, the label's part number (and a
                                             meter's reading and the current draw, if I have them), at a terminal only:
                                             answers piped in are refused. The adapter must be named with --adapter
                                             (ICARUS_ADAPTER and the remembered one are not used) and be a cable on
                                             USB: Bluetooth, Wi-Fi, a pty or a link to an rfcomm port are refused before
                                             anything is opened. Protocol 6 is tried with ATTP6, not set with ATSP6
                                             (ATSP6 writes the adapter's stored protocol at once; an adapter whose memory
                                             function is on still stores a tried protocol that proves valid), and must
                                             be what the adapter says it is on: otherwise the check stops. Then about
                                             ten supply readings over ten seconds inside the window and steady
                                             (12.5-14.5 V, spreading under 0.2 V: Icarus's defaults, from no source),
                                             none of a vehicle's other modules answering (7B0, 780, 7C0, 7C4: one that
                                             does ends it, \"this is a vehicle, not a bench\"), and reads only:
                                             calibration IDs, CVNs, PIDs and info types offered by the Main and any Sub
                                             CPU, the VIN masked, the identity values, engine and road speed (both must
                                             be 0), PID 42 beside the adapter's reading, codes and monitors (never
                                             cleared), and this computer's charger and battery for information
  icarus ecu swap before LABEL --adapter A [--part N] [--photo FILE] [--backup VAULT-LABEL] [--status TX:RX:DID,...]
                  [--replacement-part N --replacement-bench BENCH-LABEL]
                                             a checklist before an engine computer swap, read-only (the bench check's
                                             allow-list, and 19 02): the installed ECM's calibration IDs and CVNs, VIN
                                             (masked), ECU names, the label's part number as typed, a photo's path, the
                                             codes of every module in the profile and the immobilizer-related ones
                                             (B2799), any listed read-only status of a key module (the identity reads only:
                                             the status reads do not ask the fence, the codes reads do), and whether a verified whole backup is in the vault (else
                                             a warning). With --replacement-part: its label number must be in the same
                                             hardware family (data with bulletin sources; an inference from the reflash
                                             bulletins), a bench baseline must exist (--replacement-bench) and its
                                             calibration IDs are checked against Toyota's published ones
                                             (~/.config/icarus/ecm-calibrations.toml, ids = [...]). Kept in
                                             ~/Documents/Icarus/Swaps/LABEL, outside any repository
  icarus preflight --external LABEL --adapter A [--seconds 8] [--speed-error PERCENT] [--limiter MPH]
                                             checks around an outside tool's flash (VF Tuner's WiFlash, a dealer's
                                             reflash); reads only, never a permission. Measured: the vehicle battery's
                                             level and steadiness over the window (Toyota's: 13.5 V held, never below
                                             11.8 V or above 16.0 V, T-SB-0134-16) and the calibration ID and CVN,
                                             each pass or FAIL (a reading that cannot be taken fails). Everything that
                                             belongs to the flashing laptop and its link is listed as confirm, for me
                                             to confirm. Then it says to disconnect Icarus. Kept in
                                             ~/Documents/Icarus/Swaps/LABEL for the after
  icarus preflight --external --after LABEL --adapter A [--speed-error PERCENT] [--limiter MPH] [--tires-changed]
                                             reads the calibration again and says in words which ID or CVN changed,
                                             and the change in speed error and limiter (figures I type; ICA-115/116 are
                                             not built). --tires-changed: the flash changed the ECU's tire size or axle
                                             ratio, so the saved tire factor (tires.toml) is made 1.0 (this computer
                                             only), or every corrected figure would be corrected twice
  icarus ecu swap after LABEL --adapter A    reads again and sets it beside the before: \"VIN differs: Toyota VIN write
                                             needed\", \"B2799: Toyota registration needed\", and Toyota's steps (the VIN
                                             written with Techstream, the ECU communication ID registered per TIS, B2799
                                             cleared). Icarus performs none of them; key and pairing registration stay
                                             Toyota's
  icarus ecu recover --adapter A [--swap LABEL] [--where bench] [--boot asserted|released] [--backup VAULT-LABEL]
                  [--bench-tried yes]        the recovery ladder's advisor (docs/RECOVERY.md): reads only, names the next
                                             rung from what the ECU answers (silent, programming-only, a wrong identity,
                                             codes); a cable on USB; performs no rung
  icarus bench list                          every baseline kept, by label, with its calibration IDs and whether it is
                                             as written (its SHA-256)
  icarus bench compare A B                   what changed from A to B (each a label, for its newest baseline, or a
                                             file: a path with a '/' in it or a name ending in .toml):
                                             a calibration ID or CVN changed (\"reprogrammed\"), codes added and
                                             removed, the supply's drift, the current draw typed in
  --bench LABEL, on any obd command: a bench session. Read-only as with --read-only; nothing is kept under the VIN (no
  vehicle folder, record, code history or module-data state, nothing sent to NHTSA). What obd info, codes, scan and
  module (with --discover too) print is kept as COMMAND-<UTC>.txt under ~/Documents/Icarus/Bench/LABEL, every VIN in it
  masked; other obd commands' printed output is not kept there. Logs and a report saved without --out go there too

  The adapter A: sim (a simulated vehicle), /dev/ttyUSB0[@baud] (on Windows COM3[@baud]: icarus devices lists them), bt:AA:BB:CC:DD:EE:FF[#channel] (paired Bluetooth, such as
  an OBDLink MX+), tcp:host:port (Wi-Fi), can:can0 or can0 (a Linux CAN interface such as a CANable: Icarus speaks
  ISO-TP over it itself), doip:HOST[:PORT][#TARGET] (a vehicle over Ethernet, DoIP: read-only; port 13400 and the
  gateway's own logical address unless given; the tester's address is 0E80 unless ICARUS_DOIP_TESTER sets another).
  BMW's F-series Ethernet is BMW's own HSFZ, not DoIP, and is not supported.
  ICARUS_ADAPTER sets a default.

  replay:FILE as the adapter: no vehicle, a capture played back (a phone's Bluetooth log, a bus log, or a session
  written by --record). Each request is answered as the capture's module answered it, in recorded order and starting
  over when it runs out; what the capture does not hold is NO DATA. VINs and serial numbers are masked as the file
  loads, so the vehicle is not known from its VIN: name a set with --set and a make with --make. Nothing is written
  to a replay (a recorded \"done\" to a write is never said again) and nothing of it is kept as a vehicle's.
  sim:replay=FILE is the simulated vehicle answering its live values from a drive recording (a CSV of icarus record
  or obd live --csv), in the recording's own time.

  --record FILE, on a command that asks a vehicle (obd ..., record): writes the session's requests and answers to
  FILE when the command ends (Ctrl+C ends the command and still writes it), as a text transcript replay:FILE plays
  back. The VIN and the serial numbers Icarus knows are masked; what else a module said stays, so look through a
  recording before sharing it. A file that is there is never replaced unless --record-replace says so; the folder
  must be there and must not be inside a git repository. CAN only.

  --read-only, on any command (or ICARUS_READ_ONLY=1): this run clears, tests and changes nothing on any vehicle, whatever
  VIN it gives and whatever its Read-Only switch says (a spare ECM on the bench, a friend's vehicle). Reads all work.

  --guest, on any command: a friend's vehicle leaves nothing on this computer. Nothing of it is written (no vehicle
  folder, no code or health history, no record, no recording, no log, nothing learned; obd report shows the report,
  and --out FILE or obd live --csv FILE still write where I say), and the run is read-only as with --read-only. The
  action log keeps one line that a guest session ran, with no VIN.

  --make NAME on obd clear, test, service, setting and setting-undo (and the lists tests, services, settings): a bench
  ECU's make (a profile's own name: icarus vehicles), for this run's connection only, and only when its VIN reads blank
  (none, all 0s, spaces or F's, or not 17 characters); any other VIN refuses it (a VIN that names a make must agree,
  one that names no profile keeps the caution). Said in every confirmation and the action log; the airbag list and the
  key modules' fence hold whatever it says.";

fn main() -> ExitCode {
    icarus_obd::backup::install_guard();
    icarus_obd::ifacelock::set_purpose("the icarus command line");
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // --read-only anywhere on the line: this run clears, tests and changes nothing on any vehicle (ICA-192), as with
    // ICARUS_READ_ONLY=1, which the lock reads itself
    if take_flag(&mut args, lock::SESSION_FLAG) {
        lock::hold_session_read_only();
    }
    // --bench LABEL on an obd command (ICA-194): a bench session, read-only, its results under the label's folder
    if let Err(e) = take_bench(&mut args) {
        eprintln!("icarus: {e}");
        return ExitCode::FAILURE;
    }
    // --guest anywhere on the line (ICA-172): nothing of the vehicle is written, and the run is read-only; the action
    // log keeps one line that a guest session ran, when the command reaches a vehicle
    if take_flag(&mut args, icarus_obd::guest::FLAG) {
        icarus_obd::guest::hold();
        if let Some(through) = guest_through(&args) {
            icarus_obd::audit::guest_session(&through);
        }
    }
    // --record FILE anywhere on the line (ICA-127): the session's requests and answers, written when the command ends
    let recording = match take_record(&mut args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("icarus: {e}");
            return ExitCode::FAILURE;
        }
    };
    let r = run(&args);
    let r = match recording {
        Some(to) => save_recording(r, to),
        None => r,
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("icarus: {}", folders::words(&e));
            ExitCode::FAILURE
        }
    }
}

/// The session recording `--record FILE` asked for (ICA-127): every link a command opens is recorded onto it
/// (`open_link`), and it is written when the command ends.
static RECORDING: std::sync::OnceLock<icarus_obd::replay::Tape> = std::sync::OnceLock::new();

/// Takes `--record FILE` and `--record-replace` out of `args`, wherever they stand: the file to record this run's
/// session into and whether it may replace one that is there. Everything that would lose the session is refused here,
/// before any adapter is opened: a command that asks a vehicle nothing through a link Icarus records (`recordable`),
/// and a file that may not be written (`Destination::reserve`: there already, its folder missing or not mine to write
/// in, inside a git repository, a guest session). From here on Ctrl+C ends the command instead of the program, so the
/// session up to it is written (`actuator::catch_interrupt_once`: a second Ctrl+C ends the program as always).
fn take_record(args: &mut Vec<String>) -> Result<Option<icarus_obd::replay::Destination>, String> {
    let replace = take_flag(args, "--record-replace");
    let Some(i) = args.iter().position(|a| a == "--record") else {
        return if replace {
            Err("--record-replace goes with --record FILE".into())
        } else {
            Ok(None)
        };
    };
    if i + 1 >= args.len() || args[i + 1].starts_with("--") {
        return Err("--record needs the file to write the session to (--record FILE)".into());
    }
    let file = std::path::PathBuf::from(args.remove(i + 1));
    args.remove(i);
    recordable(args)?;
    let to = icarus_obd::replay::Destination::reserve(&file, replace)?;
    let _ = RECORDING.set(icarus_obd::replay::Tape::new());
    actuator::catch_interrupt_once();
    Ok(Some(to))
}

/// Whether the command on this line is one a session recording can be made of: it asks a vehicle's modules through
/// a link (`icarus obd ...`, `icarus record`). Watching the bus, learning, the assistant's server and everything that
/// asks no vehicle are refused before they start, not told afterwards that nothing was recorded.
fn recordable(args: &[String]) -> Result<(), String> {
    let (cmd, sub) = (
        args.first().map(String::as_str),
        args.get(1).map(String::as_str),
    );
    match (cmd, sub) {
        (Some("record"), Some("redecode")) => {}
        (Some("obd" | "record"), _) => return Ok(()),
        _ => {}
    }
    Err(format!(
        "--record keeps what a command asks a vehicle's modules (icarus obd ..., icarus record); icarus {} asks them \
         nothing through a link Icarus records, so there is no session to write",
        // the command's own words only, never a value from the line (a VIN, a file)
        [
            cmd,
            sub.filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase()))
        ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
    ))
}

/// Writes the run's session recording once the command has ended, however it ended (what was asked up to an error
/// or a Ctrl+C is a session too). A command that asked no vehicle wrote nothing to record: that is an error, not an
/// empty file. When the command failed and the recording could not be written either, both are said.
fn save_recording(
    r: Result<(), String>,
    to: icarus_obd::replay::Destination,
) -> Result<(), String> {
    let tape = RECORDING
        .get()
        .ok_or("--record: no recording was started")?;
    let saved = recording_saved(tape, to);
    match (r, saved) {
        (r, Ok(())) => r,
        (Ok(()), Err(e)) => Err(e),
        (Err(command), Err(recording)) => Err(format!("{command}\nicarus: {recording}")),
    }
}

/// The tape written to its file, and what the person is told of it: how many requests, and, when the session ran
/// longer than a tape holds, that the file is not the whole session.
fn recording_saved(
    tape: &icarus_obd::replay::Tape,
    to: icarus_obd::replay::Destination,
) -> Result<(), String> {
    if tape.is_empty() {
        return Err(
            "--record: this command asked a vehicle nothing through a link Icarus records, so no file was written"
                .into(),
        );
    }
    let file = to.path().display().to_string();
    let n = tape
        .save(to)
        .map_err(|e| format!("--record: the session was not written: {e}"))?;
    eprintln!(
        "Session recorded: {n} request(s) in {file} (the VIN and the serial numbers Icarus knows are masked; look \
         through it before sharing it; --adapter replay:{file} plays it back)"
    );
    if tape.lost() > 0 {
        eprintln!(
            "note: the recording is not the whole session: it holds the first {n} request(s), and {} more came after \
             a recording was full",
            tape.lost()
        );
    }
    Ok(())
}

/// The link `link`, recorded when this run has `--record FILE`.
fn recorded(link: Box<dyn Link>) -> Result<Box<dyn Link>, String> {
    match RECORDING.get() {
        Some(tape) => Ok(Box::new(icarus_obd::replay::Recorder::new(
            link,
            tape.clone(),
        )?)),
        None => Ok(link),
    }
}

/// Refuses `--record` on a command that speaks to the adapter itself rather than through a link (`what`: `obd bench
/// --digit`): its conversation is not one a recording holds.
fn not_recorded(what: &str) -> Result<(), String> {
    match RECORDING.get() {
        Some(_) => Err(format!(
            "--record keeps what a command asks the vehicle's modules; {what} speaks to the adapter itself, and is not recorded"
        )),
        None => Ok(()),
    }
}

fn run(args: &[String]) -> Result<(), String> {
    dry_run_known(args)?;
    match args.first().map(String::as_str) {
        Some("def") => cmd_def(&args[1..]),
        Some("show") => cmd_show(&args[1..]),
        Some("diff") => cmd_diff(&args[1..]),
        Some("find") => hunt::cmd_find(&args[1..]),
        Some("find-maps") => hunt::cmd_find_maps(&args[1..]),
        Some("set") => cmd_set(&args[1..]),
        Some("checksums") => cmd_checksums(&args[1..]),
        Some("version") => cmd_version(&args[1..]),
        Some("image") => image::cmd_image(&args[1..]),
        Some("obd") => cmd_obd(&args[1..]),
        Some("bench") => bench::cmd_bench(&args[1..]),
        Some("backup") => backup::cmd_backup(&args[1..]),
        Some("ecu") => ecu::cmd_ecu(&args[1..]),
        Some("doip") => doip::cmd_doip(&args[1..]),
        Some("vin") => cmd_vin(&args[1..]),
        Some("vehicles") => cmd_vehicles(),
        Some("headunit") => cmd_headunit(&args[1..]),
        Some("dtc") => cmd_dtc(&args[1..]),
        Some("garage") => cmd_garage(&args[1..]),
        Some("bus") => cmd_bus(&args[1..]),
        Some("learn") => cmd_learn(&args[1..], icarus_obd::fence::current()),
        Some("tires") => cmd_tires(&args[1..]),
        Some("logs") => cmd_logs(&args[1..]),
        Some("replay") => cmd_replay(&args[1..]),
        Some("fuel") => fuel::cmd_fuel(&args[1..]),
        Some("channels") => tuning::cmd_channels(&args[1..]),
        Some("dyno") => dyno::cmd_dyno(&args[1..]),
        Some("realdash") => realdash::cmd_realdash(&args[1..]),
        Some("gps") => gps::cmd_gps(&args[1..]),
        Some("accel") => accel::cmd_accel(&args[1..]),
        Some("recalls") => cmd_recalls(&args[1..]),
        Some("import") => data::cmd_import(&args[1..]),
        Some("data") => data::cmd_data(&args[1..]),
        Some("record") => record::cmd_record(&args[1..]),
        Some("mcp") => mcp::serve(&args[1..]),
        Some("devices") => cmd_devices(),
        Some("doctor") => cmd_doctor(&args[1..]),
        Some("preflight") => preflight::cmd_preflight(&args[1..]),
        Some("cables") => {
            print!(
                "{}",
                cables_text(&args[1..], &icarus_obd::vehicles::current())?
            );
            Ok(())
        }
        // `icarus version` is a map's versions; the program's own is asked by the flag only
        Some("-V" | "--version") => {
            println!("icarus {}", icarus_obd::doctor::BUILD_VERSION);
            Ok(())
        }
        Some("-h" | "--help" | "help") | None => {
            println!("{}", folders::words(HELP));
            Ok(())
        }
        Some(other) => Err(format!("unknown command {other:?}\n\n{HELP}")),
    }
}

/// Refuses `--dry-run` with a command that has none (ICA-310), before it does anything: every command's options are read
/// by one reader (`parse_args`), which took the flag anywhere, and a command that
/// ignored it did the real thing.
fn dry_run_known(args: &[String]) -> Result<(), String> {
    let word = |i: usize| args.get(i).map_or("", String::as_str);
    let has = |f: &str| args.iter().any(|a| a == f);
    let known = match (word(0), word(1)) {
        ("set" | "import", _) => true,
        // getting every set imports nothing: there is nothing to try
        ("data", "get") => !has("--all"),
        _ => false,
    };
    if !has("--dry-run") || known {
        return Ok(());
    }
    Err(format!(
        "icarus {} has no --dry-run: nothing was done",
        word(0)
    ))
}

/// What a guest run is said to have gone through in the action log (ICA-172), when its command reaches a vehicle: the
/// command's own words only ("icarus obd codes"), never a value from the line (a VIN, an adapter's address).
fn guest_through(args: &[String]) -> Option<String> {
    let cmd = args.first().map(String::as_str)?;
    if !matches!(cmd, "obd" | "bus" | "learn" | "record" | "mcp") {
        return None;
    }
    let sub = args
        .get(1)
        .filter(|s| {
            cmd == "obd"
                && !s.starts_with('-')
                && s.chars().all(|c| c.is_ascii_lowercase() || c == '-')
        })
        .map(|s| format!(" {s}"))
        .unwrap_or_default();
    Some(format!("icarus {cmd}{sub}"))
}

/// Takes `--bench LABEL` out of `args`, wherever it stands, and makes the run a bench session under that label
/// (`bench::hold`, which holds the session floor): only on an `icarus obd` command, the label checked first.
fn take_bench(args: &mut Vec<String>) -> Result<(), String> {
    let flag = icarus_obd::bench::FLAG;
    let Some(i) = args.iter().position(|a| a == flag) else {
        return Ok(());
    };
    let label = args
        .get(i + 1)
        .filter(|l| !l.starts_with("--"))
        .cloned()
        .ok_or("--bench needs the bench ECM's label (--bench spare-ecm-1)")?;
    args.drain(i..i + 2);
    if args.iter().any(|a| a == flag) {
        return Err("one --bench a run".into());
    }
    if args.first().map(String::as_str) != Some("obd") {
        return Err(
            "--bench LABEL goes with an icarus obd command (a bench session); icarus bench check takes the label \
             itself"
                .into(),
        );
    }
    icarus_obd::bench::hold(&label)
}

/// Takes every `flag` out of `args`, wherever it stands; whether there was one.
fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != flag);
    args.len() != before
}

/// Positional arguments and `--name value` options.
struct Args {
    pos: Vec<String>,
    opts: Vec<(String, String)>,
}

fn parse_args(a: &[String], with_value: &[&str]) -> Result<Args, String> {
    parse_args_with(a, with_value, &[])
}

/// `parse_args` with boolean flags that belong to one command only (so another command's `--after VALUE` is not
/// swallowed as a flag).
fn parse_args_with(a: &[String], with_value: &[&str], flags: &[&str]) -> Result<Args, String> {
    let mut out = Args {
        pos: vec![],
        opts: vec![],
    };
    let mut i = 0;
    while i < a.len() {
        if [
            "--sweep",
            "--scan",
            "--yes",
            "--dry-run",
            "--replace",
            "--sample",
            "--refused",
            "--all-years",
            "--all",
            "--check",
            "--keep-vin",
            "--position",
            "--keep",
            "--signed",
            "--auto",
            "--quiet",
            "--no-modules",
            "--by-fuel",
            "--by-calibration",
            "--derived",
            "--digit",
            "--raw",
            "--clamp",
            "--discover",
            "--low-battery",
            "--low-byte-first",
            "--high-byte-first",
            "--unsigned",
            "--crank",
            "--reset-protocol",
            "--tsv",
            "--smooth",
            "--partial",
            "--force",
            "--broadcast",
            "--delta",
            "--percent",
            "--be",
            "--le",
            "--nosave",
            "--prefer-gps",
            "--no-limit",
            "--charger",
            "--stand",
            "--emissions-ok",
            "--with-axes",
            "--with-gps",
        ]
        .contains(&a[i].as_str())
            || flags.contains(&a[i].as_str())
        {
            out.opts.push((a[i][2..].to_string(), "yes".into()));
            i += 1;
            continue;
        }
        if let Some(name) = a[i].strip_prefix("--") {
            if !with_value.contains(&name) {
                return Err(format!("unknown option --{name}"));
            }
            let v = a.get(i + 1).ok_or(format!("--{name} needs a value"))?;
            out.opts.push((name.to_string(), v.clone()));
            i += 2;
        } else {
            out.pos.push(a[i].clone());
            i += 1;
        }
    }
    Ok(out)
}

impl Args {
    fn opt(&self, name: &str) -> Option<&str> {
        self.opts
            .iter()
            .rev()
            .find(|o| o.0 == name)
            .map(|o| o.1.as_str())
    }
}

/// `icarus headunit file FILE [--unit MODEL_ID]` (ICA-288): what an update file holds, and whether it is for the unit. One
/// for another unit is an error, so a script stops there.
fn headunit_file(rest: &[String]) -> Result<(), String> {
    use icarus_obd::unitfile;
    let a = parse_args(rest, &["unit"])?;
    let [file] = a.pos.as_slice() else {
        return Err("usage: icarus headunit file FILE.kwi [--unit MODEL_ID]".into());
    };
    let u = unitfile::read(std::path::Path::new(file))?;
    println!("{file}");
    for l in unitfile::lines(&u) {
        println!("  {l}");
    }
    println!("Only looked at: nothing was decrypted, unpacked, changed or run.");
    match a.opt("unit") {
        None => println!(
            "Before using it, compare {} with the Model ID on the unit's own Software Update screen (--unit does it).",
            u.model
        ),
        Some(m) if unitfile::fits(&u, m)? => {
            println!("It is for {}, the unit you named.", u.model)
        }
        Some(m) => {
            return Err(format!(
                "NOT FOR THIS UNIT: the file is for {}, the unit is {m}. Do not install it",
                u.model
            ))
        }
    }
    Ok(())
}

/// `icarus headunit [TEXT] [--vehicle "2017 Toyota Tacoma"]` (ICA-287): which head unit it is and what is known of it.
fn cmd_headunit(rest: &[String]) -> Result<(), String> {
    use icarus_obd::headunit;
    if rest.first().is_some_and(|w| w == "file") {
        return headunit_file(&rest[1..]);
    }
    let a = parse_args(rest, &["vehicle"])?;
    let show = |name: &str, u: &headunit::Unit| {
        println!("{name}");
        for l in headunit::lines(u) {
            println!("  {l}");
        }
        println!();
    };
    if a.pos.is_empty() && a.opt("vehicle").is_none() {
        for u in headunit::units() {
            println!("{}\n  {}", u.name, u.place);
        }
        println!("\nicarus headunit TEXT names one from what its screen says.");
        return Ok(());
    }
    if !a.pos.is_empty() {
        let text = a.pos.join(" ");
        match headunit::identify(&text) {
            Some(n) => show(
                &match &n.level {
                    Some(l) => format!("{} ({l})", n.unit.name),
                    None => n.unit.name.clone(),
                },
                &n.unit,
            ),
            None => println!(
                "\"{text}\" is not a head unit Icarus knows. icarus headunit alone lists those it does, and where each says \
                 what it is.\n"
            ),
        }
    }
    if let Some(v) = a.opt("vehicle") {
        let units = headunit::of_vehicle(v);
        if units.is_empty() {
            println!("Icarus knows of no head unit listed for \"{v}\" (year, make and model are needed).\n");
        } else {
            println!("Listed for \"{v}\" by its maker; it may have another one. Its own screen says which:\n");
        }
        for u in &units {
            show(&u.name, u);
        }
    }
    println!("{}", headunit::NEVER);
    Ok(())
}

/// A TunerPro (.xdf), ASAM (.a2l), EcuFlash or RomRaider (.xml) or WinOLS (.csv, .json, script) definition.
fn load_def(path: &str) -> Result<Definition, String> {
    let p =
        icarus_core::def::load(std::path::Path::new(path)).map_err(|e| format!("{path}: {e}"))?;
    if !p.skipped.is_empty() {
        eprintln!(
            "note: {} element(s) of {path} were left out (first: {})",
            p.skipped.len(),
            p.skipped[0]
        );
    }
    Ok(p.definition)
}

fn load_image(path: &str, def: Option<&Definition>) -> Result<Vec<u8>, String> {
    let b = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if let Some(size) = def.and_then(|d| d.image_size) {
        if size != b.len() {
            eprintln!("note: the definition is for a 0x{size:X}-byte image; {path} is 0x{:X} bytes. Check they belong together.", b.len());
        }
    }
    Ok(b)
}

fn kind_name(k: &Kind) -> &'static str {
    match k {
        Kind::Table(t) if t.z.rows > 1 && t.z.cols > 1 => "map",
        Kind::Table(_) => "curve",
        Kind::Constant(_) => "value",
        Kind::Flag(_) => "switch",
    }
}

/// `icarus def export DEF --xdf OUT.xdf [--partial] [--force]` (ICA-148): a definition written as a TunerPro XDF.
/// Refused: an element the XDF cannot hold (each named, no file made); OUT one of the files the definition was read
/// from, a symbolic link, or already there without --force; and, without --partial, a definition of which some
/// elements would be missing from the XDF: those Icarus did not read, and those resting on a check that is open (an
/// XDF cannot stop TunerPro editing them). --partial writes the XDF without them, listing each; it never writes one of
/// the second kind.
fn cmd_def_export(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["xdf"])?;
    let usage = "usage: icarus def export DEF.xdf|.a2l|.xml --xdf OUT.xdf [--partial] [--force]";
    let ([path], Some(out)) = (args.pos.as_slice(), args.opt("xdf")) else {
        return Err(usage.into());
    };
    let (p, files) = icarus_core::def::load_with_files(std::path::Path::new(path))
        .map_err(|e| format!("{path}: {e}"))?;
    let (def, gated) = icarus_core::xdf::leave_out(&p.definition);
    let mut missing: Vec<String> = p
        .skipped
        .iter()
        .map(|s| format!("{s} (not read by Icarus)"))
        .collect();
    missing.extend(gated);
    if !missing.is_empty() {
        let list: String = missing.iter().map(|s| format!("\n  {s}")).collect();
        if args.opt("partial").is_none() {
            return Err(format!(
                "{} element(s) of {path} would be missing from {out}:{list}\nNothing was written. Pass --partial to \
                 write the XDF without them.",
                missing.len()
            ));
        }
        if def.elements.is_empty() {
            return Err(format!(
                "every element of {path} would be missing from {out}:{list}\nNothing was written."
            ));
        }
        eprintln!(
            "note: {out} is written without {} element(s) of {path}:{list}",
            missing.len()
        );
    }
    let sources: Vec<&std::path::Path> = files.iter().map(|f| f.as_path()).collect();
    icarus_core::xdf::save(
        &def,
        &sources,
        std::path::Path::new(out),
        args.opt("force").is_some(),
    )?;
    println!(
        "Wrote {out}: {} element(s) of {path} as a TunerPro definition.",
        def.elements.len()
    );
    Ok(())
}

fn cmd_def(a: &[String]) -> Result<(), String> {
    if a.first().map(String::as_str) == Some("export") {
        return cmd_def_export(&a[1..]);
    }
    let args = parse_args(a, &["find"])?;
    let [path] = args.pos.as_slice() else {
        return Err("usage: icarus def DEF.xdf|.a2l [--find TEXT]".into());
    };
    let def = load_def(path)?;
    if let Some(text) = args.opt("find") {
        for e in def.find(text) {
            println!(
                "{:<7} {}{}",
                kind_name(&e.kind),
                e.title,
                if e.description.is_empty() {
                    String::new()
                } else {
                    format!("  ({})", e.description)
                }
            );
        }
        return Ok(());
    }
    println!(
        "{}",
        if def.title.is_empty() {
            "(untitled definition)"
        } else {
            &def.title
        }
    );
    if !def.description.is_empty() {
        println!("{}", def.description.lines().next().unwrap_or(""));
    }
    if def.base_offset != 0 {
        println!(
            "Addresses: file offset = address {} 0x{:X}",
            if def.base_subtract { "-" } else { "+" },
            def.base_offset
        );
    }
    let count = |k: &str| {
        def.elements
            .iter()
            .filter(|e| kind_name(&e.kind) == k)
            .count()
    };
    println!(
        "{} maps, {} curves, {} values, {} switches",
        count("map"),
        count("curve"),
        count("value"),
        count("switch")
    );
    let mut cats: Vec<(String, usize)> = Vec::new();
    for c in def.elements.iter().flat_map(|e| e.categories.iter()) {
        match cats.iter_mut().find(|x| &x.0 == c) {
            Some(x) => x.1 += 1,
            None => cats.push((c.clone(), 1)),
        }
    }
    cats.sort();
    if !cats.is_empty() {
        println!("\nCategories:");
        for (c, n) in cats {
            println!("  {c:<32} {n}");
        }
    }
    Ok(())
}

fn print_element(def: &Definition, rom: &Rom, e: &icarus_core::def::Element) -> Result<(), String> {
    println!("{} ({})", e.title, kind_name(&e.kind));
    if !e.description.is_empty() {
        println!("{}", e.description);
    }
    // in display units (ICA-142): the units setting, as for live values
    let us = icarus_core::moddata::units::us_customary();
    match &e.kind {
        Kind::Constant(d) => {
            let v = def.values(rom, d).map_err(|x| x.to_string())?;
            println!("{}", Shown::new(&d.units, us).both(v[0][0], d.decimals));
        }
        Kind::Flag(f) => println!(
            "{}",
            if def.flag(rom, f).map_err(|x| x.to_string())? {
                "on"
            } else {
                "off"
            }
        ),
        Kind::Table(t) => {
            let v = icarus_core::mapunits::table(def, rom, t, us).map_err(|x| x.to_string())?;
            let dec = v.values.decimals(t.z.decimals);
            if !v.values.unit.is_empty() {
                if v.values.converts() {
                    println!("values in {} (kept in {})", v.values.unit, t.z.units);
                } else {
                    println!("values in {}", v.values.unit);
                }
            }
            for (what, unit) in [("columns", &v.x_unit), ("rows", &v.y_unit)] {
                if !unit.is_empty() {
                    println!("{what} in {unit}");
                }
            }
            let w =
                v.x.iter()
                    .chain(v.y.iter())
                    .map(|s| s.len())
                    .chain(v.z.concat().iter().map(|n| fmt_num(*n, dec).len()))
                    .max()
                    .unwrap_or(4)
                    .max(4)
                    + 1;
            print!("{:>w$}", "", w = w);
            for x in &v.x {
                print!("{x:>w$}");
            }
            println!();
            for (r, row) in v.z.iter().enumerate() {
                print!("{:>w$}", v.y.get(r).map(String::as_str).unwrap_or(""));
                for n in row {
                    print!("{:>w$}", fmt_num(*n, dec));
                }
                println!();
            }
        }
    }
    Ok(())
}

fn cmd_show(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["rows", "cols"])?;
    let [image, defp, name] = args.pos.as_slice() else {
        return Err(
            "usage: icarus show IMAGE.bin DEF.xdf|.a2l NAME [--tsv [--rows A-B --cols C-D]]".into(),
        );
    };
    let def = load_def(defp)?;
    let rom = Rom::new(load_image(image, Some(&def))?);
    let e = def.element(name).map_err(|e| e.to_string())?;
    if args.opt("tsv").is_none() {
        if args.opt("rows").is_some() || args.opt("cols").is_some() {
            return Err("--rows and --cols choose the block --tsv writes".into());
        }
        return print_element(&def, &rom, e);
    }
    let Kind::Table(t) = &e.kind else {
        return Err(format!(
            "{} is not a table: --tsv writes a table with its axes",
            e.title
        ));
    };
    let block = block_arg(&args, &t.z)?;
    print!("{}", def.tsv(&rom, t, block).map_err(|e| e.to_string())?);
    Ok(())
}

/// A range of rows or columns from 0 ("3-7", or "3" for one), both ends included.
fn range_arg(text: &str, what: &str) -> Result<(usize, usize), String> {
    let num = |s: &str| {
        s.trim()
            .parse::<usize>()
            .map_err(|_| format!("--{what} is A-B or A (from 0), not {text:?}"))
    };
    match text.split_once('-') {
        Some((a, b)) => Ok((num(a)?, num(b)?)),
        None => num(text).map(|a| (a, a)),
    }
}

/// The block `--rows A-B --cols C-D` names in a table of `d`'s size: every row, or every column, for the one not given.
fn block_arg(args: &Args, d: &icarus_core::def::Data) -> Result<Block, String> {
    let whole = Block::whole(d);
    let rows = args
        .opt("rows")
        .map(|r| range_arg(r, "rows"))
        .transpose()?
        .unwrap_or((whole.top, whole.bottom));
    let cols = args
        .opt("cols")
        .map(|c| range_arg(c, "cols"))
        .transpose()?
        .unwrap_or((whole.left, whole.right));
    Ok(Block::new((rows.0, cols.0), (rows.1, cols.1)))
}

/// The operation `icarus set` asks of a block: VALUE, or one of --add, --scale, --smooth, --interpolate. None for a
/// single cell's VALUE (no block option given). VALUE and --add are read into the definition's units (`d`'s, ICA-142):
/// a unit after them ("70mph", "9F") converts, and a bare number is refused for a map whose unit `show` converts
/// (`Shown::read`); --scale is a percentage of the values as the definition keeps them.
fn block_op(
    args: &Args,
    value: Option<&String>,
    sh: &Shown,
    d: Option<&icarus_core::def::Data>,
) -> Result<Option<Op>, String> {
    let read = |v: &str, delta: bool| match d {
        Some(d) => sh.read(v, delta, false, d),
        None => v
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("{:?} is not a number", v.trim())),
    };
    let number = |k: &str, v: &str| {
        v.trim()
            .trim_end_matches('%')
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("--{k} takes a number, not {v:?}"))
    };
    let mut ops = Vec::new();
    if let Some(v) = args.opt("add") {
        ops.push(Op::Add(read(v, true).map_err(|x| format!("--add: {x}"))?));
    }
    if let Some(v) = args.opt("scale") {
        ops.push(Op::Scale(number("scale", v)?));
    }
    if args.opt("smooth").is_some() {
        ops.push(Op::Smooth);
    }
    if let Some(v) = args.opt("interpolate") {
        ops.push(Op::Interpolate(match v {
            "h" => Line::Horizontal,
            "v" => Line::Vertical,
            "plane" => Line::Plane,
            _ => return Err(format!("--interpolate is h, v or plane, not {v:?}")),
        }));
    }
    let block = args.opt("rows").is_some() || args.opt("cols").is_some() || !ops.is_empty();
    match (value, ops.len()) {
        (_, n) if n > 1 => {
            Err("one of --add, --scale, --smooth and --interpolate at a time".into())
        }
        (Some(_), 1) => {
            Err("a VALUE, or --add, --scale, --smooth or --interpolate: one or the other".into())
        }
        (None, 1) => Ok(ops.pop()),
        (Some(v), _) if block => Ok(Some(Op::Set(read(v, false)?))),
        _ => Ok(None),
    }
}

/// The checksum descriptions for a definition: --checksums FILE, else <definition>.checksums.toml beside it, else none.
fn load_checksums(
    defp: &str,
    given: Option<&str>,
    size: usize,
) -> Result<Vec<icarus_core::checksum::Spec>, String> {
    let path = match given {
        Some(p) => std::path::PathBuf::from(p),
        None => {
            let p = icarus_core::checksum::file_for(std::path::Path::new(defp));
            if !p.exists() {
                return Ok(vec![]);
            }
            p
        }
    };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    icarus_core::checksum::parse(&text, size).map_err(|e| format!("{}: {e}", path.display()))
}

/// `icarus set IMAGE DEF NAME VALUE --axis x|y --col N` (ICA-146): one breakpoint of a table's stored axis (`--col N`, or
/// `--row N` for the y axis, from 0). The other elements that read the same bytes are listed before the write, which
/// happens once; the breakpoints must stay rising. The same gates as any cell (limits, open checks), then the same way
/// of keeping the edit.
#[allow(clippy::too_many_arguments)]
fn set_axis_cmd(
    def: &Definition,
    rom: &mut Rom,
    e: &icarus_core::def::Element,
    args: &Args,
    axis: &str,
    value: Option<&String>,
    defp: &str,
    specs: &[icarus_core::checksum::Spec],
    image: &str,
) -> Result<(), String> {
    use icarus_core::def::{Axis, Side};
    let side = match axis.to_lowercase().as_str() {
        "x" => Side::X,
        "y" => Side::Y,
        _ => return Err("--axis is x (the columns' breakpoints) or y (the rows')".into()),
    };
    let Some(value) = value else {
        return Err("a VALUE for the breakpoint".into());
    };
    let Kind::Table(t) = &e.kind else {
        return Err(format!("{} is not a table: it has no axes", e.title));
    };
    let index = match (side, args.opt("col"), args.opt("row")) {
        (_, Some(c), None) | (Side::X, Some(c), Some(_)) => c,
        (_, None, Some(r)) => r,
        (Side::Y, Some(_), Some(r)) => r,
        (_, None, None) => {
            return Err("say which breakpoint with --col N (from 0; --row N also for y)".into())
        }
    }
    .parse::<usize>()
    .map_err(|_| "the breakpoint's position is a number (from 0)".to_string())?;
    let Some(d) = Definition::stored_axis(t, side) else {
        let what = match if side == Side::X { &t.x } else { &t.y } {
            Axis::Link { .. } => "its breakpoints are another element's values: edit that element",
            _ => "its breakpoints are positions or labels written in the definition",
        };
        return Err(format!(
            "{} has no stored {} axis: {what}",
            e.title,
            side.name()
        ));
    };
    let sh = Shown::new(&d.units, icarus_core::moddata::units::us_customary());
    let v = sh.reading(value, false, false, d)?.value;
    let before = def
        .values(rom, d)
        .map_err(|x| x.to_string())?
        .concat()
        .get(index)
        .copied();
    // everything that reads these bytes is named before the write
    let sharers = def
        .axis_sharers(e, side, index)
        .map_err(|x| x.to_string())?;
    if !sharers.is_empty() {
        println!(
            "This breakpoint is shared: the bytes are also read by {}.",
            sharers
                .iter()
                .map(|s| format!("\"{}\"", s.title))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    // worded as `set` words a refusal, so the window and the command say the same of a converted unit
    let stored = def
        .set_axis(rom, e, side, index, v)
        .map_err(|x| sh.refused(&icarus_core::block::Op::Set(v), d, &x.to_string()))?;
    println!(
        "{} {} axis [{index}]: {} -> {}{}",
        e.title,
        side.name(),
        before.map_or("-".to_string(), |b| sh.both(b, d.decimals)),
        sh.both(stored, d.decimals),
        if sharers.is_empty() {
            String::new()
        } else {
            " (written once; every table above shows it)".to_string()
        }
    );
    keep_edit(rom, def, defp, specs, image, args)
}

fn cmd_set(a: &[String]) -> Result<(), String> {
    let args = parse_args(
        a,
        &[
            "row",
            "col",
            "out",
            "checksums",
            "version",
            "note",
            "rows",
            "cols",
            "add",
            "scale",
            "interpolate",
            "from",
            "from-image",
            "from-def",
            "from-map",
            "axis",
            "reason",
        ],
    )?;
    let (image, defp, name, value) = match args.pos.as_slice() {
        [image, defp, name] => (image, defp, name, None),
        [image, defp, name, value] => (image, defp, name, Some(value)),
        _ => return Err("usage: icarus set IMAGE.bin DEF.xdf|.a2l NAME VALUE [--row R --col C] [--out NEW.bin | --version NAME [--note TEXT]] [--checksums FILE]\n       icarus set IMAGE.bin DEF NAME [VALUE] [--rows A-B --cols C-D] --add N | --scale P% | --smooth | --interpolate h|v|plane\n       icarus set IMAGE.bin DEF NAME --from FILE.tsv\n       icarus set IMAGE.bin DEF NAME --from-image OTHER.bin [--from-def DEF2] [--from-map NAME2] [--with-axes] [--dry-run]\n       icarus set IMAGE.bin DEF NAME VALUE --axis x|y --col N [--out NEW.bin | --version NAME]   (a table's stored breakpoint)".into()),
    };
    if args.opt("version").is_some() && args.opt("out").is_some() {
        return Err("--version keeps the change as a version (stock stays as it is); --out writes an image: one or the other".into());
    }
    let def = load_def(defp)?;
    let mut rom = Rom::new(load_image(image, Some(&def))?);
    let specs = load_checksums(defp, args.opt("checksums"), rom.len())?;
    let e = def.element(name).map_err(|e| e.to_string())?;
    if let Some(axis) = args.opt("axis") {
        return set_axis_cmd(&def, &mut rom, e, &args, axis, value, defp, &specs, image);
    }
    // values said in both units (ICA-142), the units setting's first as `icarus show` gives them; a value typed must
    // name its unit for a map whose unit is converted (`Shown::read`), so a number never means one unit on one machine
    // and another elsewhere
    let data = match &e.kind {
        Kind::Constant(d) | Kind::Table(icarus_core::def::Table { z: d, .. }) => Some(d),
        Kind::Flag(_) => None,
    };
    let sh = Shown::new(
        data.map_or("", |d| d.units.as_str()),
        icarus_core::moddata::units::us_customary(),
    );
    let op = block_op(&args, value, &sh, data)?;
    if let Some(other) = args.opt("from-image") {
        if value.is_some() || op.is_some() || args.opt("from").is_some() {
            return Err("--from-image copies the other image's map: no VALUE, --from or other operation with it".into());
        }
        if !copy_from_image(&def, &mut rom, e, &args, other, &sh)? {
            return Ok(());
        }
        return keep_edit(&rom, &def, defp, &specs, image, &args);
    }
    for k in ["from-def", "from-map", "with-axes"] {
        if args.opt(k).is_some() {
            return Err(format!("--{k} goes with --from-image OTHER.bin"));
        }
    }
    if args.opt("from").is_some() && value.is_some() {
        return Err("--from puts the file's values where its axes say: no VALUE with it".into());
    }
    if args.opt("from").is_some() || op.is_some() {
        if !set_block(&def, &mut rom, e, &args, op, &sh, value)? {
            return Ok(());
        }
        return keep_edit(&rom, &def, defp, &specs, image, &args);
    }
    let Some(value) = value else {
        return Err("a VALUE to set, --add, --scale, --smooth, --interpolate or --from".into());
    };
    let num = |k: &str| {
        args.opt(k)
            .map(|v| {
                v.parse::<usize>()
                    .map_err(|_| format!("--{k} is a number (from 0)"))
            })
            .transpose()
    };
    match &e.kind {
        Kind::Flag(f) => {
            let on = match value.to_lowercase().as_str() {
                "on" | "1" | "true" | "yes" => true,
                "off" | "0" | "false" | "no" => false,
                _ => return Err("a switch is on or off".into()),
            };
            def.set_flag(&mut rom, f, on).map_err(|e| e.to_string())?;
            println!("{}: {}", e.title, if on { "on" } else { "off" });
        }
        Kind::Constant(d) | Kind::Table(icarus_core::def::Table { z: d, .. }) => {
            // in the definition's units (a unit typed converted once); `set` stores the nearest value the cell holds
            let r = sh.reading(value, false, false, d)?;
            let v = r.value;
            let (row, col) = (num("row")?.unwrap_or(0), num("col")?.unwrap_or(0));
            if matches!(e.kind, Kind::Table(_))
                && (args.opt("row").is_none() || args.opt("col").is_none())
            {
                return Err(format!("{} is a table: say which cell with --row and --col (from 0; {} rows, {} columns)", e.title, d.rows, d.cols));
            }
            let before = def.values(&rom, d).map_err(|e| e.to_string())?
                [row.min(d.rows.saturating_sub(1))][col.min(d.cols.saturating_sub(1))];
            let stored = def
                .set(&mut rom, d, row, col, v)
                .map_err(|x| sh.refused(&Op::Set(v), d, &x.to_string()))?;
            if sh.converts() {
                println!(
                    "{} [{row}, {col}]: {} -> {}",
                    e.title,
                    sh.both(before, d.decimals),
                    sh.both(stored, d.decimals)
                );
            } else {
                println!(
                    "{} [{row}, {col}]: {} -> {} {}",
                    e.title,
                    fmt_num(before, d.decimals),
                    fmt_num(stored, d.decimals),
                    d.units
                );
            }
            if let Some(note) = sh.at_limit_note(&r, d) {
                // typed past a limit but shown as it: taken as the limit, and said
                println!(
                    "  (stored as {}: {} typed, {note})",
                    sh.both(stored, d.decimals),
                    value.trim()
                );
            } else if (stored - v).abs() > 1e-9 {
                // with both units: what was typed, and what it is in the definition's
                let (as_stored, asked) = if sh.converts() {
                    let asked = sh.describe(&Op::Set(v), d);
                    (
                        sh.both(stored, d.decimals),
                        format!(" to {}", asked.trim_start_matches("set to ")),
                    )
                } else {
                    (fmt_num(stored, d.decimals), String::new())
                };
                println!("  (stored as {as_stored}: the nearest value the cell can hold{asked})");
            }
        }
    }
    keep_edit(&rom, &def, defp, &specs, image, &args)
}

/// `icarus set` on a block (ICA-137): the operation asked (or the values of `--from`'s file, where its axes say) done to
/// element `e` through `Definition::edit_cells`, every cell changed said. False when no cell changed (nothing to keep).
/// `op` is in the definition's units (ICA-142; `sh` says it in both), as a file's values are (`show --tsv` writes
/// them so, and a file for a map whose values are shown converted must name its unit).
fn set_block(
    def: &Definition,
    rom: &mut Rom,
    e: &icarus_core::def::Element,
    args: &Args,
    op: Option<Op>,
    sh: &Shown,
    value: Option<&String>,
) -> Result<bool, String> {
    if args.opt("row").is_some() || args.opt("col").is_some() {
        return Err("--row and --col choose one cell; a block is --rows A-B and --cols C-D".into());
    }
    let d = match &e.kind {
        Kind::Table(icarus_core::def::Table { z: d, .. }) | Kind::Constant(d) => d,
        Kind::Flag(_) => return Err(format!("{} is a switch: on or off", e.title)),
    };
    let (block, op) = match (args.opt("from"), op) {
        (None, Some(op)) => (block_arg(args, d)?, op),
        (Some(file), None) if args.opt("rows").is_none() && args.opt("cols").is_none() => {
            let Kind::Table(t) = &e.kind else {
                return Err(format!(
                    "{} is not a table: --from reads a table with its axes",
                    e.title
                ));
            };
            let text = std::fs::read_to_string(file).map_err(|x| format!("{file}: {x}"))?;
            let (b, v) = def
                .from_tsv(rom, t, &text)
                .map_err(|x| format!("{file}: {x}"))?;
            (b, Op::Values(v))
        }
        _ => {
            return Err(
                "--from puts the file's values where its axes say: no VALUE, --rows, --cols or other operation with it"
                    .into(),
            )
        }
    };
    // a percentage scales the definition's values whatever is shown (a value typed here is in the definition's units
    // unless a unit is named), so the window's refusal of Scale on °C shown as °F does not apply here
    let changes = def
        .edit_cells(rom, e, block, &op)
        .map_err(|x| sh.refused(&op, d, &x.to_string()))?;
    // a VALUE typed past a limit but shown as it, taken at the limit: said
    let at_limit = match (&op, value) {
        (Op::Set(v), Some(text)) => sh
            .reading(text, false, false, d)
            .ok()
            .filter(|r| r.value == *v)
            .and_then(|r| sh.at_limit_note(&r, d))
            .map(|note| format!(", {} typed: {note}", text.trim())),
        _ => None,
    }
    .unwrap_or_default();
    let cells = block.rows() * block.cols();
    let others = if matches!(op, Op::Values(_)) {
        "already held the value pasted, as near as the cell stores it"
    } else {
        "unchanged"
    };
    println!(
        "{}, rows {}-{}, columns {}-{}: {}{at_limit} ({} cell(s) changed, {} {others})",
        e.title,
        block.top,
        block.bottom,
        block.left,
        block.right,
        sh.describe(&op, d),
        changes.len(),
        cells - changes.len()
    );
    for c in &changes {
        if sh.converts() {
            println!(
                "  [{}, {}]: {} -> {}",
                c.row,
                c.col,
                sh.both(c.old, d.decimals),
                sh.both(c.new, d.decimals)
            );
        } else {
            println!(
                "  [{}, {}]: {} -> {} {}",
                c.row,
                c.col,
                fmt_num(c.old, d.decimals),
                fmt_num(c.new, d.decimals),
                d.units
            );
        }
    }
    if changes.is_empty() {
        println!("Nothing changed: no file written.");
    }
    Ok(!changes.is_empty())
}

/// `icarus set --from-image` (ICA-280): the map `e` copied from the image (or version) `other`, read with my definition
/// or its own (`--from-def`), under its own name there (`--from-map`). Every cell that changes or is marked is said.
/// False when nothing changes.
fn copy_from_image(
    def: &Definition,
    rom: &mut Rom,
    e: &icarus_core::def::Element,
    args: &Args,
    other: &str,
    sh: &Shown,
) -> Result<bool, String> {
    let (Kind::Table(icarus_core::def::Table { z: d, .. }), true) = (
        &e.kind,
        args.opt("row").is_none() && args.opt("col").is_none(),
    ) else {
        return Err(
            "--from-image copies a table, or the block of it --rows A-B and --cols C-D choose"
                .into(),
        );
    };
    let path = std::path::Path::new(other);
    icarus_obd::backup::refuse_secret(path)?;
    let own = args.opt("from-def").map(load_def).transpose()?;
    let their_def = own.as_ref().unwrap_or(def);
    let theirs = Rom::new(if icarus_core::version::is_version_file(path) {
        icarus_core::version::load(path)?.apply(rom.original())?
    } else {
        load_image(other, Some(their_def))?
    });
    let element = their_def
        .element(args.opt("from-map").unwrap_or(&e.title))
        .map_err(|x| format!("in the other image: {x}"))?;
    let some = args.opt("rows").is_some() || args.opt("cols").is_some();
    let block = some.then(|| block_arg(args, d)).transpose()?;
    let from = icarus_core::copymap::From {
        def: their_def,
        rom: &theirs,
        element,
    };
    let plan = def
        .copy_plan(rom, e, from, block, args.opt("with-axes").is_some())
        .map_err(|x| format!("not copied: {x}"))?;
    println!(
        "{}, from \"{}\" in {other}: {}",
        e.title,
        element.title,
        plan.summary()
    );
    for a in &plan.axes {
        let list = |v: &[f64]| {
            v.iter()
                .map(|n| icarus_core::def::said_num(*n, 0))
                .collect::<Vec<_>>()
                .join(" ")
        };
        println!(
            "  {} breakpoints: {} -> {}",
            a.side.name(),
            list(&a.mine),
            list(&a.result)
        );
    }
    let said = |v: f64| {
        if sh.converts() {
            sh.both(v, d.decimals)
        } else {
            format!("{} {}", fmt_num(v, d.decimals), d.units)
                .trim_end()
                .to_string()
        }
    };
    for (r, row) in plan.cells.iter().enumerate() {
        for (c, x) in row.iter().enumerate() {
            if x.result == x.mine && !x.held && !x.limited {
                continue;
            }
            let mut marks = String::new();
            if x.held {
                marks += "  (outside their range: the value at its edge)";
            }
            if x.limited {
                marks += &format!(
                    "  (theirs is {}: past what this table takes, held at {})",
                    said(x.theirs),
                    said(x.result)
                );
            }
            println!(
                "  [{}, {}]: {} -> {}{marks}",
                plan.block.top + r,
                plan.block.left + c,
                said(x.mine),
                said(x.result)
            );
        }
    }
    def.copy_map(rom, e, &plan)
        .map_err(|x| format!("not copied: {x}"))?;
    let changed = rom.bytes() != rom.original();
    if !changed {
        println!("Nothing changed: no file written.");
    }
    Ok(changed)
}

/// What a save from the command found about the guard rails (`guard_report`).
struct GuardOutcome {
    /// The Review's lines.
    review: Vec<String>,
    /// The emissions-classified ranges the edit touches.
    emissions: Vec<std::ops::Range<usize>>,
    /// The soft limits crossed, each with the reason given.
    crossings: Vec<String>,
    /// The reason typed when emissions-classified bytes were touched (kept in the note too).
    emissions_reason: String,
}

impl GuardOutcome {
    /// A version's note: what was typed, then the soft limits crossed with their reasons (as the window keeps them).
    fn note(&self, typed: &str) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !typed.trim().is_empty() {
            parts.push(typed.trim().to_string());
        }
        parts.extend(
            self.crossings
                .iter()
                .map(|c| format!("Soft limit crossed: {c}")),
        );
        if !self.emissions.is_empty() && !self.emissions_reason.is_empty() {
            parts.push(format!(
                "Emissions-classified tables changed; reason: {}",
                self.emissions_reason
            ));
        }
        parts.join(" | ")
    }
}

/// Whether the definition at `defp` is one I verified, by its SHA-256 (ICA-257): the mark lives in the config folder, as
/// the window reads it. Also the hash's first 12 characters, for saying so. None when the file cannot be read.
fn definition_verified(defp: &str, config: Option<&std::path::Path>) -> Option<(bool, String)> {
    let bytes = std::fs::read(defp).ok()?;
    let sha = icarus_core::moddata::sha256_hex(&bytes);
    let verified = config.is_some_and(|c| icarus_core::guard::is_verified(c, &sha));
    Some((verified, sha.chars().take(12).collect()))
}

/// The soft limits the edit crosses (ICA-257): the cells that changed and now lie outside a band the definition's
/// sidecar gives, as the window finds them (`guard::crossing_now`). A sidecar that is there but does not read, or that
/// widens a limit, is an error (the window refuses it whole the same way), never "no crossings".
fn soft_crossings(
    def: &Definition,
    defp: &str,
    config: Option<&std::path::Path>,
    rom: &Rom,
) -> Result<Vec<String>, String> {
    let Some(config) = config else {
        return Ok(vec![]);
    };
    let loaded = icarus_core::sidecar::load(
        std::path::Path::new(defp),
        config,
        icarus_core::sidecar::Kind::Sidecar,
    )
    .map_err(|e| format!("not saved: the definition's limits file does not read, so its limits were not checked: {e}"))?;
    let Some((file, _)) = loaded.file else {
        return Ok(vec![]);
    };
    icarus_core::guard::check_sidecar(def, &file, |_| false).map_err(|e| {
        format!("not saved: the definition's limits file is refused, so its limits were not checked: {e}")
    })?;
    let original = Rom::new(rom.original().to_vec());
    Ok(def
        .elements
        .iter()
        .filter_map(|e| {
            let n = file.map_note(e.id, &e.title)?;
            icarus_core::guard::crossing_now(def, rom, &original, e, n)
        })
        .collect())
}

/// What a save needs when it touches emissions-classified bytes or crosses a soft limit (ICA-257): a typed reason
/// (`--reason TEXT`, for either), or for emissions alone the flag `--emissions-ok`. The window asks for the same: the
/// reason box, and the Review before the save. `reason` is the text typed (blank is none).
fn guard_gate(
    emissions: bool,
    crossings: &[String],
    reason: &str,
    emissions_ok: bool,
) -> Result<(), String> {
    let mut missing: Vec<String> = Vec::new();
    if emissions && reason.is_empty() && !emissions_ok {
        missing.push(
            "it changes emissions-classified tables: say why with --reason TEXT, or name it with --emissions-ok"
                .into(),
        );
    }
    if !crossings.is_empty() && reason.is_empty() {
        missing.push(format!(
            "it crosses a soft limit ({}): say why with --reason TEXT",
            crossings.join("; ")
        ));
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("not saved: {}", missing.join("; and ")))
    }
}

/// What a save from the command does about the guard rails (ICA-135, ICA-140, ICA-257): the Review's lines printed
/// (every changed map, old to new, and whether I verified the definition by its hash, as the window's Review says), an
/// edit that touches emissions-classified bytes said and logged in the action log, and a save that touches them or
/// crosses a soft limit refused unless it comes with a reason or the flag naming it (`guard_gate`). Returns the Review's
/// lines, the classified ranges touched and the crossings, for a version file. Without a definition there is no Review;
/// what an earlier run classified for the image is still found. `defp` is the definition's file, for its hash and its
/// sidecar.
fn guard_report(
    rom: &Rom,
    def: Option<&Definition>,
    defp: Option<&str>,
    args: &Args,
    saved_as: &str,
) -> Result<GuardOutcome, String> {
    use icarus_core::emissions;
    let sha = icarus_core::moddata::sha256_hex(rom.original());
    let config =
        icarus_obd::vehicles::user_dir().and_then(|d| d.parent().map(std::path::Path::to_path_buf));
    match (&config, def) {
        (Some(c), Some(d)) => {
            emissions::register_in(Some(c), &sha, d);
        }
        (None, Some(d)) => {
            emissions::register(&sha, d);
        }
        (Some(c), None) => {
            emissions::restore(c, &sha);
        }
        (None, None) => {}
    }
    let touched = emissions::touched(&sha, &rom.changes());
    let state = defp.and_then(|p| definition_verified(p, config.as_deref()));
    let mut lines = def.map_or_else(Vec::new, |d| {
        let held = emissions::held(&sha);
        // not verified unless the definition's own hash is one I verified
        let verified = state.as_ref().is_some_and(|s| s.0);
        icarus_core::review::build(d, rom, &held, verified).note_lines()
    });
    if let Some((true, short)) = &state {
        lines.push(format!(
            "the definition (SHA-256 {short}...) is one I verified: its limits are trusted"
        ));
    }
    if !lines.is_empty() {
        println!("Review:");
        for l in &lines {
            println!("  {l}");
        }
    }
    let crossings = match (def, defp) {
        (Some(d), Some(p)) => soft_crossings(d, p, config.as_deref(), rom)?,
        _ => vec![],
    };
    let reason = args.opt("reason").unwrap_or("").trim().to_string();
    let titles = if touched.is_empty() {
        vec![]
    } else {
        def.map_or_else(Vec::new, |d| emissions::titles_in(d, &touched))
    };
    if !touched.is_empty() {
        println!("{}", emissions::warning(&titles));
    }
    guard_gate(
        !touched.is_empty(),
        &crossings,
        &reason,
        args.opt("emissions-ok").is_some(),
    )?;
    if !touched.is_empty() {
        let mut line =
            emissions::log_line(&titles, touched.iter().map(|r| r.len()).sum(), saved_as);
        if !reason.is_empty() {
            line.push_str(&format!("; reason: {reason}"));
        }
        icarus_obd::audit::log(&line);
    }
    let crossings = crossings
        .into_iter()
        .map(|c| format!("{c}; reason: {reason}"))
        .collect();
    Ok(GuardOutcome {
        review: lines,
        emissions: touched,
        crossings,
        emissions_reason: reason,
    })
}

/// What `icarus set` made, kept: as a version with --version, else as a new image (checksums corrected).
fn keep_edit(
    rom: &Rom,
    def: &Definition,
    defp: &str,
    specs: &[icarus_core::checksum::Spec],
    image: &str,
    args: &Args,
) -> Result<(), String> {
    if args.opt("dry-run").is_some() {
        println!("Dry run: nothing written.");
        return Ok(());
    }
    // ICA-58: the change kept as a version of the image (a small file of what changed against stock), not as an image
    if let Some(vname) = args.opt("version") {
        let g = guard_report(rom, Some(def), Some(defp), args, "a version")?;
        let (p, v) = icarus_core::version::save_edits_with(
            rom,
            Some(def),
            std::path::Path::new(image),
            vname,
            &g.note(args.opt("note").unwrap_or("")),
            &g.review,
            &g.emissions,
        )?;
        println!(
            "Kept version \"{}\": {} byte(s) changed against stock, in {}",
            v.name,
            v.changed_bytes(),
            p.display()
        );
        return Ok(());
    }
    let out = args
        .opt("out")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| icarus_core::edit::default_path(std::path::Path::new(image)));
    guard_report(rom, Some(def), Some(defp), args, "an image")?;
    let saved = icarus_core::edit::save(rom, specs, &out)?;
    println!("{}", saved.summary());
    Ok(())
}

fn cmd_checksums(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &[])?;
    let [image, file] = args.pos.as_slice() else {
        return Err("usage: icarus checksums IMAGE.bin CHECKSUMS.toml   (the descriptions: crates/icarus-core/src/checksum.rs)".into());
    };
    let bytes = std::fs::read(image).map_err(|e| format!("{image}: {e}"))?;
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let specs = icarus_core::checksum::parse(&text, bytes.len())?;
    if specs.is_empty() {
        println!("No checksums described in {file}.");
    }
    for (s, st) in specs
        .iter()
        .zip(icarus_core::checksum::check(&specs, &bytes, &bytes))
    {
        let w = s.algorithm.width() * 2;
        println!(
            "{:<28} stored 0x{:0w$X}, computed 0x{:0w$X}: {}{}",
            s.name,
            st.stored,
            st.computed,
            if st.ok() { "right" } else { "WRONG" },
            if s.checked {
                ""
            } else {
                " (description not yet checked on a real image)"
            }
        );
    }
    Ok(())
}

fn cmd_diff(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["def"])?;
    let [orig, tuned] = args.pos.as_slice() else {
        return Err(
            "usage: icarus diff ORIGINAL.bin TUNED.bin|VERSION.version.toml [--def DEF.xdf|.a2l [--delta] [--percent]]"
                .into(),
        );
    };
    let def = args.opt("def").map(load_def).transpose()?;
    let ob = load_image(orig, def.as_ref())?;
    // a version is its changes against the original: the image it makes is compared
    let tb = if icarus_core::version::is_version_file(std::path::Path::new(tuned)) {
        let v = icarus_core::version::load(std::path::Path::new(tuned))?;
        println!(
            "Version \"{}\" of {}{}",
            v.name,
            orig,
            if v.note.is_empty() {
                String::new()
            } else {
                format!(": {}", v.note)
            }
        );
        v.apply(&ob)?
    } else {
        load_image(tuned, def.as_ref())?
    };
    let view = DiffView {
        delta: args.opt("delta").is_some(),
        percent: args.opt("percent").is_some(),
    };
    if (view.delta || view.percent) && def.is_none() {
        return Err(
            "--delta and --percent compare cell values: give the definition with --def".into(),
        );
    }
    for line in diff_report(def.as_ref(), &ob, &tb, view)? {
        println!("{line}");
    }
    Ok(())
}

/// What more `icarus diff` says of each changed cell (ICA-141): the difference (new minus old) and the percentage
/// (against old), both in the definition's own units (what the diff always shows).
#[derive(Clone, Copy, Default)]
struct DiffView {
    delta: bool,
    percent: bool,
}

impl DiffView {
    /// " (+5.0 deg, +5.0 %)" for a cell that went from `a` to `b`; empty when neither is asked.
    fn note(self, a: f64, b: f64, decimals: u8, units: &str) -> String {
        let signed = icarus_core::mapunits::signed;
        let mut parts = Vec::new();
        if self.delta {
            parts.push(
                format!("{} {units}", signed(b - a, decimals))
                    .trim_end()
                    .to_string(),
            );
        }
        if self.percent {
            parts.push(match icarus_core::mapunits::percent_change(a, b) {
                Some(p) => format!("{} %", signed(p, 1)),
                None => "from 0, no percentage".to_string(),
            });
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!(" ({})", parts.join(", "))
        }
    }
}

/// What `tb` changes against `ob`: byte ranges, and with a definition each element, cell by cell.
fn diff_report(
    def: Option<&Definition>,
    ob: &[u8],
    tb: &[u8],
    view: DiffView,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let ranges = rom::diff(ob, tb);
    if ranges.is_empty() {
        out.push("The two images are the same.".to_string());
        return Ok(out);
    }
    let bytes: usize = ranges.iter().map(|r| r.len()).sum();
    out.push(format!(
        "{bytes} byte(s) differ in {} place(s).",
        ranges.len()
    ));
    let Some(def) = def else {
        for r in ranges.iter().take(50) {
            out.push(format!(
                "  0x{:06X}..0x{:06X} ({} bytes)",
                r.start,
                r.end,
                r.len()
            ));
        }
        return Ok(out);
    };
    if ob.len() != tb.len() {
        return Err("the images differ in size, so a cell-by-cell comparison would mislead".into());
    }
    let (or, tr) = (Rom::new(ob.to_vec()), Rom::new(tb.to_vec()));
    let mut seen: Vec<*const icarus_core::def::Element> = Vec::new();
    let mut unnamed = 0usize;
    for r in &ranges {
        let hits = def.covering(r.clone());
        if hits.is_empty() {
            unnamed += r.len();
        }
        for e in hits {
            if seen.contains(&(e as *const _)) {
                continue;
            }
            seen.push(e as *const _);
            out.push(String::new());
            out.push(format!("{} ({})", e.title, kind_name(&e.kind)));
            match &e.kind {
                Kind::Flag(f) => {
                    let (a, b) = (
                        def.flag(&or, f).map_err(|x| x.to_string())?,
                        def.flag(&tr, f).map_err(|x| x.to_string())?,
                    );
                    out.push(format!(
                        "  {} -> {}",
                        if a { "on" } else { "off" },
                        if b { "on" } else { "off" }
                    ));
                }
                Kind::Constant(d) => {
                    let (a, b) = (
                        def.values(&or, d).map_err(|x| x.to_string())?,
                        def.values(&tr, d).map_err(|x| x.to_string())?,
                    );
                    out.push(format!(
                        "  {} -> {} {}{}",
                        fmt_num(a[0][0], d.decimals),
                        fmt_num(b[0][0], d.decimals),
                        d.units,
                        view.note(a[0][0], b[0][0], d.decimals, &d.units)
                    ));
                }
                Kind::Table(t) => {
                    let (a, b) = (
                        def.table(&or, t).map_err(|x| x.to_string())?,
                        def.table(&tr, t).map_err(|x| x.to_string())?,
                    );
                    if a.x != b.x || a.y != b.y {
                        out.push("  the axis breakpoints changed too".to_string());
                    }
                    // a changed cell is listed, up to a limit (more when the difference or percentage is asked for: a block
                    // changed 5 % is the answer then), and what is not listed is counted
                    let cap = if view.delta || view.percent { 64 } else { 12 };
                    let mut n = 0;
                    for (ri, (ra, rb)) in a.z.iter().zip(&b.z).enumerate() {
                        for (ci, (va, vb)) in ra.iter().zip(rb).enumerate() {
                            if va != vb {
                                n += 1;
                                if n <= cap {
                                    out.push(format!(
                                        "  at {} / {}: {} -> {} {}{}",
                                        b.y.get(ri).map(String::as_str).unwrap_or("-"),
                                        b.x.get(ci).map(String::as_str).unwrap_or("-"),
                                        fmt_num(*va, t.z.decimals),
                                        fmt_num(*vb, t.z.decimals),
                                        t.z.units,
                                        view.note(*va, *vb, t.z.decimals, &t.z.units)
                                    ));
                                }
                            }
                        }
                    }
                    if n > cap {
                        out.push(format!(
                            "  ... {} more cells changed, not listed ({n} changed in all)",
                            n - cap
                        ));
                    }
                    let all = a.z.iter().map(Vec::len).sum::<usize>();
                    if (view.delta || view.percent) && n < all {
                        out.push(format!("  {} other cell(s) unchanged (0)", all - n));
                    }
                }
            }
        }
    }
    if unnamed > 0 {
        out.push(String::new());
        out.push(format!("{unnamed} changed byte(s) are in no element of the definition (code, checksums, or maps it does not describe)."));
    }
    Ok(out)
}

/// `icarus version`: versions of a tune ("stock", the original, plus named sets of changes against it; icarus-core
/// version.rs), kept beside the vehicle's files.
fn cmd_version(a: &[String]) -> Result<(), String> {
    use icarus_core::version::{self, Version};
    use std::path::Path;
    let args = parse_args(
        a.get(1..).unwrap_or(&[]),
        &["def", "note", "out", "checksums", "reason"],
    )?;
    match (a.first().map(String::as_str), args.pos.as_slice()) {
        (Some("new"), [orig, tuned, name]) => {
            let def = args.opt("def").map(load_def).transpose()?;
            let ob = load_image(orig, def.as_ref())?;
            let tb = load_image(tuned, def.as_ref())?;
            let file_name = Path::new(orig)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut v = Version::between(name, args.opt("note").unwrap_or(""), &file_name, &ob, &tb, def.as_ref())?;
            let mut rom = Rom::new(ob.clone());
            rom.load_edits(&tb).map_err(|e| e.to_string())?;
            let g = guard_report(&rom, def.as_ref(), args.opt("def"), &args, "a version")?;
            v.note = g.note(&v.note);
            v.review = g.review;
            v.emissions = g.emissions.iter().map(icarus_core::emissions::range_text).collect();
            let p = version::save(&v, Path::new(orig))?;
            println!(
                "Saved version \"{}\": {} byte(s) in {} place(s) changed against {orig}, in {}",
                v.name,
                v.changed_bytes(),
                v.changes.len(),
                p.display()
            );
            Ok(())
        }
        (Some("list"), [orig]) => {
            let ob = load_image(orig, None)?;
            println!("stock: {orig} (the original, never changed)");
            for (p, v) in version::list(Path::new(orig), &ob) {
                println!(
                    "{}: {} byte(s) in {} place(s){}  ({})",
                    v.name,
                    v.changed_bytes(),
                    v.changes.len(),
                    if v.note.is_empty() { String::new() } else { format!(", {}", v.note) },
                    p.display()
                );
            }
            Ok(())
        }
        (Some("image"), [orig, vpath]) => {
            let ob = load_image(orig, None)?;
            let v = version::load(Path::new(vpath))?;
            let mut rom = Rom::new(ob.clone());
            rom.load_edits(&v.apply(&ob)?).map_err(|e| e.to_string())?;
            // a version's bytes go in as they were kept, not through an edit: say which of them an edit would be refused
            // for now (ICA-199)
            if let Some(d) = args.opt("def") {
                for n in load_def(d)?.unchecked_notes(&rom.changes()) {
                    println!("Note: {n}");
                }
            }
            let specs = match (args.opt("checksums"), args.opt("def")) {
                (Some(c), _) => load_checksums("", Some(c), rom.len())?,
                (None, Some(d)) => load_checksums(d, None, rom.len())?,
                (None, None) => vec![],
            };
            let out = args.opt("out").map(std::path::PathBuf::from).unwrap_or_else(|| {
                icarus_core::edit::save_dir(Path::new(orig)).join(format!(
                    "{} - {}.bin",
                    Path::new(orig).file_stem().unwrap_or_default().to_string_lossy(),
                    v.name
                ))
            });
            let def = args.opt("def").map(load_def).transpose()?;
            guard_report(&rom, def.as_ref(), args.opt("def"), &args, "an image from a version")?;
            let saved = icarus_core::edit::save(&rom, &specs, &out)?;
            println!("{}", saved.summary());
            Ok(())
        }
        (Some("rename"), [orig, vpath, name]) => {
            let p = version::rename(Path::new(vpath), Path::new(orig), name)?;
            println!("Renamed to \"{}\": {}", name.trim(), p.display());
            Ok(())
        }
        (Some("delete"), [vpath]) => {
            let v = version::delete(Path::new(vpath))?;
            println!("Deleted version \"{}\" ({vpath}); stock and the other versions stay", v.name);
            Ok(())
        }
        _ => Err("usage: icarus version new ORIGINAL.bin TUNED.bin NAME [--def DEF] [--note TEXT]\n       icarus version list ORIGINAL.bin\n       icarus version image ORIGINAL.bin VERSION.version.toml [--out NEW.bin] [--def DEF | --checksums FILE]\n       icarus version rename ORIGINAL.bin VERSION.version.toml NEW_NAME\n       icarus version delete VERSION.version.toml".into()),
    }
}

/// The adapter `--adapter` (or ICARUS_ADAPTER) names, parsed.
fn adapter_target(args: &Args) -> Result<(String, Target), String> {
    let spec = args.opt("adapter").map(str::to_string).or_else(|| std::env::var("ICARUS_ADAPTER").ok()).ok_or(
        "which adapter? --adapter sim | /dev/ttyUSB0 | bt:AA:BB:CC:DD:EE:FF | tcp:host:port | can:can0 | openport | mongoose:/dev/ttyACM0 | doip:HOST (or set ICARUS_ADAPTER)",
    )?;
    let target = Target::parse(&spec)?;
    Ok((spec, target))
}

/// Whether the link `connect` opened is a cable all the way (ICA-206, DESIGN.md rule 5): asked of the link itself
/// (`Link::wired`, its open port or interface), never of where `spec`, the adapter as written, leads now; `spec` only
/// names it in the refusal.
fn cable(link: &dyn Link, spec: &str) -> Result<(), String> {
    if link.wired() {
        Ok(())
    } else {
        Err(format!("{spec}, as it was opened, is not one Linux puts on USB (Bluetooth, Wi-Fi and built-in serial ports are not)"))
    }
}

/// Whether a recording of `spec` may start, asked before its adapter is opened: not while another recording holds the
/// recording lock at `lock`; a simulated vehicle or a capture is never kept off.
fn free_to_record(spec: &str, lock: Option<&std::path::Path>) -> Result<(), String> {
    match lock {
        Some(p) if !icarus_obd::port::is_simulated(spec) && icarus_obd::reclock::held_in(p) => Err(format!(
            "{} (a drive is being recorded: icarus record, or the window's Record drive): not recording here",
            icarus_obd::reclock::BUSY
        )),
        _ => Ok(()),
    }
}

/// The link to the vehicle: an ELM327/STN adapter, a Linux CAN interface (`can0`, spoken to over SocketCAN), or a J2534
/// cable (`openport`) through Icarus's own driver for it.
fn connect(args: &Args) -> Result<Box<dyn Link>, String> {
    connect_as(args, &icarus_obd::roles::Roles::load(), Search::ObdIi)
}

/// `connect`, with the devices' roles as `roles` holds them: never through a device set to listen only (ICA-80, the
/// window's Settings), as the window and `icarus record` refuse it; the commands that only listen do not come here. An
/// ELM327 adapter searches as `search` says: OBD on UDS only for the commands that read it (ICA-188).
fn connect_as(
    args: &Args,
    roles: &icarus_obd::roles::Roles,
    search: Search,
) -> Result<Box<dyn Link>, String> {
    let (spec, target) = adapter_target(args)?;
    roles.may_talk(&spec)?;
    eprintln!("connecting to {spec}...");
    let (link, note) = open_link(&spec, &target, search)?;
    if let Some(n) = note {
        eprintln!("note: {n}");
    }
    Ok(link)
}

/// The link `target` names, opened and set up, with a note on how (a serial adapter found at another speed), saying nothing.
pub(crate) fn open_link(
    spec: &str,
    target: &Target,
    search: Search,
) -> Result<(Box<dyn Link>, Option<String>), String> {
    let (link, note) = open_unrecorded(spec, target, search)?;
    Ok((recorded(link)?, note))
}

/// The link opened through `icarus_obd::connect::link`, the one way the window and `icarus mcp` open theirs too (ICA-67).
fn open_unrecorded(
    spec: &str,
    target: &Target,
    search: Search,
) -> Result<(Box<dyn Link>, Option<String>), String> {
    icarus_obd::connect::link(spec, target, search, &icarus_obd::connect::Devices::this())
        .map(|(opened, note)| (opened.into_link(), note))
}

/// The Linux CAN interface to watch: `--can can0`, or `--adapter can0` / `can:can0`.
fn can_interface(args: &Args) -> Option<String> {
    args.opt("can")
        .map(str::to_string)
        .or_else(|| match adapter_target(args) {
            Ok((_, Target::Can(ifn))) => Some(ifn),
            _ => None,
        })
}

/// An ELM327/STN adapter itself, for what only an adapter does (its monitor mode).
/// The adapter set up to listen only (ICA-80): `Elm::listen` on the protocol `--protocol` names (an ELM327 protocol number,
/// 6 by default: CAN 11-bit at 500 kbit/s). No request goes onto the bus, not even `connect`'s protocol search.
/// An ELM327 protocol number as written: hex 1 to C ("A" is J1939), or the adapter's own "A6" form (automatic, then 6).
fn elm_protocol(p: &str) -> Option<u8> {
    let p = p.trim();
    let digits = if p.len() > 1 && (p.starts_with('A') || p.starts_with('a')) {
        &p[1..]
    } else {
        p
    };
    u8::from_str_radix(digits, 16)
        .ok()
        .filter(|n| (1..=0xC).contains(n))
}

fn listen_elm(args: &Args) -> Result<Elm, String> {
    not_recorded("watching the bus")?;
    let (spec, target) = adapter_target(args)?;
    let protocol = match args.opt("protocol") {
        None => 6,
        Some(p) => elm_protocol(p).ok_or(
            "--protocol is an ELM327 protocol number, 1 to C (6: CAN 11-bit, 500 kbit/s; A: J1939)",
        )?,
    };
    eprintln!("connecting to {spec} to listen (protocol {protocol:X})...");
    let (elm, note) =
        icarus_obd::elm::listen_target(&target, protocol).map_err(|e| format!("{spec}: {e}"))?;
    if let Some(n) = note {
        eprintln!("note: {n}");
    }
    Ok(elm)
}

fn connect_elm(args: &Args) -> Result<Elm, String> {
    not_recorded("this command")?;
    let (spec, target) = adapter_target(args)?;
    icarus_obd::roles::Roles::load().may_talk(&spec)?;
    eprintln!("connecting to {spec}...");
    let (elm, note) =
        icarus_obd::elm::connect_target(&target).map_err(|e| format!("{spec}: {e}"))?;
    if let Some(n) = note {
        eprintln!("note: {n}");
    }
    Ok(elm)
}

/// Keeps what the modules did with each request in the vehicle's record (ICA-70), when the command asked single modules: the
/// VIN says which vehicle (one more read).
fn keep_record(link: &mut dyn Link) {
    let outcomes = link.take_outcomes();
    // nothing of a guest's vehicle is kept (ICA-172): not even its VIN is read for it
    if outcomes.is_empty() || icarus_obd::guest::on() {
        return;
    }
    let Ok(Some(vin)) = icarus_obd::j1979::vin(link) else {
        eprintln!("note: the vehicle gave no VIN, so what its modules answered was not kept");
        return;
    };
    let protocol = link.protocol().describe();
    if let Err(e) = icarus_obd::record::merge(&vin, &outcomes, &link.adapter(), protocol) {
        eprintln!("note: the vehicle's record was not kept: {e}");
    }
}

/// Prints the notes on modules left out of broadcasts' answers (`Link::take_dropped`): every command that shows a
/// broadcast's answers calls it, so a module is never lost silently.
pub(crate) fn note_dropped(elm: &mut dyn Link) {
    for n in elm.take_dropped() {
        eprintln!("note: {n}");
    }
}

/// Whether `w` is written as a module's label: an 11-bit ID in three hex digits or a 29-bit one in eight, with an
/// extended address byte after a dot where it has one ("7E0", "750.2A", "18DA10F1").
fn module_id(w: &str) -> bool {
    let (id, ext) = match w.split_once('.') {
        Some((id, ext)) => (id, Some(ext)),
        None => (w, None),
    };
    let hex = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_hexdigit());
    (hex(id, 3) || hex(id, 8)) && ext.is_none_or(|e| hex(e, 2))
}

fn cmd_obd(a: &[String]) -> Result<(), String> {
    // --fresh: ask everything, also what the vehicle's record says it refused for good (ICA-71)
    let fresh = a.iter().any(|x| x == "--fresh");
    let a: Vec<String> = a.iter().filter(|x| *x != "--fresh").cloned().collect();
    // obd suggest --from FILE...: the words after --from up to the next option are files, but for a module ID ("7E0",
    // "750.2A", "18DA10F1") that names no file there, which is a module to compare, as before --from
    let (a, from) = match a.iter().position(|x| x == "--from") {
        Some(i) if a.first().map(String::as_str) == Some("suggest") => {
            let n = a[i + 1..]
                .iter()
                .take_while(|x| !x.starts_with("--"))
                .count();
            let (modules, from): (Vec<String>, Vec<String>) = a[i + 1..i + 1 + n]
                .iter()
                .cloned()
                .partition(|w| module_id(w) && !std::path::Path::new(w).exists());
            if from.is_empty() {
                return Err("--from needs a file or more (runs kept by obd suggest, or a capture's transcript CSV)".into());
            }
            let rest: Vec<String> = a[..i]
                .iter()
                .chain(&modules)
                .chain(&a[i + 1 + n..])
                .cloned()
                .collect();
            (rest, from)
        }
        _ => (a, Vec::new()),
    };
    let a = a.as_slice();
    let args = parse_args(
        a.get(1..).unwrap_or(&[]),
        &[
            "adapter",
            "every",
            "count",
            "csv",
            "make",
            "out",
            "value",
            "seconds",
            "module",
            "battery",
            "set",
            "year",
            "find",
            "range",
            "note",
            "gps",
            "secs",
            "variant",
            "maker-min",
            "step",
            "at",
            "who",
            "speed",
            "reads",
            "frames",
            "store",
        ],
    )?;
    // a read-only session refuses a write before the adapter is even opened (ICA-192): nothing is sent, not a read
    if matches!(
        a.first().map(String::as_str),
        Some("clear" | "test" | "service" | "setting" | "setting-undo")
    ) {
        lock::session_allows_changes()?;
    }
    // a bench ECU's make, named once for this run (ICA-222): used only where the VIN gives none, and it must be a
    // profile's own name; `obd scan --make` keeps its own meaning (the profile to scan with)
    let bench = matches!(
        a.first().map(String::as_str),
        Some(
            "clear"
                | "test"
                | "service"
                | "setting"
                | "setting-undo"
                | "tests"
                | "services"
                | "settings"
        )
    );
    // checked before the adapter is opened: a profile's own name, never a guess (bound to the connection after it opens)
    if bench {
        if let Some(m) = args.opt("make") {
            benchmake::profile_id(&profiles(), m)?;
        }
    }
    // a command that reads more of one module than its identity and codes goes by a make and a module-data set: one
    // named by hand is checked before the adapter is opened, so a mistyped name is said before anything is read
    let gated_read = match a.first().map(String::as_str) {
        Some("asbuilt") => true,
        Some("module") => args.opt("discover").is_some(),
        Some("discover" | "find") => true,
        _ => false,
    };
    if gated_read {
        named_make_and_set(&args)?;
    }
    // connected, run, and the senders any broadcast left out noted however it ended
    let module_reads = matches!(
        a.first().map(String::as_str),
        Some("scan" | "module" | "asbuilt" | "discover" | "find")
    );
    // `obd live --csv` records a real vehicle: refused before the adapter is opened while another recording holds the
    // lock, so its adapter never goes onto the vehicle in the middle of that recording
    if matches!(a.first().map(String::as_str), Some("live" | "ssm")) && args.opt("csv").is_some() {
        if let Ok((spec, _)) = adapter_target(&args) {
            free_to_record(&spec, icarus_obd::reclock::path().as_deref())?;
        }
    }
    // only the commands that can read a vehicle on OBD over UDS look for one (ICA-188): every other command, a report's
    // reads included, reads OBD-II's own services and would take such a vehicle's silence for "no codes"
    let search = match a.first().map(String::as_str) {
        Some("info" | "codes" | "live") => Search::AlsoUds,
        _ => Search::ObdIi,
    };
    let with = |f: &dyn Fn(&mut dyn Link) -> Result<(), String>| {
        let mut link = connect_as(&args, &icarus_obd::roles::Roles::load(), search)?;
        // the battery before anything else is asked (ICA-306); the battery's own tests and the writes have their checks,
        // and the long reads that watch it ask for themselves
        match a.first().map(String::as_str) {
            Some("info" | "codes" | "pids" | "module" | "selftests" | "egr") => {
                battery_first(&mut *link, &args, false)?;
            }
            Some("asbuilt" | "discover" | "find" | "health" | "ssm") => {
                battery_first(&mut *link, &args, true)?;
            }
            _ => {}
        }
        if bench {
            bench_make(&mut *link, &args)?;
        }
        // a command that asks single modules learns from the vehicle's record first (the VIN says which)
        if module_reads && !fresh {
            if let Ok(Some(vin)) = icarus_obd::j1979::vin(&mut *link) {
                if let Ok(p) = icarus_obd::record::path(&vin) {
                    link.remember(&icarus_obd::record::load_in(&p));
                }
            }
        }
        let r = f(&mut *link);
        note_dropped(&mut *link);
        keep_record(&mut *link);
        r
    };
    let r = match a.first().map(String::as_str) {
        Some("info") => with(&obd_info),
        Some("codes") => with(&obd_codes),
        Some("pids") => with(&obd_pids),
        Some("live") => with(&|e| obd_live(e, &args)),
        Some("scan") => with(&|e| obd_scan(e, &args)),
        Some("module") => with(&|e| obd_module(e, &args)),
        Some("asbuilt") => with(&|e| obd_asbuilt(e, &args)),
        Some(w @ ("discover" | "find")) => with(&|e| obd_sweep(e, &args, w == "find")),
        Some("checklist") => obd_checklist(&args),
        Some("dbc") => obd_dbc(&args),
        Some("data") => data::obd_data(&args),
        Some("suggest") => data::obd_suggest(&args, &from),
        Some("report") => with(&|e| obd_report(e, &args)),
        Some("health") => with(&obd_health),
        Some("egr") if args.opt("stand").is_some() => {
            print!("{}", icarus_obd::egr::stand_checklist_text());
            Ok(())
        }
        Some("egr") => with(&obd_egr),
        // the adapter goes back from the K-line however it ended
        Some("ssm") => with(&|e| {
            let r = obd_ssm(e, &args);
            e.leave_ssm_line().map_err(|x| x.to_string())?;
            r
        }),
        Some("bench") => obd_bench(&args),
        Some("tests") => with(&obd_tests),
        Some("services") => with(&obd_services),
        Some("service") => obd_service(&args),
        Some("clear") => with(&|e| obd_clear(e, &args)),
        Some("selftests") => with(&obd_selftests),
        Some("charging") => with(&|e| obd_charging(e, &args)),
        Some("test") => with(&|e| obd_test(e, &args)),
        Some("settings") => with(&obd_settings),
        Some("setting") => obd_setting(&args, false),
        Some("setting-undo") => obd_setting(&args, true),
        _ => Err(
            "usage: icarus obd info|codes|pids|live|scan|module|data --adapter A (see icarus --help)"
                .into(),
        ),
    };
    // a bench session (ICA-194): what the command printed goes under the label's folder, never a vehicle's
    let printed = BENCH_OUTPUT.lock().map(|k| k.clone()).unwrap_or_default();
    if !printed.is_empty() {
        let what = a.first().map(String::as_str).unwrap_or("obd");
        match icarus_obd::bench::keep_output(what, &printed) {
            Some(Ok(p)) => eprintln!("Bench session: kept in {}", p.display()),
            Some(Err(why)) => eprintln!("note: the bench session's output was not kept: {why}"),
            None => {}
        }
    }
    r
}

/// The battery before a read (ICA-306): a low one is said; a very low one refuses a `long` read unless `--low-battery`
/// says to go on. The watch that stops a long read when it falls.
fn battery_first(
    elm: &mut dyn Link,
    args: &Args,
    long: bool,
) -> Result<icarus_obd::lowbattery::Watch, String> {
    use icarus_obd::lowbattery::{level, Level, Watch};
    let now = level(elm);
    let anyway = args.opt("low-battery").is_some();
    match (now, now.words()) {
        (Level::Flat(_), Some(why)) if long && !anyway => {
            return Err(format!("{why} (--low-battery reads anyway)"))
        }
        (_, Some(why)) => eprintln!("{why}"),
        (Level::Unmeasured, None) if long && elm.stand_in().is_none() => eprintln!(
            "note: this adapter cannot measure the battery; with the engine off, keep the read short"
        ),
        _ => {}
    }
    Ok(if long && !anyway {
        Watch::on(elm)
    } else {
        Watch::off()
    })
}

/// `icarus obd bench` (ICA-118): the adapter's logging rate, measured on what a recording reads every sweep. With
/// `--digit` the standard reads carry the ELM327's response-count digit (an ELM327/STN adapter only), so the same
/// command run with and without it says whether the digit helps on that adapter.
fn obd_bench(args: &Args) -> Result<(), String> {
    use icarus_obd::adapter_bench;
    let secs = match args.opt("secs").or(args.opt("seconds")) {
        Some(s) => s
            .parse::<f64>()
            .ok()
            .filter(|s| adapter_bench::SECS_RANGE.contains(s))
            .ok_or("--secs: 1 to 600")?,
        None => adapter_bench::SECS,
    };
    let start = std::time::Instant::now();
    let mut clock = || start.elapsed().as_secs_f64();
    let measure = |link: &mut dyn Link, clock: &mut dyn FnMut() -> f64| {
        let offered = adapter_bench::offered(link).map_err(e)?;
        eprintln!("reading for {secs:.0} s...");
        adapter_bench::run(link, &offered, secs, clock)
    };
    if args.opt("digit").is_some() {
        if matches!(
            adapter_target(args)?.1,
            Target::Can(_) | Target::J2534(_) | Target::Slcan { .. } | Target::Doip(_)
        ) {
            return Err(
                "--digit is an ELM327 or STN adapter's response-count digit; this kind of link has none".into(),
            );
        }
        let mut elm = connect_elm(args)?;
        elm.count_responses(true);
        let r = measure(&mut elm, &mut clock);
        note_dropped(&mut elm);
        for l in r?.lines() {
            println!("{l}");
        }
        println!("Response count  {}", elm.counting());
        return Ok(());
    }
    let mut link = connect(args)?;
    let r = measure(&mut *link, &mut clock);
    note_dropped(&mut *link);
    for l in r?.lines() {
        println!("{l}");
    }
    println!("Response count  off (--digit turns it on, on an ELM327/STN adapter)");
    Ok(())
}

/// The lines `obd scan` and `obd module` print for a module as read (`uds::read_module`): where it answers, its identity
/// values as `identity` gives them (its stored VIN masked as needed: ICA-178, `vincheck`), the flag for a module keeping
/// another VIN than most modules', when known, and its trouble codes.
fn module_lines(
    s: &uds::Scanned,
    identity: &[(&'static str, String)],
    flag: Option<&str>,
) -> Vec<String> {
    let m = &s.addr;
    let (tx, rx) = (m.tx, m.rx());
    let at = if m.rx.is_none_or(|r| r == tx + 8) {
        format!("{tx:03X}")
    } else {
        format!("{tx:03X}/{rx:03X}")
    };
    let mut out = vec![format!(
        "\n{at}  {}{}",
        m.name,
        if m.checked {
            ""
        } else {
            "  (address not yet checked on a vehicle)"
        }
    )];
    if let Some(a) = m.ext {
        out.push(format!(
            "     behind the gateway at {tx:03X}, address {a:02X} (read only)"
        ));
    }
    if let Some(flag) = flag {
        out.push(format!("     {flag}"));
    }
    for (what, value) in identity {
        out.push(format!("     {what:<17} {value}"));
    }
    if let Some(unit) = icarus_obd::headunit::of_identity(identity) {
        out.push(format!("     {:<17} {unit}", "head unit"));
    }
    // what it refused or did not answer, and why: as useful as what it gave when finding out what a vehicle speaks
    for (i, note) in s.notes.iter().enumerate() {
        out.push(format!(
            "     {:<17} {note}",
            if i == 0 { "identification" } else { "" }
        ));
    }
    out.extend(code_lines(&s.dtcs));
    out
}

/// A module's codes as `obd module` and `obd scan` print them: each code with a failure bit, and for a module that lists
/// every code it can set with none failed (UDS `19 02 FF` on Toyota's engine and transmission), one line saying so
/// (ICA-207).
fn code_lines(codes: &uds::CodesRead) -> Vec<String> {
    let read = match codes {
        Err(why) => {
            return vec![format!(
                "     trouble codes     none of Icarus's requests gave them\n                       ({why})"
            )]
        }
        Ok(read) => read,
    };
    let lang = read.dialect.name();
    if let Some(clean) = read.none_failed() {
        return vec![format!("     trouble codes     {clean} ({lang})")];
    }
    let mut out: Vec<String> = read
        .codes
        .iter()
        .map(|c| {
            let ftb = c
                .failure_type
                .map(|f| format!("-{f:02X}"))
                .unwrap_or_default();
            format!(
                "     trouble code      {}{ftb}  {} ({lang})",
                c.code,
                c.states.join(", ")
            )
        })
        .collect();
    out.extend(read.others().map(|m| format!("                       {m}")));
    out
}

fn profiles() -> Vec<vehicles::Profile> {
    let (all, problems) = vehicles::load(vehicles::user_dir().as_deref());
    for p in problems {
        eprintln!("note: a vehicle file was left out: {p}");
    }
    all
}

fn obd_scan(elm: &mut dyn Link, args: &Args) -> Result<(), String> {
    icarus_obd::actuator::catch_interrupt_once();
    scan_lines(elm, args, &mut say_line)
}

/// What `obd scan` prints, line by line to `out`: the profile, each module as it is found (its identity, every stored VIN
/// masked, since which VIN is the vehicle's is told only by all of them, and its codes), then the modules' VIN check
/// (ICA-178, `vincheck`): the modules flagged and the notes. An adapter error or Ctrl+C ends the scan with what was found
/// printed, the check over it and "scan stopped: ...", and the error returned.
fn scan_lines(elm: &mut dyn Link, args: &Args, out: &mut dyn FnMut(String)) -> Result<(), String> {
    let mut battery = battery_first(elm, args, true)?;
    let all = profiles();
    // the VIN each module answering 09 02 gives: the first picks the profile, all count toward the VIN check; with
    // --make the scan goes on without them (a bench ECU, an older vehicle that does not answer)
    let obd = match (j1979::vins(elm), args.opt("make")) {
        (Ok(v), _) => v,
        (Err(why), Some(_)) => {
            eprintln!("note: the VIN (09 02) could not be read ({why}); scanning with --make all the same");
            Vec::new()
        }
        (Err(why), None) => return Err(e(why)),
    };
    let vin = obd.first().map(|v| v.1.clone());
    let profile = match args.opt("make") {
        Some(m) => vehicles::find(&all, m)?.clone(),
        None => match vin.as_deref().and_then(|v| vehicles::for_vin(&all, v)) {
            Some(p) => p.clone(),
            None => {
                let said = vin.as_deref().unwrap_or("none given");
                let said = if icarus_obd::bench::on() {
                    icarus_obd::bench::mask_vins(said)
                } else {
                    said.to_string()
                };
                eprintln!("note: no vehicle profile for this VIN ({said}); scanning the OBD-II range only (--make or --sweep look further)");
                vehicles::find(&all, "generic")?.clone()
            }
        },
    }
    .for_vehicle(vin.as_deref());
    let list = if args.opt("sweep").is_some() {
        uds::sweep_on(&all, Some(&profile.id), elm.protocol())
    } else {
        vehicles::candidates_on(&profile, elm.protocol())
    };
    out(format!(
        "Vehicle profile: {} ({})",
        profile.name, profile.source
    ));
    if !profile.notes.is_empty() {
        out(profile
            .notes
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "));
    }
    eprintln!("looking at {} addresses...", list.len());
    let (mut found, mut later, mut stopped) = (Vec::new(), Vec::new(), None);
    let mut guard = uds::ScanGuard::new(&all);
    for m in &list {
        if icarus_obd::actuator::interrupted() {
            stopped = Some("stopped (Ctrl+C)".to_string());
            break;
        }
        if let Some(why) = battery.stops(elm) {
            stopped = Some(why);
            break;
        }
        if let Some(why) = m.unreachable(elm.reach()) {
            later.push(format!("{:03X}  {}: {why}", m.tx, m.name));
            continue;
        }
        // the module as found, read at the answer ID it was heard from (not always its request ID + 8); a bus the adapter
        // refused to switch to is listed as not reachable, it and the bus from now on
        match guard.scan(elm, m) {
            Err(x) => {
                stopped = Some(e(x));
                break;
            }
            Ok(uds::Step::Unreachable(why)) => {
                later.push(format!("{:03X}  {}: {why}", m.tx, m.name))
            }
            Ok(uds::Step::Absent) => {}
            Ok(uds::Step::Found(s)) => {
                let identity = icarus_obd::vincheck::identity_masked(&s.identity);
                for line in module_lines(&s, &identity, None) {
                    out(line);
                }
                found.push(*s);
            }
        }
    }
    let rows: Vec<_> = found
        .iter()
        .map(|s| (s.addr.rx(), s.addr.ext, s.identity.as_slice()))
        .collect();
    let vins = icarus_obd::vincheck::of_scan(&obd, &rows, Some(&profile));
    out(format!("\n{} module(s) answered. Codes: P powertrain, C chassis (ABS, steering), B body (airbags, lights), U network.", found.len()));
    for s in &found {
        if let Some(flag) = vins.flag((s.addr.rx(), s.addr.ext)) {
            out(format!("VINs: {:03X} {}: {flag}.", s.addr.tx, s.addr.name));
        }
    }
    for n in &vins.notes {
        out(format!("VINs: {n}."));
    }
    if !later.is_empty() {
        out(format!("Not reachable yet:\n  {}", later.join("\n  ")));
    }
    match stopped {
        Some(why) => {
            out(format!("scan stopped: {why}"));
            Err(why)
        }
        None => Ok(()),
    }
}

/// `icarus obd asbuilt MODULE`: the module's as-built block read whole (22 DE00 on) and saved in the vehicle's folder.
fn obd_asbuilt(elm: &mut dyn Link, args: &Args) -> Result<(), String> {
    let [id] = args.pos.as_slice() else {
        return Err("usage: icarus obd asbuilt MODULE --adapter A   (the request ID in hex, e.g. 726, or 726/72E)".into());
    };
    let (tx, rx) = match id.split_once('/') {
        Some((a, b)) => (
            u32::from_str_radix(a, 16).map_err(|_| format!("{a} is not an ID in hex"))?,
            u32::from_str_radix(b, 16).map_err(|_| format!("{b} is not an ID in hex"))?,
        ),
        None => {
            let t = u32::from_str_radix(id, 16).map_err(|_| format!("{id} is not an ID in hex"))?;
            (t, t + 8)
        }
    };
    let g = gated(elm, args)?;
    let vin = g.vin.clone();
    let b =
        icarus_obd::asbuilt::read_under(elm, tx, rx, &g.all, &g.makes(), g.set.as_ref(), &g.fence)?;
    for (did, bytes) in &b {
        let hex: Vec<String> = bytes.iter().map(|x| format!("{x:02X}")).collect();
        println!("{did:04X}  {}", hex.join(" "));
    }
    // a guest's vehicle (ICA-172): shown above, not saved
    if icarus_obd::guest::on() {
        println!(
            "{} identifiers read; not saved ({}).",
            b.len(),
            icarus_obd::guest::SAID
        );
        return Ok(());
    }
    let p = icarus_obd::asbuilt::save(vin.as_deref(), tx, &b)?;
    println!(
        "{} identifiers saved to {} (the way back before any change).",
        b.len(),
        p.display()
    );
    Ok(())
}

/// What module data's gates go by on the vehicle on a link, for a command that reads more of one module than its identity
/// and codes (`obd asbuilt`, `obd module --discover`).
struct Gated {
    vin: Option<String>,
    all: Vec<vehicles::Profile>,
    /// The vehicle's make: the VIN's, else the one named with `--make`.
    make: Option<String>,
    /// The make named with `--make` when the VIN says another: its gates hold as well.
    also: Option<String>,
    set: Option<icarus_obd::moddata::Loaded>,
    fence: icarus_obd::fence::Fence,
}

impl Gated {
    /// The makes whose gates hold: the vehicle's, and the one named by hand when it is another.
    fn makes(&self) -> Vec<Option<&str>> {
        match &self.also {
            Some(a) => vec![self.make.as_deref(), Some(a.as_str())],
            None => vec![self.make.as_deref()],
        }
    }
}

/// `--make NAME` and `--set SET` name a vehicle profile and a module-data set that are there, checked before the adapter
/// is opened.
fn named_make_and_set(args: &Args) -> Result<(), String> {
    let all = vehicles::load(vehicles::user_dir().as_deref()).0;
    if let Some(m) = args.opt("make") {
        vehicles::find(&all, m)?;
    }
    if let Some(wanted) = args.opt("set") {
        let sets =
            icarus_obd::moddata::load_all(icarus_obd::moddata::user_dir().as_deref(), &all).0;
        if !sets.iter().any(|s| s.set.name == wanted) {
            return Err(format!(
                "no module-data set named {wanted:?} (icarus data lists them)"
            ));
        }
    }
    Ok(())
}

/// The gates' view of the vehicle on `elm` (`Gated`): one VIN read. The VIN's make decides the gates (an airbag module,
/// or a module of unknown kind where the make names none, is not swept); `--make NAME` says it where the VIN does not.
/// Where the VIN says one make and `--make` names another, neither replaces the other: the gates of both hold, so a
/// name given by hand can add a refusal and never lift one, and that is said.
fn gated(elm: &mut dyn Link, args: &Args) -> Result<Gated, String> {
    let vin = j1979::vin(elm).map_err(e)?;
    let all = profiles();
    let from_vin = vin
        .as_deref()
        .and_then(|v| vehicles::for_vin(&all, v))
        .map(|p| p.id.clone());
    let named = match args.opt("make") {
        Some(m) => Some(vehicles::find(&all, m)?.id.clone()),
        None => None,
    };
    let (make, also) = match (from_vin, named) {
        (Some(v), Some(n)) if v != n => {
            eprintln!(
                "note: the VIN says this is a {v} and --make names {n}: the gates of both makes hold, and what either \
                 keeps off a module is not read"
            );
            (Some(v), Some(n))
        }
        (Some(v), _) => (Some(v), None),
        (None, n) => (n, None),
    };
    // and the module-data set chosen for the vehicle as `obd data` chooses it: a chassis or driver-assist module is read
    // only by the identifiers its file there lists (ICA-100)
    let set = asbuilt_set(args, &all, vin.as_deref(), make.as_deref())?;
    // the key modules' fence as it stands: the profiles' and the module-data sets' (a key module only a set names too)
    let fence = icarus_obd::fence::current();
    Ok(Gated {
        vin,
        all,
        make,
        also,
        set,
        fence,
    })
}

/// The module-data set `obd asbuilt` goes by, as used on this vehicle: `--set`, else the one the vehicle's state names, else
/// the only one that fits its make, model year and model (`vehicledata::choose`; never a guess). None when none fits, or
/// the one remembered cannot be had; `--set` naming one that cannot is an error.
fn asbuilt_set(
    args: &Args,
    all: &[vehicles::Profile],
    vin: Option<&str>,
    make: Option<&str>,
) -> Result<Option<icarus_obd::moddata::Loaded>, String> {
    use icarus_obd::moddata;
    let year = match args.opt("year") {
        Some(y) => Some(y.parse::<u16>().map_err(|_| "--year needs a model year")?),
        None => garage::model_year(vin),
    };
    let model = garage::model(vin);
    let state = match moddata::state_path(vin)? {
        Some(p) => moddata::State::load(&p)?,
        None => moddata::State::default(),
    };
    let (sets, problems) = moddata::load_all(moddata::user_dir().as_deref(), all);
    for p in problems {
        eprintln!("note: a module-data set was left out: {p}");
    }
    match icarus_obd::vehicledata::choose(
        &sets,
        args.opt("set"),
        &state,
        make,
        year,
        model.as_deref(),
        vin,
    ) {
        Ok(s) => Ok(Some(s.on_vehicle(all, make))),
        Err(why) if args.opt("set").is_some() => Err(why),
        Err(_) => Ok(None),
    }
}

fn obd_module(elm: &mut dyn Link, args: &Args) -> Result<(), String> {
    let [id] = args.pos.as_slice() else {
        return Err(
            "usage: icarus obd module ID[.ADDRESS][/ANSWER_ID] [--discover] --adapter A (hex, e.g. 7B0, 713/77D, 750.40, \
             6F1.12 or 18DA30F1)"
                .into(),
        );
    };
    let (t, r) = id
        .split_once('/')
        .map_or((id.as_str(), None), |(a, b)| (a, Some(b)));
    // a module behind a gateway, by its address byte, as module data writes one: 750.40
    let (t, x) = t.split_once('.').map_or((t, None), |(a, b)| (a, Some(b)));
    let hex = |s: &str| {
        u32::from_str_radix(s.trim_start_matches("0x"), 16)
            .map_err(|_| format!("{s} is not a module ID in hex"))
    };
    let tx = hex(t)?;
    let rx = r.map(hex).transpose()?;
    let ext = x
        .map(|b| {
            u8::from_str_radix(b, 16).map_err(|_| format!("{b} is not an address byte in hex"))
        })
        .transpose()?;
    // over DoIP (ICA-191) a module is named by its 16-bit logical address, not a CAN ID
    if elm.doip_target().is_some() {
        if tx > 0xFFFF || ext.is_some() {
            return Err(format!(
                "{id} is not a DoIP logical address (hex, 16 bits, e.g. 10 or 0010)"
            ));
        }
        // a tester's or a functional address is no module's, as 7DF is none on CAN
        if let Some(why) = icarus_obd::doip::target_refused(tx as u16) {
            return Err(why);
        }
    } else if let Some(why) = icarus_obd::moddata::data_request_id_refused(tx, ext, &profiles()) {
        return Err(format!(
            "{why} (module request IDs are 700-7F7, 18DAxxF1 on 29-bit CAN, or 6F1.12 with a BMW module's address)"
        ));
    }
    let m = vehicles::ModuleAddr {
        tx,
        rx,
        name: "module".into(),
        ext,
        bus: None,
        kind: String::new(),
        checked: false,
        source: String::new(),
        same_as: None,
    };
    if !uds::at_module(elm, &m, |l| uds::present(l, tx, m.rx())).map_err(e)? {
        return Err(format!("nothing answered at {id}"));
    }
    let mut read = uds::read_module(elm, &m).map_err(e)?;
    // the VIN it keeps beside the vehicle's (09 02): one that is not the vehicle's is masked (ICA-178)
    let obd = j1979::vins(elm).unwrap_or_else(|why| {
        eprintln!("note: the VIN (09 02) could not be read ({why})");
        Vec::new()
    });
    let profile = obd
        .first()
        .and_then(|v| Some(vehicles::for_vin(&profiles(), &v.1)?.for_vehicle(Some(&v.1))));
    read.addr.checked = profile.as_ref().is_some_and(|p| {
        p.modules.iter().any(|k| {
            k.checked && (k.tx, k.rx(), k.ext) == (read.addr.tx, read.addr.rx(), read.addr.ext)
        })
    });
    let vins = icarus_obd::vincheck::of_scan(
        &obd,
        &[(read.addr.rx(), read.addr.ext, read.identity.as_slice())],
        profile.as_ref(),
    );
    let identity = vins.identity_shown(&read.identity);
    for line in module_lines(&read, &identity, vins.flag((read.addr.rx(), read.addr.ext))) {
        say!("{line}");
    }
    // a public list's name for it (ICA-292): shown, never acted on
    if let Some(l) = profile
        .as_ref()
        .and_then(|p| p.listed_at(read.addr.tx, read.addr.ext))
    {
        say!(
            "     {:<17} {}, not confirmed on this vehicle",
            "maybe",
            l.says()
        );
    }
    for n in &vins.notes {
        say!("VINs: {n}.");
    }
    if args.opt("discover").is_some() {
        discover_module(elm, args, &read)?;
    }
    Ok(())
}

/// `icarus obd module ID --discover` (ICA-125): what the module just read (`read`: its identity and codes) has besides,
/// by discovery's reads (`icarus_obd::discover`): every code it can set (19 0A), its identification block (22
/// F180-F1FF) and, on a make that keeps them, its local identifiers by their bit maps (21 00, 20...). Reads only,
/// through discovery's allow-list, module data's gates and the pacer. A module that is not known, that the gates keep
/// to identity only, or that called itself an airbag or key module in the identity just read is sent nothing more, and
/// the reason is shown. Ctrl+C ends it between two reads with what was read shown.
///
/// The identification block takes what the identity read has just brought for F187 and its like (`Scanned::answers`)
/// and does not ask those again (ICA-230).
fn discover_module(elm: &mut dyn Link, args: &Args, read: &uds::Scanned) -> Result<(), String> {
    use icarus_obd::discover;
    let g = gated(elm, args)?;
    let vehicle = discover::Vehicle {
        profiles: &g.all,
        make: g.make.as_deref(),
        also: g.also.as_deref(),
        set: g.set.as_ref(),
        fence: &g.fence,
        vin: g.vin.as_deref(),
    };
    let m = &read.addr;
    let show = |what: &str, lines: Vec<String>| {
        for (i, line) in lines.iter().enumerate() {
            say!("     {:<17} {line}", if i == 0 { what } else { "" });
        }
    };
    icarus_obd::actuator::catch_interrupt_once();
    let mut pacer =
        icarus_obd::moddata::Pacer::real(icarus_obd::link::Link::stand_in(elm).is_some());
    // what the identity read brought: the name checks read what the module said of itself there (but the VIN), and the
    // identification block asks none of those identifiers again
    let found = match discover::module(elm, &mut pacer, &vehicle, m, &read.answers) {
        Ok(found) => found,
        Err(why) => {
            show("discovery", vec![why]);
            return Ok(());
        }
    };
    show(
        "codes it can set",
        found.codes.map_or_else(|why| vec![why], |c| c.lines()),
    );
    show(
        "ID block",
        found
            .identification
            .map_or_else(|why| vec![why], |b| b.lines()),
    );
    show(
        "local identifiers",
        found.local.map_or_else(|why| vec![why], |l| l.lines()),
    );
    Ok(())
}

/// `icarus obd discover [MODULE]` and `icarus obd find MODULE` (ICA-126): the identifier sweep
/// (`icarus_obd::discover::sweep`). I start it; it is no tool of `icarus mcp`. `discover` walks the bit maps and then the
/// data identifiers by priority of one module, or of every module the make's profile names; `find` asks one module for
/// 21 01 to 21 FF. Reads only, paced, through discovery's allow-list; ignition on, engine off, parked. Each identifier
/// that answers becomes an unnamed placeholder in the set `found-MAKE` of my module-data library (under Bench/LABEL in a
/// bench session, never a vehicle's folder), each refusal reaches the vehicle's record, and a second run goes on where the
/// record says the first stopped. `--charger` says a charger or maintainer is on the battery (logged); `--range
/// 1F00-1FFF` limits the data identifiers asked.
fn obd_sweep(elm: &mut dyn Link, args: &Args, find: bool) -> Result<(), String> {
    use icarus_obd::discover::{self, sweep};
    let g = gated(elm, args)?;
    let vehicle = discover::Vehicle {
        profiles: &g.all,
        make: g.make.as_deref(),
        also: g.also.as_deref(),
        set: g.set.as_ref(),
        fence: &g.fence,
        vin: g.vin.as_deref(),
    };
    let modules: Vec<vehicles::ModuleAddr> = match (args.pos.as_slice(), find) {
        ([id], _) => vec![module_arg(id)?],
        ([], false) => {
            let make = g
                .make
                .as_deref()
                .ok_or("this vehicle's make is not known (--make NAME names it): name a module, or the make")?;
            let p = vehicles::find(&g.all, make)?;
            vehicles::candidates_on(p, elm.protocol())
        }
        _ => {
            return Err(
                "usage: icarus obd find ID[.ADDRESS][/ANSWER_ID] [--charger] --adapter A  (21 01 to 21 FF of one module)"
                    .into(),
            )
        }
    };
    let mut o = sweep::Options::new(if find {
        sweep::Mode::Find
    } else {
        sweep::Mode::Discover
    });
    o.charger = args.opt("charger").is_some();
    if let Some(r) = args.opt("range") {
        let bad = || format!("--range {r}: two identifiers in hex, as 1F00-1FFF");
        let (a, b) = r.split_once('-').ok_or_else(bad)?;
        let (a, b) = (
            u16::from_str_radix(a, 16).map_err(|_| bad())?,
            u16::from_str_radix(b, 16).map_err(|_| bad())?,
        );
        o.range = Some(a..=b);
    }
    let record = g
        .vin
        .as_deref()
        .and_then(|v| icarus_obd::record::path(v).ok())
        .map(|p| icarus_obd::record::load_in(&p))
        .unwrap_or_default();
    // where what answers goes, as placeholders in a set: a bench session's folder, else my library. One that cannot be read
    // whole is said now: the record would not ask for what this finds again
    let root = match icarus_obd::bench::session_folder() {
        Some(r) => r?,
        None => icarus_obd::moddata::user_dir().ok_or("no place for a module-data set")?,
    };
    let name = sweep::set_name(g.make.as_deref());
    if root.join(&name).exists() {
        let mend = |why: String| {
            format!("{why}\nmend it, or move it away, first: what answers is written in its set (nothing was asked)")
        };
        let (_, _, unread) = icarus_obd::moddata::read_dir(&root.join(&name)).map_err(mend)?;
        if let Some((file, why)) = unread.first() {
            return Err(mend(format!("{file}: {why}")));
        }
    }
    icarus_obd::actuator::catch_interrupt_once();
    let stand_in = icarus_obd::link::Link::stand_in(elm).is_some();
    let mut pacer = icarus_obd::moddata::Pacer::real(stand_in);
    if o.charger {
        icarus_obd::audit::log(
            "discover: a charger or maintainer on the battery, as the owner says",
        );
    }
    let report = sweep::run(
        elm,
        &mut pacer,
        &mut sweep::StandardVitals,
        &vehicle,
        &modules,
        &o,
        &record,
    );
    for line in report.lines() {
        say!("{line}");
    }
    icarus_obd::audit::log(&format!(
        "{}: {} module(s), {} found, ended: {}",
        if find { "find" } else { "discover" },
        report.modules.len(),
        report.modules.iter().map(|m| m.found.len()).sum::<usize>(),
        report.ended.as_deref().unwrap_or("modules done")
    ));
    let defs: Vec<_> = report
        .modules
        .iter()
        .zip(&modules)
        .filter_map(|(r, m)| sweep::placeholders(m, &r.found))
        .collect();
    if defs.is_empty() {
        return Ok(());
    }
    // read anew, since a value may have been named meanwhile; what of it cannot be read now is kept beside it (`write_set`)
    let existing = icarus_obd::moddata::read_dir(&root.join(&name))
        .ok()
        .map(|(set, mods, _)| (set, mods));
    let imp = sweep::set_of(
        &name,
        g.make.as_deref(),
        &icarus_obd::bench::utc_now().1[..10],
        existing,
        defs,
    );
    let (dir, copies) = icarus_obd::moddata::write_set(&root, &imp, true)?;
    data::say_copies(&copies);
    say!(
        "Found identifiers written as unnamed placeholders in {} (not verified; icarus data names them).",
        dir.display()
    );
    Ok(())
}

/// A module as `icarus obd module` is told one: `7E0`, `713/77D`, `750.40`, `18DA30F1`.
fn module_arg(id: &str) -> Result<vehicles::ModuleAddr, String> {
    let (t, r) = id.split_once('/').map_or((id, None), |(a, b)| (a, Some(b)));
    let (t, x) = t.split_once('.').map_or((t, None), |(a, b)| (a, Some(b)));
    let hex = |s: &str| {
        u32::from_str_radix(s.trim_start_matches("0x"), 16)
            .map_err(|_| format!("{s} is not a module ID in hex"))
    };
    let tx = hex(t)?;
    if let Some(why) = vehicles::request_id_refused(tx, &profiles()) {
        return Err(why);
    }
    Ok(vehicles::ModuleAddr {
        tx,
        rx: r.map(hex).transpose()?,
        name: "module".into(),
        ext: x
            .map(|b| {
                u8::from_str_radix(b, 16).map_err(|_| format!("{b} is not an address byte in hex"))
            })
            .transpose()?,
        bus: None,
        kind: String::new(),
        checked: false,
        source: String::new(),
        same_as: None,
    })
}

/// `icarus obd checklist` (ICA-129): prints the fixed, safe list of marks to enter while reading (`labels::STEPS`), and
/// with `--step N` enters one (`Checklist::enter`): `--speed MPH` is the road speed the screen reads, and a mark is refused
/// while it is above 0 or none is given (the screen is locked); `--who passenger` marks during a drive and `--who afterward`
/// adds one from the timeline. The mark comes out as the `# mark:` line a run of timed reads (`obd suggest`) keeps. Nothing
/// is read from the vehicle or sent to it.
fn obd_checklist(args: &Args) -> Result<(), String> {
    use icarus_obd::labels;
    let Some(step) = args.opt("step") else {
        say!(
            "Marks for labeling what an unnamed identifier is (enter them with obd suggest's marks, or here with --step N):"
        );
        for (i, s) in labels::STEPS.iter().enumerate() {
            say!(
                "  {}. {:<18} {}{}",
                i + 1,
                s.mark,
                s.words,
                if s.parked_only {
                    ""
                } else {
                    " (a passenger may mark it during a drive)"
                }
            );
        }
        say!(
            "Shift with a foot on the brake, the parking brake set and the wheels chocked. Entering a mark takes the road speed \
             (--speed MPH) and is locked while it is above 0 or not given: a passenger marks during a drive (--who passenger), \
             or marks are added afterward from the timeline (--who afterward --at SECONDS)."
        );
        return Ok(());
    };
    let n: usize = step
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=labels::STEPS.len()).contains(n))
        .ok_or_else(|| format!("--step needs a number from 1 to {}", labels::STEPS.len()))?;
    let t = args
        .opt("at")
        .map(|v| {
            v.parse::<f64>()
                .ok()
                .filter(|t| t.is_finite() && *t >= 0.0)
                .ok_or_else(|| "--at needs seconds, 0 or more".to_string())
        })
        .transpose()?
        .unwrap_or(0.0);
    let mut list = labels::Checklist::default();
    if args.opt("who") == Some("afterward") {
        list.add_afterward(n - 1, t)?;
    } else {
        let who = match args.opt("who").unwrap_or("driver") {
            "driver" => labels::Who::Driver,
            "passenger" => labels::Who::Passenger,
            other => {
                return Err(format!(
                    "--who is driver, passenger or afterward, not {other}"
                ))
            }
        };
        let speed = match args.opt("speed") {
            Some(v) => Some(labels::mph_to_kmh(v).ok_or("--speed needs miles per hour")?),
            None => None,
        };
        list.enter(n - 1, t, who, speed)?;
    }
    for (t, name) in list.for_naming() {
        say!("# mark: {t:.3} {name}");
    }
    Ok(())
}

/// `icarus obd dbc [FILE] [--reads RUN] [--frames CAPTURE] [--store NAME]` (ICA-129): checks a DBC file I downloaded
/// (opendbc's Toyota file): outside any working tree of a repository, its license known, then counts what it names. It is
/// read from my own copy only, never bundled. With `--reads` (a run `obd suggest` kept: the standard values and the
/// answers of the requests with unnamed bytes) each unnamed byte is labeled from its features and scalings; with
/// `--frames` (a candump or ASC capture of the bus, read passively) the broadcast frames are mapped, by the DBC's names
/// where it names them. Every result is a proposal, shown with its evidence and stored unverified in Icarus's state
/// folder (`labels::proposals_dir`); nothing is written into a vehicle's profile, and nothing is sent to a vehicle.
fn obd_dbc(args: &Args) -> Result<(), String> {
    use icarus_obd::labels;
    let dbc = match args.pos.as_slice() {
        [file] => {
            let d = labels::load_dbc(std::path::Path::new(file))?;
            say!(
                "{}: license {}; {} messages, {} signals (sha256 {}; read from this copy only; nothing is kept or bundled)",
                d.file,
                d.license,
                d.messages.len(),
                d.messages.iter().map(|m| m.signals.len()).sum::<usize>(),
                d.sha256
            );
            Some(d)
        }
        [] if args.opt("reads").is_some() || args.opt("frames").is_some() => None,
        _ => {
            return Err(
                "usage: icarus obd dbc [FILE] [--reads RUN] [--frames CAPTURE] [--store NAME]"
                    .into(),
            )
        }
    };
    if args.opt("reads").is_none() && args.opt("frames").is_none() {
        return Ok(());
    }
    if args.opt("frames").is_some() && args.opt("reads").is_none() {
        return Err(
            "--frames needs --reads too: the standard values of the same drive to compare with"
                .into(),
        );
    }
    let run =
        icarus_obd::naming::read_file(std::path::Path::new(args.opt("reads").unwrap_or_default()))
            .map_err(|e| format!("--reads: {e}"))?;
    let refs = labels::refs_of(
        &run.session
            .standard
            .iter()
            .map(|s| (s.pid, s.reads.clone()))
            .collect::<Vec<_>>(),
    );
    let mut found = Vec::new();
    for u in &run.session.unknown {
        found.extend(labels::label_reads(
            &format!("{} {}", u.module, u.request),
            &u.named,
            &u.reads,
            &refs,
        ));
    }
    for p in &mut found {
        p.set = run.set.clone();
    }
    // which drive they come from, by its file's bytes, wherever it is kept (ICA-303)
    let run_id = std::fs::read(args.opt("reads").unwrap_or_default())
        .map(|b| icarus_core::moddata::sha256_hex(&b))
        .map_err(|e| format!("--reads: {e}"))?;
    if let Some(cap) = args.opt("frames") {
        let frames: Vec<labels::Frame> = icarus_obd::canlog::read_file(cap)
            .map_err(|e| format!("--frames: {e}"))?
            .into_iter()
            .filter(|r| !r.remote)
            .map(|r| labels::Frame {
                t: r.at,
                id: r.id,
                data: r.data,
            })
            .collect();
        found.extend(labels::map_frames(&frames, &refs, dbc.as_ref()));
    }
    for p in &mut found {
        p.run = run_id.clone();
    }
    let store = args.opt("store").unwrap_or("latest");
    // a guest session keeps nothing, so it changes nothing kept either
    let old = match labels::proposals_dir() {
        Some(dir) if !icarus_obd::guest::on() => {
            labels::drop_old_in(&dir, store, &run_id, args.opt("frames").is_some(), &found)?
        }
        _ => 0,
    };
    if old > 0 {
        say!("{old} kept proposal(s) from this drive are no longer made, and are not listed any more.");
    }
    if found.is_empty() {
        say!("Nothing to propose: no field showed a kind or a scaling that fits over enough samples.");
        return Ok(());
    }
    say!("Proposals (unverified guesses to check; none is written into a profile):");
    for p in &found {
        say!("  {}", p.line());
        for e in &p.evidence {
            say!("      {e}");
        }
    }
    // a guest session saves nothing, proposals included
    icarus_obd::guest::writes("the proposals")?;
    let dir = labels::proposals_dir().ok_or("no state folder to keep proposals in")?;
    let kept = labels::store_in(&dir, store, &found)?;
    say!(
        "{} proposal(s) kept, unverified, in {} (outside the repository){}. Nothing here changes a vehicle's profile.",
        kept.kept,
        kept.path.display(),
        match kept.confirmed {
            0 => String::new(),
            n => format!("; {n} confirmed before, left as confirmed"),
        }
    );
    if found.iter().any(|p| p.field().is_ok()) {
        say!(
            "Each stays unverified until you confirm it by typing its name: icarus data proposals{} numbers them, then \
             icarus data confirm.",
            if store == "latest" {
                String::new()
            } else {
                format!(" --store {store}")
            }
        );
    }
    Ok(())
}

fn cmd_vin(a: &[String]) -> Result<(), String> {
    let online = a.iter().any(|x| x == "--nhtsa");
    let rest: Vec<&String> = a.iter().filter(|x| *x != "--nhtsa").collect();
    let [v] = rest.as_slice() else {
        return Err("usage: icarus vin VIN [--nhtsa]".into());
    };
    let i = vin::decode(v)?;
    let all = profiles();
    println!("VIN          {}", i.vin);
    println!("made in      {} (position 1)", i.region);
    println!(
        "maker code   {} (positions 1-3){}",
        i.wmi,
        vehicles::for_vin(&all, &i.vin)
            .map(|p| format!(": {}", p.name))
            .unwrap_or_default()
    );
    println!(
        "vehicle      {} (positions 4-8: model, body, engine; the maker's own code)",
        &i.vin[3..8]
    );
    if let Some(m) = i.year.and_then(|y| icarus_obd::vinmodel::model(&i.vin, y)) {
        println!("model        {m} (positions 1-8, by NHTSA's public decoder)");
    }
    let spec = i
        .year
        .map(|y| icarus_obd::vinmodel::spec(&i.vin, y))
        .unwrap_or_default();
    for (what, is) in [
        ("engine", spec.engine()),
        ("body, drive", spec.body_and_drive()),
    ] {
        if !is.is_empty() {
            println!("{what:<12} {is}");
        }
    }
    println!(
        "check digit  {} (position 9){}",
        &i.vin[8..9],
        match i.check_digit_ok {
            Some(true) => ": adds up",
            Some(false) => ": does NOT add up",
            None => "",
        }
    );
    println!(
        "model year   {} (position 10)",
        i.year.map_or("-".to_string(), |y| y.to_string())
    );
    println!("plant        {} (position 11)", &i.vin[10..11]);
    println!("serial       {} (positions 12-17)", &i.vin[11..]);
    for p in i.problems {
        println!("note: {p}");
    }
    if online {
        eprintln!("asking NHTSA (this sends the VIN to NHTSA)...");
        let d = nhtsa::decode_vin(&i.vin)?;
        println!("\nNHTSA: {}", d.name());
        for (k, val) in [
            ("trim", &d.trim),
            ("drive", &d.drive),
            ("body", &d.body),
            ("fuel", &d.fuel),
            ("built in", &d.plant_country),
        ] {
            if !val.is_empty() {
                println!("  {k:<9} {val}");
            }
        }
        if let Some(n) = &d.note {
            println!("  note: {n}");
        }
        println!("Name it: icarus garage {} \"{}\"", i.vin, d.name());
    }
    Ok(())
}

fn cmd_vehicles() -> Result<(), String> {
    for p in profiles() {
        let n = vehicles::candidates(&p).len();
        println!("{:<12} {}  [{}]", p.id, p.name, p.source);
        if !p.wmi.is_empty() {
            println!(
                "             VIN starts {}; {n} module addresses",
                p.wmi.join(" ")
            );
        }
    }
    println!(
        "\nAdd or correct a make: copy one of crates/icarus-obd/vehicles/*.toml into {}.",
        vehicles::user_dir().map_or(folders::words("~/.config/icarus/vehicles"), |d| d
            .display()
            .to_string())
    );
    Ok(())
}

fn e(x: icarus_obd::elm::ObdError) -> String {
    x.to_string()
}

/// The first lines of `icarus obd info`: the adapter, the battery, the protocol, and why no writes when there are none.
fn info_header(elm: &mut dyn Link) {
    say!("Adapter:   {}", elm.adapter());
    if let Some(v) = elm.voltage() {
        say!("Battery:   {v:.1} V at the OBD port");
    }
    say!("Protocol:  {}", elm.protocol().describe());
    if icarus_obd::guest::on() {
        say!("Writes:    none: a guest session (--guest): nothing is changed on the vehicle, nothing of it is kept");
    } else if let Some(label) = icarus_obd::bench::session() {
        say!(
            "Writes:    none: a bench session (--bench {label}): nothing is changed on the ECM, nothing is kept under \
             its VIN, and what is read goes under Bench/{label}"
        );
    } else if lock::session_read_only() {
        say!("Writes:    none: this session is read-only (--read-only or ICARUS_READ_ONLY=1)");
    }
}

fn obd_info(elm: &mut dyn Link) -> Result<(), String> {
    // a vehicle over DoIP (ICA-191): UDS only, at the module the link names
    if elm.doip_target().is_some() {
        return doip::obd_info(elm);
    }
    if elm.obd_on_uds() {
        return obd_info_uds(elm);
    }
    info_header(elm);
    say!(
        "VIN:       {}",
        j1979::vin(elm)
            .map_err(e)?
            .unwrap_or_else(|| "(not given)".into())
    );
    let names = j1979::ecu_names(elm).map_err(e)?;
    let cals = j1979::calibration_ids(elm).map_err(e)?;
    let cvns = j1979::cvns(elm).map_err(e)?;
    let sup = j1979::supported(elm).map_err(e)?;
    // the service 09 info types each module offers (09 00, ICA-125): one read, through discovery's allow-list
    let stand_in = icarus_obd::link::Link::stand_in(elm).is_some();
    let info =
        icarus_obd::discover::info_types(elm, &mut icarus_obd::moddata::Pacer::real(stand_in))
            .unwrap_or_else(|why| {
                eprintln!("note: the modules' info types (09 00) were not read: {why}");
                Vec::new()
            });
    say!("\nModules:");
    for (from, module, _) in &sup {
        let name = names
            .iter()
            .find(|n| &n.0 == from)
            .and_then(|n| n.2.first().cloned())
            .unwrap_or_default();
        say!(
            "  {from}  {module}{}",
            if name.is_empty() {
                String::new()
            } else {
                format!(": {name}")
            }
        );
        if let Some(c) = cals.iter().find(|c| &c.0 == from) {
            say!("        calibration: {}", c.2.join(", "));
        }
        if let Some(c) = cvns.iter().find(|c| &c.0 == from) {
            say!("        verification number (CVN): {}", c.1.join(", "));
        }
        if let Some(i) = info.iter().find(|i| &i.0 == from) {
            let types: Vec<String> =
                i.2.iter()
                    .map(|n| match j1979::info_type_name(*n) {
                        Some(name) => format!("{n:02X} {name}"),
                        None => format!("{n:02X}"),
                    })
                    .collect();
            say!("        info types (service 09): {}", types.join(", "));
        }
    }
    for line in monitor_info(elm)? {
        say!("{line}");
    }
    if let Ok(a) = elm.request(&[0x01, 0x03]) {
        if let Some(x) = a
            .iter()
            .find(|a| a.data.len() >= 3 && a.data[..2] == [0x41, 0x03])
        {
            say!("\nFuel system: {}", j1979::fuel_system(x.data[2]));
        }
    }
    Ok(())
}

/// `icarus obd info` of a vehicle on OBD over UDS (SAE J1979-2, ICA-188, `j1979_2`): its modules with their names,
/// calibration IDs and CVNs (22 F8xx), each module's codes asking for the check-engine light and its readiness by group
/// (service 19).
fn obd_info_uds(elm: &mut dyn Link) -> Result<(), String> {
    use icarus_obd::j1979_2;
    info_header(elm);
    say!(
        "OBD:       on UDS (SAE J1979-2): live values, vehicle information, codes and readiness are read with UDS's \
         reading services"
    );
    say!(
        "VIN:       {}",
        j1979::vin(elm)
            .map_err(e)?
            .unwrap_or_else(|| "(not given)".into())
    );
    let names = j1979_2::ecu_names(elm).map_err(e)?;
    let cals = j1979_2::calibration_ids(elm).map_err(e)?;
    let cvns = j1979_2::cvns(elm).map_err(e)?;
    let sup = j1979_2::supported(elm).map_err(e)?;
    let codes = j1979_2::codes(elm).map_err(e)?;
    let ready = j1979_2::readiness(elm).map_err(e)?;
    say!("\nModules:");
    for (from, module, _) in &sup {
        let name = names
            .iter()
            .find(|n| &n.0 == from)
            .and_then(|n| n.2.first().cloned())
            .unwrap_or_default();
        say!(
            "  {from}  {module}{}",
            if name.is_empty() {
                String::new()
            } else {
                format!(": {name}")
            }
        );
        if let Some(c) = cals.iter().find(|c| &c.0 == from) {
            say!("        calibration: {}", c.2.join(", "));
        }
        if let Some(c) = cvns.iter().find(|c| &c.0 == from) {
            say!("        verification number (CVN): {}", c.1.join(", "));
        }
    }
    // every module found by any of the reads, in the order first seen
    let mut modules: Vec<(String, &'static str)> = Vec::new();
    let seen = sup
        .iter()
        .map(|m| (m.0.clone(), m.1))
        .chain(codes.modules.iter().map(|m| (m.0.clone(), m.1)))
        .chain(codes.refused.iter().map(|r| (r.from.clone(), r.module)))
        .chain(ready.modules.iter().map(|m| (m.0.clone(), m.1)))
        .chain(ready.refused.iter().map(|r| (r.from.clone(), r.module)));
    for m in seen {
        if !modules.iter().any(|x| x.0 == m.0) {
            modules.push(m);
        }
    }
    for (from, module) in &modules {
        say!("\n{module} ({from}):");
        match (
            codes.modules.iter().find(|c| &c.0 == from),
            codes.refused.iter().find(|r| &r.from == from),
        ) {
            (Some((_, _, list)), _) => {
                let light = list.iter().filter(|c| c.light()).count();
                let confirmed = list.iter().filter(|c| c.confirmed()).count();
                say!(
                    "  check-engine light {}, {confirmed} confirmed code(s)",
                    if light > 0 {
                        format!("asked for by {light} code(s)")
                    } else {
                        "not asked for".to_string()
                    }
                );
            }
            (None, Some(r)) => say!(
                "  check-engine light and codes not read: {} (19 42)",
                r.words()
            ),
            (None, None) => say!("  check-engine light and codes: no answer to 19 42"),
        }
        if let Some(r) = ready.refused.iter().find(|r| &r.from == from) {
            say!("  readiness not read in full: {} (19 56)", r.words());
        }
        let groups = ready
            .modules
            .iter()
            .find(|m| &m.0 == from)
            .map(|m| &m.2[..])
            .unwrap_or_default();
        for g in groups {
            say!(
                "  {:<28} {}; this drive cycle: {}",
                g.name,
                if g.complete {
                    "complete"
                } else {
                    "not yet run since codes were cleared"
                },
                if g.this_cycle {
                    "complete"
                } else {
                    "not complete yet"
                }
            );
        }
    }
    say!(
        "\nReadiness by group (service 19 56): the groups' names are as I remember SAE J1979-2's list, not checked \
         against it."
    );
    Ok(())
}

/// What `icarus obd info` says of the monitors and what goes with them (ICA-173, ICA-174), read from the vehicle: each
/// module's check-engine light and monitors (since codes were cleared, and this drive cycle where the module gives PID
/// 41), the OBD standard the vehicle meets (PID 1C), whether its codes were cleared recently, and the monitors' in-use
/// counters (09 08 or 0B).
fn monitor_info(elm: &mut dyn Link) -> Result<Vec<String>, String> {
    let answers = elm.request(&[0x01, 0x01]).map_err(e)?;
    let monitors: Vec<(String, j1979::Monitors)> = answers
        .iter()
        .filter(|a| a.data.len() >= 6 && a.data[..2] == [0x41, 0x01])
        .filter_map(|a| {
            j1979::monitors(&a.data[2..]).map(|m| (format!("{} ({})", a.module(), a.from), m))
        })
        .collect();
    let extras = report::Extras::read(elm, &monitors);
    let mut out = Vec::new();
    for (module, m) in &monitors {
        out.push(format!("\n{module}:"));
        out.push(format!(
            "  check-engine light {}, {} confirmed code(s){}",
            if m.mil { "ON" } else { "off" },
            m.codes,
            if m.diesel { "; diesel monitors" } else { "" }
        ));
        let cycle = extras
            .cycle
            .iter()
            .find(|c| &c.0 == module)
            .map(|c| &c.1[..]);
        for (name, done) in &m.tests {
            out.push(format!(
                "  {:<28} {}",
                name,
                j1979::monitor_words(name, *done, cycle)
            ));
        }
    }
    if let Some(s) = report::Extras::standard_words(&extras.standards) {
        out.push(format!("\nOBD standard: {s}"));
    }
    if let Some(c) = &extras.cleared {
        out.push(format!("\nCodes recently cleared? {}", c.headline()));
        out.extend(c.notes().into_iter().map(|n| format!("  {n}")));
    }
    for u in &extras.in_use {
        out.push(format!(
            "\nHow often the monitors have run, {} ({}):",
            u.module, u.from
        ));
        out.extend(j1979::in_use_lines(u).into_iter().map(|l| format!("  {l}")));
    }
    Ok(out)
}

/// One code: its meaning, where to start, the parts usually involved, and links to look it up.
fn print_code(
    code: &str,
    states: &str,
    profile: Option<&vehicles::Profile>,
    vehicle: Option<&garage::Described>,
    fit: &vehicles::VehicleFit,
    indent: &str,
) {
    // a maker's code by its meaning for this vehicle (ICA-177)
    match dtc::explain_for(code, profile, fit) {
        Err(e) => say!("{indent}{code}: {e}"),
        Ok(i) => {
            let text = i.text.clone().unwrap_or_else(|| {
                if i.standard {
                    "(Icarus has no words for this code yet)".into()
                } else {
                    "the maker's own code: look it up for this make".into()
                }
            });
            say!(
                "{indent}{code}{}  {text}",
                if states.is_empty() {
                    String::new()
                } else {
                    format!(" ({states})")
                }
            );
            if let Some(r) = &i.reference {
                say!("{indent}    source: {r}");
            }
            if let Some(h) = i.hint {
                say!("{indent}    where to start: {h}");
            }
            for (label, t) in dtc::depth(&i) {
                say!("{indent}    {}: {t}", label.to_lowercase());
            }
            let parts = dtc::parts(code);
            if !parts.is_empty() {
                say!("{indent}    parts usually involved: {}", parts.join(", "));
            }
            say!(
                "{indent}    look it up: {}",
                lookup::code_search(code, i.text.as_deref(), vehicle)
            );
            if let Some(p) = parts.first() {
                say!(
                    "{indent}    find parts: {}",
                    lookup::part_search(p, vehicle)
                );
            }
        }
    }
}

fn obd_codes(elm: &mut dyn Link) -> Result<(), String> {
    // a vehicle over DoIP (ICA-191): the codes of the module the link names, by UDS's 19 02
    if elm.doip_target().is_some() {
        return doip::obd_codes(elm);
    }
    let all = profiles();
    let vin = j1979::vin(elm).map_err(e)?;
    let profile = vin.as_deref().and_then(|v| vehicles::for_vin(&all, v));
    let vehicle = vin.as_deref().and_then(garage::get);
    let fit = vehicles::VehicleFit::with(vin.as_deref(), vehicle.as_ref());
    // only a VIN that names a vehicle is offered a garage entry: never a stand-in's, a blank one or a bench session's
    if vehicle.is_none() {
        if let Some(v) = vin.as_deref().filter(|v| garage::storable(v)) {
            say!("(Name this vehicle once for better searches and parts links: icarus garage {v} \"2017 Toyota Tacoma 3.5L V6\")\n");
        }
    }
    let mut readings: Vec<icarus_obd::history::Reading> = Vec::new();
    // a vehicle on OBD over UDS (ICA-188): its codes by service 19, each with its failure type beside it
    let uds = elm.obd_on_uds();
    let none = || icarus_obd::j1979_2::Read {
        modules: vec![],
        refused: vec![],
    };
    let (uds_codes, uds_permanent) = if uds {
        (
            icarus_obd::j1979_2::codes(elm).map_err(e)?,
            icarus_obd::j1979_2::permanent(elm).map_err(e)?,
        )
    } else {
        (none(), none())
    };
    // a module that refused a read is said, never taken for one with no codes, and keeps the history from a read in part
    let mut refused_any = false;
    for (kind, label, key) in [
        (DtcKind::Stored, "Stored (confirmed)", "stored"),
        (DtcKind::Pending, "Pending (seen once)", "pending"),
        (DtcKind::Permanent, "Permanent", "permanent"),
    ] {
        // each code with what is said beside it (on OBD over UDS, its failure type), and the modules that refused
        let mut refusals: Vec<String> = Vec::new();
        let list: j1979::PerModule<Vec<(String, String)>> = if uds {
            let of_kind = |c: &icarus_obd::j1979_2::Code| match kind {
                DtcKind::Stored => c.confirmed(),
                DtcKind::Pending => c.pending() && !c.confirmed(),
                DtcKind::Permanent => true,
            };
            let from = if kind == DtcKind::Permanent {
                &uds_permanent
            } else {
                &uds_codes
            };
            refusals = from.refused.iter().map(|r| r.words()).collect();
            from.modules
                .iter()
                .map(|(f, m, codes)| {
                    let codes = codes
                        .iter()
                        .filter(|c| of_kind(c))
                        .map(|c| (c.code.clone(), c.words()))
                        .collect();
                    (f.clone(), *m, codes)
                })
                .collect()
        } else {
            j1979::dtcs(elm, kind)
                .map_err(e)?
                .into_iter()
                .map(|(f, m, codes)| {
                    (
                        f,
                        m,
                        codes.into_iter().map(|c| (c, String::new())).collect(),
                    )
                })
                .collect()
        };
        readings.push((
            key.to_string(),
            list.iter()
                .flat_map(|(from, module, codes)| {
                    codes
                        .iter()
                        .map(move |c| (format!("{module} ({from})"), c.0.clone()))
                })
                .collect(),
        ));
        let any = list.iter().any(|l| !l.2.is_empty());
        say!(
            "{label}: {}",
            if any || !refusals.is_empty() {
                ""
            } else {
                "none"
            }
        );
        for r in &refusals {
            say!("  not read: {r}");
        }
        refused_any |= !refusals.is_empty();
        for (from, module, codes) in list.iter().filter(|l| !l.2.is_empty()) {
            say!("  {module} ({from}):");
            for (c, states) in codes {
                print_code(c, states, profile, vehicle.as_ref(), &fit, "    ");
            }
        }
    }
    if refused_any {
        eprintln!("note: the code history is not saved from a read a module refused");
    } else if let Err(why) = icarus_obd::history::record(vin.as_deref(), &readings) {
        eprintln!("note: the code history could not be saved: {why}");
    }
    // the freeze frame is service 02's; OBD on UDS keeps its own as each code's snapshot records, not read here
    let frames = if uds {
        vec![]
    } else {
        j1979::freeze_frame(elm).map_err(e)?
    };
    for f in frames {
        say!(
            "\nFreeze frame, {} ({}){}: what the engine was doing when the code set",
            f.module,
            f.from,
            f.code
                .as_ref()
                .map(|c| format!(", stored by {c}"))
                .unwrap_or_default()
        );
        // the units setting (ICARUS_UNITS, else the locale), as live values: US first with metric after, or metric (ICA-202)
        let us = icarus_core::moddata::units::us_customary();
        for (p, v) in &f.values {
            if let Some(x) = j1979::pid(*p) {
                let shown = if us {
                    icarus_obd::units::both_pid(*p, x.unit, *v, 1)
                } else {
                    format!("{v:.1} {}", x.unit).trim_end().to_string()
                };
                say!("  {:<36} {shown}", x.name);
            }
        }
    }
    say!("\nicarus obd scan reads every module's own codes (ABS, airbags, body...); icarus obd report saves all of it.");
    Ok(())
}

/// The service routines known for the connected vehicle: its profile by its VIN, or by the bench make this run named
/// (ICA-222: `write_make`). Says the make.
fn vehicle_services(elm: &mut dyn Link) -> Result<Vec<icarus_obd::service::ServiceDef>, String> {
    let all = profiles();
    let (vin, profile, make) = write_make(elm, &all)?;
    println!("Make: {}.", make.words());
    Ok(vehicles::services_for(profile.as_ref(), vin.as_deref()))
}

fn obd_services(elm: &mut dyn Link) -> Result<(), String> {
    let list = vehicle_services(elm)?;
    if list.is_empty() {
        println!(
            "No service routines are known for this vehicle yet: their IDs are the maker's own. They go in the vehicle's \
             profile as [[service]] entries, learned by watching another tool (icarus learn) or from the maker's service \
             information."
        );
    }
    for s in &list {
        let conds: Vec<&str> = s.conditions.iter().map(|c| c.describe()).collect();
        println!(
            "{}  ({}, routine {:04X}{}{})",
            s.name,
            s.at(),
            s.routine,
            if s.wired { ", wired only" } else { "" },
            if s.checked {
                ""
            } else {
                ", not yet checked on a vehicle"
            }
        );
        if !conds.is_empty() {
            println!("    needs: {}", conds.join(", "));
        }
        if !s.warning.is_empty() {
            println!("    {}", s.warning);
        }
    }
    Ok(())
}

/// `icarus obd service "NAME" --adapter A --yes`: runs one of the vehicle's service routines (without --yes, says what it
/// would do and stops).
fn obd_service(args: &Args) -> Result<(), String> {
    let [name] = args.pos.as_slice() else {
        return Err(
            "usage: icarus obd service \"NAME\" --adapter A [--yes]   (names: icarus obd services)"
                .into(),
        );
    };
    // asked of the port connect() opened (ICA-206), as the window asks it: a symlink moved since cannot change it
    let mut elm = connect(args)?;
    bench_make(&mut *elm, args)?;
    let (spec, _) = adapter_target(args)?;
    let wired = cable(&*elm, &spec).is_ok();
    let list = vehicle_services(&mut elm)?;
    let s = list
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .ok_or(format!(
            "no service routine {name:?} for this vehicle (icarus obd services)"
        ))?;
    println!(
        "{}: routine {:04X} in {}{}.",
        s.name,
        s.routine,
        s.at(),
        if s.checked {
            ""
        } else {
            " (not yet checked on a vehicle)"
        }
    );
    if !s.warning.is_empty() {
        println!("{}", s.warning);
    }
    if args.opt("yes").is_none() {
        println!("Nothing sent. Run it with --yes once the vehicle is ready (icarus obd services says what it needs).");
        return Ok(());
    }
    actuator::catch_interrupt();
    // ICA-111: a battery that passes but is low for a write is said, not refused (the run's own check decides)
    if let Some(advice) = icarus_obd::service::battery_advice(&mut elm) {
        println!("Note: {advice}.");
    }
    let status = icarus_obd::service::run(&mut elm, s, wired)?;
    println!(
        "Done{}. Every run is in {}.",
        if status.is_empty() {
            String::new()
        } else {
            format!(": the module answered {status}")
        },
        folders::words("~/.local/state/icarus/actions.log")
    );
    Ok(())
}

/// The actuator tests known for the connected vehicle: its profile by its VIN, or by the bench make this run named
/// (ICA-222: `write_make`). Says the make.
fn vehicle_tests(elm: &mut dyn Link) -> Result<Vec<actuator::TestDef>, String> {
    let all = profiles();
    let (vin, profile, make) = write_make(elm, &all)?;
    println!("Make: {}.", make.words());
    Ok(vehicles::tests_for(profile.as_ref(), vin.as_deref()))
}

fn obd_tests(elm: &mut dyn Link) -> Result<(), String> {
    let tests = vehicle_tests(elm)?;
    if tests.is_empty() {
        println!("No actuator tests are known for this vehicle yet: their IDs are the maker's own. They go in the vehicle's profile as [[test]] entries (docs/DESIGN.md).");
    }
    for t in &tests {
        let conds: Vec<&str> = t.conditions.iter().map(|c| c.describe()).collect();
        println!(
            "{}  ({}, {:?}, up to {} s{})",
            t.name,
            t.at(),
            t.protocol,
            t.max_seconds,
            if t.checked {
                ""
            } else {
                ", IDs not yet checked on a vehicle"
            }
        );
        if !conds.is_empty() {
            println!("    needs: {}", conds.join(", "));
        }
        if !t.warning.is_empty() {
            println!("    {}", t.warning);
        }
    }
    Ok(())
}

fn obd_test(elm: &mut dyn Link, args: &Args) -> Result<(), String> {
    let [name] = args.pos.as_slice() else {
        return Err(
            "usage: icarus obd test \"NAME\" --adapter A [--value PERCENT] [--seconds N] [--yes]"
                .into(),
        );
    };
    let tests = vehicle_tests(elm)?;
    let n = name.to_lowercase();
    let hits: Vec<&actuator::TestDef> = tests
        .iter()
        .filter(|t| t.name.to_lowercase().contains(&n))
        .collect();
    let t = match hits.as_slice() {
        [t] => *t,
        [] => {
            return Err(format!(
                "no test matches {name:?} (icarus obd tests lists them)"
            ))
        }
        _ => {
            return Err(format!(
                "{name:?} matches {} tests; be more exact",
                hits.len()
            ))
        }
    };
    let value: f64 = match (t.control, args.opt("value")) {
        (actuator::Control::Percent, Some(v)) => {
            v.parse().map_err(|_| "--value needs a percentage")?
        }
        (actuator::Control::Percent, None) => {
            return Err("this test needs --value (0-100 %)".into())
        }
        _ => 0.0,
    };
    let secs: u32 = args
        .opt("seconds")
        .map(|v| v.parse().map_err(|_| "--seconds needs a number"))
        .transpose()?
        .unwrap_or(3)
        .clamp(1, t.max_seconds);
    println!(
        "{} on module {} for {secs} s{}",
        t.name,
        t.at(),
        if t.control == actuator::Control::Percent {
            format!(", set to {value} %")
        } else {
            String::new()
        }
    );
    if !t.warning.is_empty() {
        println!("WARNING: {}", t.warning);
    }
    println!("Vehicle parked, in Park or neutral with the parking brake on. Ctrl+C stops the test at once.");
    if args.opt("yes").is_none() {
        print!("Type yes to start: ");
        std::io::stdout().flush().ok();
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|x| x.to_string())?;
        if line.trim() != "yes" {
            return Err("not started".into());
        }
    }
    actuator::catch_interrupt();
    let mut run = actuator::start(elm, t, value)?;
    println!("running...");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs as u64);
    let why = loop {
        if actuator::interrupted() {
            break "stopped with Ctrl+C".to_string();
        }
        if std::time::Instant::now() >= deadline {
            break "done".to_string();
        }
        if let Err(x) = actuator::keep(elm, &mut run) {
            break x;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    actuator::stop(elm, &mut run, &why)?;
    println!("Stopped ({why}); control is back with the module.");
    Ok(())
}

fn vehicle_settings(
    elm: &mut dyn Link,
) -> Result<(Option<String>, Vec<settings::SettingDef>), String> {
    let all = profiles();
    let (vin, profile, make) = write_make(elm, &all)?;
    println!("Make: {}.", make.words());
    let list = vehicles::settings_for(profile.as_ref(), vin.as_deref());
    Ok((vin, list))
}

/// Where a vehicle's setting changes are kept: its own folder's Logs (the simulation's in Icarus's state folder).
fn obd_settings(elm: &mut dyn Link) -> Result<(), String> {
    let (_, list) = vehicle_settings(elm)?;
    if list.is_empty() {
        println!("No module settings are known for this vehicle yet: their IDs are the maker's own. Watch a dealer tool change one (icarus bus), then add what it learned to the vehicle's profile as a [[setting]] entry (docs/DESIGN.md).");
    }
    for s in &list {
        let now = match settings::read(elm, s) {
            Ok((v, _)) => s.show(&v),
            Err(x) => format!("could not read it: {x}"),
        };
        println!(
            "{}  ({}, {}{})",
            s.name,
            s.at(),
            s.protocol.label(),
            if s.checked {
                ""
            } else {
                ", not yet checked on a vehicle"
            }
        );
        println!("    now: {now}   takes: {}", s.takes());
        if !s.note.is_empty() {
            println!("    {}", s.note);
        }
    }
    Ok(())
}

fn obd_setting(args: &Args, undo: bool) -> Result<(), String> {
    let (name, value) = match (undo, args.pos.as_slice()) {
        (false, [n, v]) => (n, Some(v)),
        (true, [n]) => (n, None),
        _ => {
            return Err(if undo {
                "usage: icarus obd setting-undo \"NAME\" --adapter A [--yes]"
            } else {
                "usage: icarus obd setting \"NAME\" VALUE --adapter A [--yes]  (VALUE: one of the names icarus obd settings lists, or for a numeric setting a number with its unit: 45mph, 72F; bare where the unit does not convert)"
            }
            .into())
        }
    };
    // the port opened first, so one that is not there (unplugged, or ttyUSB1 this time) says so; then the port it opened
    // must be a cable (ICA-206: asked of the open port, not of where the path leads now)
    let mut elm = connect(args)?;
    bench_make(&mut *elm, args)?;
    let (spec, _) = adapter_target(args)?;
    cable(&*elm, &spec).map_err(|why| {
        format!("changing a setting writes the module's memory: use a wired adapter (a USB cable); {why}")
    })?;
    let (vin, list) = vehicle_settings(&mut elm)?;
    note_dropped(&mut elm);
    let n = name.to_lowercase();
    let hits: Vec<&settings::SettingDef> = match list.iter().find(|s| s.name.to_lowercase() == n) {
        Some(s) => vec![s],
        None => list
            .iter()
            .filter(|s| s.name.to_lowercase().contains(&n))
            .collect(),
    };
    let s = match hits.as_slice() {
        [s] => *s,
        [] => {
            return Err(format!(
                "no setting matches {name:?} (icarus obd settings lists them)"
            ))
        }
        _ => {
            return Err(format!(
                "{name:?} matches {} settings; be more exact",
                hits.len()
            ))
        }
    };
    let log = settings::log_for(vin.as_deref())?;
    let target = match value {
        // a name, or for a numeric setting a number with its unit ("45mph"; bare only where the unit does not convert),
        // refused outside its range before anything is sent (ICA-186)
        Some(v) => s.parse_value(v)?,
        None => {
            settings::last_change(&log, s)
                .ok_or_else(|| format!("no change of {} in {}", s.name, log.display()))?
                .before
        }
    };
    let (now, _) = settings::read(&mut elm, s)?;
    println!(
        "{} on module {}: {} -> {}",
        s.name,
        s.at(),
        s.show(&now),
        s.show(&target)
    );
    // a setting with a mask is compared on its own bits only
    if s.same(&now, &target) {
        println!("Already so: nothing to write.");
        return Ok(());
    }
    settings::ready(&mut elm, s)?;
    // ICA-111: a battery that passes but is low for a write is said, not refused
    if let Some(advice) = settings::battery_advice(&mut elm) {
        println!("Note: {advice}.");
    }
    if !s.checked {
        println!("WARNING: not yet checked on a vehicle. {}", s.note);
    }
    println!("Ignition on, engine off, parked; a charger on the battery if you have one. The value there now is kept in {} first.", log.display());
    if args.opt("yes").is_none() {
        print!("Type yes to change it: ");
        std::io::stdout().flush().ok();
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|x| x.to_string())?;
        if line.trim() != "yes" {
            return Err("not changed".into());
        }
    }
    // a Ctrl+C between 10 03 and 10 01 only marks the run interrupted, so the change goes on to put the module back
    // (10 01) before the program ends; a second Ctrl+C ends it as always (ICA-186 review)
    actuator::catch_interrupt_once();
    // an undo puts back the exact bytes the log kept, without a numeric setting's range check (ICA-186 review)
    let done = if value.is_some() {
        settings::change(&mut elm, s, &target, &log)
    } else {
        settings::undo(&mut elm, s, &log)
    };
    // made (or already so), but the module did not go back to its default session: the change and the way back said,
    // then the warning, and the run ends in an error
    let done = match done {
        Err(m) if settings::done_but(&m) => {
            println!("{m}");
            if m.starts_with(settings::CHANGED_BUT) {
                println!("The way back: icarus obd setting-undo {:?}", s.name);
            }
            return Err(
                "the module did not go back to its default session (the warning above)".into(),
            );
        }
        other => other?,
    };
    match done {
        None => println!("Already so: nothing written."),
        Some(c) => println!(
            "Changed: {} -> {} (read back from the module). The way back: icarus obd setting-undo {:?}",
            s.show(&c.before),
            s.show(&c.after),
            s.name
        ),
    }
    Ok(())
}

fn obd_charging(elm: &mut dyn Link, args: &Args) -> Result<(), String> {
    let battery = match args.opt("battery") {
        Some(b) => charging::Battery::parse(b).ok_or("--battery is agm or flooded")?,
        None => charging::Battery::Agm,
    };
    if args.opt("crank").is_some() {
        return obd_crank(elm, args, battery);
    }
    let secs: u64 = args
        .opt("seconds")
        .map(|v| v.parse().map_err(|_| "--seconds needs a number"))
        .transpose()?
        .unwrap_or(20);
    eprintln!("measuring for {secs} s...");
    let c = charging::check(elm, secs, battery)?;
    println!(
        "{} ({} samples: {:.2} V average, {:.2} to {:.2} V; engine {})",
        c.verdict,
        c.samples,
        c.avg,
        c.min,
        c.max,
        if c.running { "running" } else { "off" }
    );
    Ok(())
}

/// `icarus obd charging --crank` (ICA-182): the cranking test, judged and kept in the vehicle's folder.
fn obd_crank(elm: &mut dyn Link, args: &Args, battery: charging::Battery) -> Result<(), String> {
    use icarus_obd::crank;
    let mut setup = crank::Setup::new(battery);
    setup.maker_min = args
        .opt("maker-min")
        .map(|v| {
            v.parse::<f64>()
                .ok()
                .filter(|x| (5.0..13.0).contains(x))
                .ok_or("--maker-min takes the battery maker's lowest cranking voltage, such as 9.6")
        })
        .transpose()?;
    if let Some(s) = args.opt("seconds") {
        setup.timeout = s
            .parse::<f64>()
            .ok()
            .filter(|x| (5.0..=120.0).contains(x))
            .ok_or("--seconds takes 5 to 120 seconds to wait for the start")?;
    }
    // the test reads the voltage as fast as the adapter answers: not while a drive is being recorded
    if let Some(p) = icarus_obd::drivelog::recording_now() {
        return Err(format!(
            "a drive is being recorded ({}): stop the recording first, then run the cranking test",
            p.display()
        ));
    }
    let vin = j1979::vin(elm).ok().flatten();
    eprintln!(
        "Cranking test: the engine must be off; checking for {} s...",
        crank::OFF_FOR
    );
    let t0 = Instant::now();
    let c = crank::run(
        elm,
        &setup,
        &mut || t0.elapsed().as_secs_f64(),
        &mut std::thread::sleep,
        &mut |l| eprintln!("{l}"),
    )?;
    println!("{}", c.words);
    println!("({})", c.numbers());
    if c.verdict != crank::Verdict::NoStart {
        match crank::keep(vin.as_deref(), elm.stand_in(), &c) {
            Ok(p) => println!("Kept in {}.", p.display()),
            Err(why) => println!("Not kept: {why}."),
        }
    }
    Ok(())
}

fn obd_selftests(elm: &mut dyn Link) -> Result<(), String> {
    let r = mode06::read(elm).map_err(e)?;
    if r.is_empty() {
        println!("The engine module gave no on-board test results.");
    }
    let mut last = None;
    for t in &r {
        if last != Some(t.mid) {
            println!("\n{}", t.monitor_label());
            last = Some(t.mid);
        }
        println!(
            "  {:<46} {:<4} {}",
            t.test_label(),
            if t.passed() { "pass" } else { "FAIL" },
            report::selftest_values(t)
        );
    }
    println!("\nEach result is the module's own last measurement against its limits: a value near a limit shows a part on its way out before a code sets.");
    Ok(())
}

/// What `obd clear --module` clears: the request and answer IDs, the make it is cleared as (from the VIN, or the bench
/// make this run named: ICA-222), the dialect.
type ClearTarget = (u32, u32, benchmake::WriteMake, uds::Dialect);

/// `--make NAME` (ICA-222) bound to this run's connection: kept only when the VIN reads blank now (`benchmake::bind`);
/// any other VIN refuses it, and the command with it. Nothing without --make.
fn bench_make(link: &mut dyn Link, args: &Args) -> Result<(), String> {
    let Some(m) = args.opt("make") else {
        return Ok(());
    };
    let made = benchmake::bind(link, &profiles(), m)?;
    println!("Make: {}.", made.words());
    Ok(())
}

/// The make the vehicle on `elm` is written as (ICA-222): its VIN's, or where the VIN is blank (or unreadable on a
/// connection that read blank), the bench make kept for this connection (`--make`: `bench_make`); one the VIN disagrees
/// with, or a VIN that names no profile, refuses it. With it, that make's profile. Only the VIN is read.
fn write_make(
    elm: &mut dyn Link,
    profiles: &[vehicles::Profile],
) -> Result<
    (
        Option<String>,
        Option<vehicles::Profile>,
        benchmake::WriteMake,
    ),
    String,
> {
    let vin = j1979::vin(elm).map_err(e);
    let m = benchmake::for_vin(profiles, vin.clone(), elm.bench_make().as_deref())?;
    let profile = m
        .make
        .as_deref()
        .and_then(|id| profiles.iter().find(|p| p.id == id))
        .cloned();
    Ok((vin.ok().flatten(), profile, m))
}

/// The module `obd clear --module ID[/ANSWER]` aims at, on the vehicle whose VIN `elm` gives (its make picked from
/// `profiles`, or the bench make kept for this connection where the VIN is blank: `write_make`): its IDs, the make, and its dialect,
/// learned by reading its codes first. Refused before anything but the VIN read is sent: an airbag module (by ID, and by
/// the name this vehicle's profile gives it), an ID that is not one module's, a bench make the VIN disagrees with, and
/// where the make's profile names no airbag module (or the make is not known) a module of unknown kind (ICA-200,
/// `clear::refused_on`).
fn clear_target(
    elm: &mut dyn Link,
    id: &str,
    profiles: &[vehicles::Profile],
) -> Result<ClearTarget, String> {
    let (t, r) = id.split_once('/').map_or((id, None), |(a, b)| (a, Some(b)));
    let hex = |s: &str| {
        u32::from_str_radix(s.trim_start_matches("0x"), 16)
            .map_err(|_| format!("{s} is not a module ID in hex"))
    };
    let tx = hex(t)?;
    if let Some(why) = clear::refused(tx, tx.saturating_add(8), "") {
        return Err(why);
    }
    let rx = r.map(hex).transpose()?.unwrap_or(tx.saturating_add(8));
    let (_, _, make) = write_make(elm, profiles)?;
    if let Some(why) = clear::refused_on(profiles, make.make.as_deref(), tx, rx, "") {
        return Err(if make.make.is_none() {
            format!("{why}; {}", make.words())
        } else {
            why
        });
    }
    let read = uds::module_dtcs(elm, tx, rx)
        .map_err(e)?
        .map_err(|why| format!("{tx:03X} did not give its codes ({why})"))?;
    match read.none_failed() {
        Some(clean) => println!("{tx:03X}: {clean}"),
        None => println!(
            "{tx:03X} has {} code(s): {}{}",
            read.codes.len(),
            read.codes
                .iter()
                .map(|c| c.code.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            read.others().map(|m| format!(" ({m})")).unwrap_or_default()
        ),
    }
    Ok((tx, rx, make, read.dialect))
}

fn obd_clear(elm: &mut dyn Link, args: &Args) -> Result<(), String> {
    // one module (its dialect is learned by reading its codes first) or every OBD-II module
    let ps = profiles();
    let target = match args.opt("module") {
        None => None,
        Some(id) => Some(clear_target(elm, id, &ps)?),
    };
    // the make it is cleared as, in the confirmation (and, when this run named it, in the action log)
    let (_, _, make) = write_make(elm, &ps)?;
    println!("Make: {}.", make.words());
    println!("{}", clear::WARNING);
    if args.opt("yes").is_none() {
        print!("Type yes to save a report and clear: ");
        std::io::stdout().flush().ok();
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|x| x.to_string())?;
        if line.trim() != "yes" {
            return Err("not cleared".into());
        }
    }
    let d = report::collect(elm, &ps, target.is_some()).map_err(e)?;
    let saved = report::save(&d, None)
        .map_err(|x| format!("not cleared: the report could not be saved ({x})"))?;
    println!("Report saved first: {}", saved.display());
    match target {
        None => println!("Cleared: {}", clear::clear_obd(elm)?.join(", ")),
        Some((tx, rx, make, d)) => {
            // the make asked again right before the clear (ICA-222 review): the VIN may read otherwise than at the prompt
            let make = clear_recheck(elm, &ps, tx, rx, &make).inspect_err(|why| {
                icarus_obd::audit::log(&format!("clear {tx:03X} refused: {why}"))
            })?;
            if make.chosen {
                icarus_obd::audit::log(&format!("clear {tx:03X}: {}", make.words()));
            }
            clear::clear_module(elm, tx, rx, d, &ps, make.make.as_deref())?;
            println!("Cleared module {tx:03X}.");
        }
    }
    Ok(())
}

/// The make a one-module clear follows, asked again right before it is sent (ICA-222 review): the VIN read now and the
/// bench make kept on this connection (`write_make`) must give the make that was confirmed (`confirmed`), and the
/// module must still pass the caution with it (`clear::refused_on`). Only the VIN is read.
fn clear_recheck(
    elm: &mut dyn Link,
    profiles: &[vehicles::Profile],
    tx: u32,
    rx: u32,
    confirmed: &benchmake::WriteMake,
) -> Result<benchmake::WriteMake, String> {
    let (_, _, now) = write_make(elm, profiles)?;
    if now.make != confirmed.make || now.chosen != confirmed.chosen {
        return Err(format!(
            "not cleared: the make changed since the confirmation ({}; now {})",
            confirmed.words(),
            now.words()
        ));
    }
    if let Some(why) = clear::refused_on(profiles, now.make.as_deref(), tx, rx, "") {
        return Err(why);
    }
    Ok(now)
}

/// `icarus obd health` (ICA-214): one answer to "how does everything look?": codes, monitors, misfires and fuel trims,
/// each beside this vehicle's own earlier checks (kept in its folder), drift said in words. Reads only.
fn obd_health(elm: &mut dyn Link) -> Result<(), String> {
    let all = profiles();
    let vin = j1979::vin(elm).map_err(e)?;
    let profile = vin
        .as_deref()
        .and_then(|v| vehicles::for_vin(&all, v))
        .cloned();
    println!(
        "Reading every module's codes, then sampling the fuel trims for a few seconds: keep the engine running (warm, at \
         idle or a steady cruise)."
    );
    // the module data's misfire counts, where the vehicle's set has them: only their requests (its own gates and pacing)
    let us = icarus_core::moddata::units::us_customary();
    let values =
        icarus_obd::vehicledata::read_values(elm, &all, &icarus_obd::health::misfire_value, us)
            .ok();
    let c = icarus_obd::health::check(elm, profile.as_ref(), values.as_ref(), &mut |s| {
        eprintln!("{s}")
    })
    .map_err(e)?;
    print!("{}", icarus_obd::health::keep(c).text());
    Ok(())
}

/// `icarus obd egr` (ICA-96): the EGR system read and judged: commanded against actual, the temperature, Mode 06's EGR
/// results and each EGR code explained. Reads only.
fn obd_egr(elm: &mut dyn Link) -> Result<(), String> {
    let c = icarus_obd::egr::check(elm).map_err(e)?;
    print!("{}", c.text());
    println!(
        "\n{} thing(s) to look at. The limits here are rules of thumb: the engine computer's own monitor decides pass or fail. \
         On an engine stand: icarus obd egr --stand.",
        c.problems()
    );
    Ok(())
}

/// `icarus obd ssm` (ICA-284): a Subaru's own values, once beside OBD-II's, or recorded to a CSV with `--csv`.
fn obd_ssm(elm: &mut dyn Link, args: &Args) -> Result<(), String> {
    use icarus_obd::ssm;
    let secs = args
        .opt("secs")
        .map(|v| match v.parse::<f64>() {
            Ok(s) if s > 0.0 => Ok(s),
            _ => Err("--secs needs a number of seconds"),
        })
        .transpose()?;
    let c = ssm::computer(elm, &profiles())?;
    println!(
        "Engine computer: ROM ID {}, over {}, {} of the {} values Icarus knows.",
        c.rom_id,
        if c.kline { "the K-line" } else { "CAN" },
        c.values.len(),
        ssm::VALUES.len()
    );
    if c.values.is_empty() {
        return Ok(());
    }
    let Some(path) = args.opt("csv") else {
        for v in &c.values {
            match ssm::read(elm, &c, v) {
                Ok(n) => {
                    let beside = v
                        .standard(elm)
                        .map(|s| format!("   (OBD-II: {})", v.text(s)))
                        .unwrap_or_default();
                    println!("  {:<46} {}{beside}", v.name, v.text(n));
                }
                Err(why) => println!("  {:<46} not read: {why}", v.name),
            }
        }
        return Ok(());
    };
    // a recording of a real vehicle holds the recording lock, as `obd live --csv` does
    let _recording = if elm.stand_in().is_none() {
        Some(icarus_obd::reclock::take().map_err(|e| {
            format!("{e} (a drive is being recorded: icarus record, or the window's Record drive): not recording here")
        })?)
    } else {
        None
    };
    let mut f = std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?;
    let names: Vec<String> = c
        .values
        .iter()
        .map(|v| format!("\"{}\"", v.column()))
        .collect();
    writeln!(
        f,
        "{}\ntime_s,{}",
        icarus_obd::drivelog::adapter_line(&Link::adapter(&*elm)),
        names.join(",")
    )
    .map_err(|e| e.to_string())?;
    println!("Recording to {path}; Ctrl+C stops it.");
    let start = Instant::now();
    let mut rows = 0u64;
    while !actuator::interrupted() && secs.is_none_or(|s| start.elapsed().as_secs_f64() < s) {
        let at = start.elapsed().as_secs_f64();
        let got: Vec<Result<f64, String>> =
            c.values.iter().map(|v| ssm::read(elm, &c, v)).collect();
        if let Some(Err(why)) = got.first().filter(|_| got.iter().all(Result::is_err)) {
            return Err(format!(
                "stopped after {rows} rows, nothing is answered any more: {why}"
            ));
        }
        let cells: Vec<String> = got
            .iter()
            .map(|r| r.as_ref().map(|v| format!("{v:.2}")).unwrap_or_default())
            .collect();
        writeln!(f, "{at:.2},{}", cells.join(",")).map_err(|e| e.to_string())?;
        rows += 1;
    }
    println!("{rows} rows recorded.");
    Ok(())
}

fn obd_report(elm: &mut dyn Link, args: &Args) -> Result<(), String> {
    let mut battery = battery_first(elm, args, true)?;
    let scan = args.opt("scan").is_some();
    let d = report::collect_watched(elm, &profiles(), scan, &mut battery).map_err(e)?;
    if let Some(why) = &d.stopped {
        eprintln!("{why}; the report holds what was read until then");
    }
    // a guest's report (ICA-172) is shown; it is saved only where --out says
    if icarus_obd::guest::on() && args.opt("out").is_none() {
        print!("{}", report::markdown(&d));
        eprintln!(
            "Report shown, not saved ({}); --out FILE saves it where you say.",
            icarus_obd::guest::SAID
        );
        return Ok(());
    }
    let p = report::save(&d, args.opt("out").map(std::path::PathBuf::from))
        .map_err(|x| x.to_string())?;
    println!("Report saved: {}", p.display());
    Ok(())
}

fn cmd_dtc(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["vehicle", "make"])?;
    if args.pos.is_empty() {
        return Err(
            "usage: icarus dtc CODE... [--vehicle \"2017 Toyota Tacoma 3.5L V6\"] [--make toyota]"
                .into(),
        );
    }
    let all = profiles();
    let vehicle = args.opt("vehicle").map(garage::Described::parse);
    let profile = match args.opt("make") {
        Some(m) => Some(vehicles::find(&all, m)?),
        None => vehicle
            .as_ref()
            .and_then(|v| vehicles::find(&all, &v.make).ok()),
    };
    for code in &args.pos {
        let fit = vehicles::VehicleFit::with(None, vehicle.as_ref());
        let i = dtc::explain_for(code, profile, &fit).map_err(|x| x.to_string())?;
        println!("{}", dtc::anatomy(&i));
        print_code(code, "", profile, vehicle.as_ref(), &fit, "");
        if let Some(url) = vehicle.as_ref().and_then(lookup::parts_catalog) {
            println!("    parts catalog: {url}");
        }
        println!();
    }
    Ok(())
}

fn cmd_bus(a: &[String]) -> Result<(), String> {
    bus_watch(a, &serial_port, icarus_obd::fence::current(), &profiles()).map(|_| ())
}

/// A serial port, raw (an SLCAN adapter's).
fn serial_port(path: &str, baud: u32) -> std::io::Result<Box<dyn icarus_obd::port::Port>> {
    Ok(Box::new(icarus_obd::port::open_serial(path, baud)?))
}

/// What opens a serial port (`serial_port`, or a recorded session in the tests).
type OpenSerial<'a> = dyn Fn(&str, u32) -> std::io::Result<Box<dyn icarus_obd::port::Port>> + 'a;

/// The SLCAN adapter `--adapter slcan:...` names: (serial port, baud, CAN bit rate).
fn slcan_target(args: &Args) -> Option<(String, u32, u32)> {
    match adapter_target(args) {
        Ok((
            _,
            Target::Slcan {
                path,
                baud,
                bitrate,
            },
        )) => Some((path, baud, bitrate)),
        _ => None,
    }
}

/// Frames from an SLCAN adapter opened listen-only on `port`, handed to `step` until it says stop; the channel is closed
/// afterwards.
fn watch_slcan(
    port: Box<dyn icarus_obd::port::Port>,
    bitrate: u32,
    start: Instant,
    mut step: impl FnMut(Option<bus::Frame>) -> bool,
) -> Result<String, String> {
    let mut s = slcan::Slcan::listen(port, bitrate).map_err(e)?;
    let watched = loop {
        match s.read(Duration::from_millis(100), start.elapsed().as_secs_f64()) {
            Err(x) => break Err(x.to_string()),
            Ok(f) => {
                if !step(f) {
                    break Ok("stopped".to_string());
                }
            }
        }
    };
    let closed = s.close().map_err(e);
    let ended = watched?;
    closed?;
    Ok(ended)
}

/// `icarus bus watch`: an SLCAN adapter's serial port is opened with `serial` (the tests give a recorded session), and
/// nothing to or from a key module of `fence` (`fence::current`; the tests give their own) is learned or written down.
/// Answers are paired with requests by the answer IDs `profiles` give.
fn bus_watch(
    a: &[String],
    serial: &OpenSerial<'_>,
    fence: icarus_obd::fence::Fence,
    profiles: &[vehicles::Profile],
) -> Result<bus::Analyzer, String> {
    if a.first().map(String::as_str) != Some("watch") {
        return Err(
            "usage: icarus bus watch (--adapter A [--protocol N] | --can can0 | --adapter slcan:/dev/ttyACM0) [--seconds N] [--raw] [--diagnostic] [--j1939] [--ack] [--dbc FILE] [--save FILE.log|FILE.asc]"
                .into(),
        );
    }
    // --raw is a switch of its own: taken out before the options are read (parse_args refused it as unknown, so it never worked)
    let raw = a.iter().any(|x| x == "--raw");
    // --diagnostic: only IDs 700-7FF (another tool's requests and the modules' answers), when the whole bus is more than an
    // ELM/STN adapter's serial link carries
    let diagnostic = a.iter().any(|x| x == "--diagnostic");
    // --j1939: the 29-bit frames read as J1939 (heavy-duty vehicles, ICA-94); an adapter on protocol A does it by itself
    let j1939 = a.iter().any(|x| x == "--j1939");
    // --ack: the adapter acknowledges the frames it sees (ICA-198), for a bench ECM on its own bus in a bench session
    // (--bench LABEL) only; anywhere else the watch is refused
    let ack = a.iter().any(|x| x == "--ack");
    let rest: Vec<String> = a[1..]
        .iter()
        .filter(|x| !matches!(x.as_str(), "--raw" | "--diagnostic" | "--j1939" | "--ack"))
        .cloned()
        .collect();
    let args = parse_args(
        &rest,
        &["adapter", "can", "seconds", "protocol", "dbc", "save"],
    )?;
    if ack && !icarus_obd::bench::on() {
        return Err(
            "--ack (a watch that acknowledges frames) is for a bench session only (--bench LABEL): watches stay silent"
                .into(),
        );
    }
    if ack && (can_interface(&args).is_some() || slcan_target(&args).is_some()) {
        return Err(
            "--ack goes with an ELM327 or STN adapter on a bench ECM, not a CAN interface or SLCAN"
                .into(),
        );
    }
    // --save: the frames written as candump's log (.log) or Vector's ASC (.asc) when the watch ends (ICA-247)
    let save = args
        .opt("save")
        .map(|p| {
            icarus_obd::canlog::Format::from_path(p)
                .map(|f| (p.to_string(), f))
                .ok_or("--save needs a file name ending in .log (candump) or .asc (Vector)")
        })
        .transpose()?;
    // the file is made now, so a name that cannot be written is said before the watch, not after it
    let mut save_file = save
        .as_ref()
        .map(|(p, _)| std::fs::File::create(p).map_err(|x| format!("{p}: {x}")))
        .transpose()?;
    let began_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let mut saved_frames: Vec<icarus_obd::canlog::Record> = Vec::new();
    // frames past the most a file holds: counted, not kept
    let mut unsaved = 0u64;
    // a CAN database (ICA-6): what each ID's bytes mean, shown after the table
    let dbc = args
        .opt("dbc")
        .map(|p| {
            std::fs::read_to_string(p)
                .map(|t| icarus_core::dbc::parse(&t))
                .map_err(|x| format!("{p}: {x}"))
        })
        .transpose()?;
    if let Some(d) = &dbc {
        for s in &d.skipped {
            eprintln!("note: the DBC: {s}");
        }
    }
    let secs: f64 = args
        .opt("seconds")
        .map(|v| v.parse().map_err(|_| "--seconds needs a number"))
        .transpose()?
        .unwrap_or(10.0);
    // Ctrl+C, a closed terminal (SIGHUP) and SIGTERM all end the watch the same way, so an adapter whose serial speed was
    // raised for it is put back (ICA-213)
    actuator::catch_interrupt();
    actuator::catch_terminate();
    actuator::catch_hangup();
    let mut an = bus::Analyzer::watching(fence).answering(profiles);
    if j1939 {
        an.j1939 = Some(Default::default());
    }
    let start = std::time::Instant::now();
    let mut printed = 0u64;
    let mut step = |an: &mut bus::Analyzer, f: Option<bus::Frame>| {
        if actuator::interrupted() {
            // nothing printed: a closed terminal makes printing fail, and the watch must end, not panic
            return false;
        }
        if let Some(f) = f {
            if raw {
                println!(
                    "{:8.3}  {:>8X}  {}",
                    f.at,
                    f.id,
                    f.data
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            if save.is_some() {
                if saved_frames.len() < icarus_obd::canlog::MAX_RECORDS {
                    saved_frames.push((&f).into());
                } else {
                    unsaved += 1;
                }
            }
            an.add(&f);
        }
        let new = (an.logged - printed).min(an.log.len() as u64) as usize;
        for l in an.log.iter().skip(an.log.len() - new) {
            println!("{l}");
        }
        printed = an.logged;
        start.elapsed().as_secs_f64() < secs && !actuator::interrupted()
    };
    if raw {
        println!("# began: {}", icarus_obd::report::now());
        println!("# private: a vehicle can send its VIN on the bus by itself, so this file stays out of repositories");
    }
    eprintln!("watching for {secs} s (Ctrl+C stops); nothing is sent onto the bus...");
    // the watch's result is kept until the frames are saved: a watch that fails (an unplugged adapter) saves what it got
    let ended: Result<String, String> = (|| {
        Ok(if let Some(ifn) = can_interface(&args) {
            let sock = socketcan::open(&ifn).map_err(|x| x.to_string())?;
            loop {
                let f = sock
                    .read(
                        std::time::Duration::from_millis(100),
                        start.elapsed().as_secs_f64(),
                    )
                    .map_err(|x| x.to_string())?;
                if !step(&mut an, f) {
                    break "stopped".to_string();
                }
            }
        } else if let Some((path, baud, bitrate)) = slcan_target(&args) {
            // listen-only (L), never O: the adapter acknowledges nothing and sends nothing
            let port = serial(&path, baud).map_err(|x| format!("{path}: {x}"))?;
            if raw {
                println!(
                    "{}",
                    icarus_obd::drivelog::adapter_line(&format!("SLCAN {path} at {bitrate} bit/s"))
                );
            }
            watch_slcan(port, bitrate, start, |f| step(&mut an, f))?
        } else {
            // listen only: the adapter is set up without the protocol search's request (it sent one 0100 before, 2026-11-22)
            let mut elm = listen_elm(&args)?;
            if ack {
                elm.acknowledge_on_bench().map_err(e)?;
            }
            let proto = elm.protocol;
            if proto == icarus_obd::elm::Protocol::J1939 && an.j1939.is_none() {
                an.j1939 = Some(Default::default());
            }
            if raw {
                // the adapter first, so a firmware change shows in the log; bus::parse_line skips this line
                println!(
                    "{}",
                    icarus_obd::drivelog::adapter_line(&icarus_obd::link::Link::adapter(&elm))
                );
            }
            elm.monitor_ids(diagnostic.then_some((0x700, 0x700)), |line| {
                let f = bus::parse_line(line, proto, start.elapsed().as_secs_f64());
                step(&mut an, f)
            })
            .map_err(e)?
        })
    })();
    if let (Some((path, format)), Some(file)) = (&save, save_file.as_mut()) {
        // the adapter's name where it has none of a CAN interface's kind
        let iface = can_interface(&args).unwrap_or_else(|| "adapter".into());
        let text = icarus_obd::canlog::write(*format, &saved_frames, &iface, began_unix);
        use std::io::Write;
        file.write_all(text.as_bytes())
            .map_err(|x| format!("{path}: {x}"))?;
        eprintln!("saved {} frames to {path}", saved_frames.len());
        if unsaved > 0 {
            eprintln!(
                "{unsaved} more frame(s) were not saved: a file holds {} at most",
                icarus_obd::canlog::MAX_RECORDS
            );
        }
    }
    // a watch that broke off still gives its table, and then says so
    let (ended, broke) = match ended {
        Ok(e) => (e, None),
        Err(e) => (format!("ended early: {e}"), Some(e)),
    };
    let now = start.elapsed().as_secs_f64();
    println!(
        "\n{} frames{}, {} IDs ({ended}). Bytes that changed in the last second are marked *; IDs whose last frame was CAN FD are marked FD:",
        an.frames,
        if an.fd_frames > 0 {
            format!(" ({} CAN FD)", an.fd_frames)
        } else {
            String::new()
        },
        an.ids.len()
    );
    for ((id, ext), s) in &an.ids {
        let bytes: Vec<String> = s
            .data
            .iter()
            .enumerate()
            .map(|(i, b)| {
                format!(
                    "{b:02X}{}",
                    if now - s.changed_at.get(i).copied().unwrap_or(0.0) < 1.0 && s.count > 1 {
                        "*"
                    } else {
                        " "
                    }
                )
            })
            .collect();
        let shown = if *ext {
            format!("{id:08X}")
        } else {
            format!("{id:03X}")
        };
        println!(
            "  {shown:>8}{}  {:7.1} Hz  {:>7}  {}{}",
            if s.fd { " FD" } else { "   " },
            s.hz(now),
            s.count,
            bytes.join(" "),
            s.burst(now)
                .map(|(a, b)| format!("  (only from {a:.1} s to {b:.1} s)"))
                .unwrap_or_default()
        );
    }
    if let Some(d) = &dbc {
        println!("\nWhat the DBC names in the last frame of each ID:");
        let mut named = 0;
        for ((id, ext), s) in &an.ids {
            let Some(line) = d.line(*id, *ext, &s.data) else {
                continue;
            };
            named += 1;
            let idt = if *ext {
                format!("{id:08X}")
            } else {
                format!("{id:03X}")
            };
            println!("  {idt:>8}  {line}");
        }
        if named == 0 {
            println!("  (none of the IDs seen is in it)");
        }
    }
    // what still waits for its module's answer when the watch ends is noted as unanswered, not learned (ICA-221), and
    // said here as the watch's own notes were
    let noted = an.notes.len();
    an.finish();
    for n in &an.notes[noted..] {
        println!("not learned: {n}");
    }
    if !an.settings.is_empty() {
        println!("\nSettings another tool changed (add them to the vehicle's profile, then find out what each one is):\n");
        for s in &an.settings {
            println!("{}", settings::to_toml(s));
        }
    }
    if !an.learned.is_empty() {
        println!("\nTests seen run by another tool (add them to the vehicle's file, {}, after checking what each drives):\n", folders::words("~/.config/icarus/vehicles/MAKE.toml"));
        for t in &an.learned {
            println!("{}", bus::to_toml(t));
        }
    }
    if !an.services.is_empty() {
        println!("\nService routines seen started by another tool (add them to the vehicle's file after checking what each does):\n");
        for s in &an.services {
            println!("{}", icarus_obd::service::to_toml(s));
        }
    }
    if let Some(d) = &an.j1939 {
        println!("\nJ1939 (heavy-duty vehicles): what each sender reported (values in the last message):");
        let summary = d.summary();
        if summary.is_empty() {
            println!("  nothing of J1939's common groups or faults was seen");
        }
        for l in summary {
            println!("  {l}");
        }
    }
    match broke {
        Some(e) => Err(e),
        None => Ok(an),
    }
}

/// `icarus learn`: nothing to or from a key module of `fence` (`fence::current`) is learned or written down.
fn cmd_learn(a: &[String], fence: icarus_obd::fence::Fence) -> Result<(), String> {
    // nothing is learned from a guest's vehicle (ICA-172): said before the adapter is opened
    icarus_obd::guest::writes("a learning session")?;
    // each line typed while watching is a mark; "stop" ends the session (as do Ctrl+C and --seconds)
    let (ltx, lrx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if ltx.send(line).is_err() {
                return;
            }
        }
    });
    learn_session(a, fence, &profiles(), &serial_port, &garage::logs_dir, lrx)
}

/// What `icarus learn` does, with what it opens handed in: the profiles, an SLCAN adapter's serial port (`serial`), the
/// folder a session is saved in (`logs`, by the VIN) and the lines typed (`marks`); the tests give their own. A watch
/// that ends because the adapter was lost still saves the session (saying so), then returns the error.
fn learn_session(
    a: &[String],
    fence: icarus_obd::fence::Fence,
    all: &[vehicles::Profile],
    serial: &OpenSerial<'_>,
    logs: &dyn Fn(Option<&str>) -> Result<std::path::PathBuf, String>,
    lrx: std::sync::mpsc::Receiver<String>,
) -> Result<(), String> {
    let args = parse_args(
        &a.iter()
            .filter(|x| *x != "--ask-sarina")
            .cloned()
            .collect::<Vec<_>>(),
        &["adapter", "can", "seconds"],
    )?;
    let ask = a.iter().any(|x| x == "--ask-sarina");
    if ask && icarus_obd::learning::sarina().is_none() {
        return Err("--ask-sarina: Sarina is not installed".into());
    }
    let secs: Option<f64> = args
        .opt("seconds")
        .map(|v| v.parse().map_err(|_| "--seconds needs a number"))
        .transpose()?;
    // as for bus watch: every way of ending it lets a raised serial speed be put back (ICA-213)
    actuator::catch_interrupt();
    actuator::catch_terminate();
    actuator::catch_hangup();
    let mut an = bus::Analyzer::watching(fence).answering(all);
    let start = std::time::Instant::now();
    let mut printed = 0u64;
    let mut step = |an: &mut bus::Analyzer, f: Option<bus::Frame>| {
        if actuator::interrupted() {
            return false;
        }
        if let Some(f) = f {
            an.add(&f);
        }
        let mut go =
            !actuator::interrupted() && secs.is_none_or(|s| start.elapsed().as_secs_f64() < s);
        while let Ok(l) = lrx.try_recv() {
            if l.trim().eq_ignore_ascii_case("stop") {
                go = false;
            } else {
                an.mark(&l, start.elapsed().as_secs_f64());
            }
        }
        let new = (an.logged - printed).min(an.log.len() as u64) as usize;
        for l in an.log.iter().skip(an.log.len() - new) {
            println!("{l}");
        }
        printed = an.logged;
        go
    };
    // how the watch ended: Err when the adapter was lost partway (the session is saved all the same)
    let mut watched: Result<(), String> = Ok(());
    let can_if = can_interface(&args);
    let slcan_t = slcan_target(&args);
    let (vin, source, vehicle) = if let Some(ifn) = &can_if {
        (
            None,
            format!("the CAN interface {ifn}"),
            "a vehicle Icarus did not ask (CAN interface)".to_string(),
        )
    } else if let Some((path, ..)) = &slcan_t {
        (
            None,
            format!("the SLCAN adapter {path}"),
            "a vehicle Icarus did not ask (SLCAN adapter)".to_string(),
        )
    } else {
        let mut elm = connect_elm(&args)?;
        let vin = j1979::vin(&mut elm).map_err(e)?;
        note_dropped(&mut elm);
        let vehicle = match vin.as_deref() {
            Some(v) if v == sim::VIN => "the simulated vehicle".to_string(),
            Some(v) if icarus_obd::replay::vin_is_masked(v) => "a replayed capture".to_string(),
            Some(v) => garage::get(v)
                .map(|d| d.name())
                .or_else(|| vehicles::for_vin(all, v).map(|p| p.name.clone()))
                .unwrap_or_else(|| "a vehicle".into()),
            None => "a vehicle that gave no VIN".into(),
        };
        eprintln!("Learning on {vehicle}. Icarus only listens: nothing is sent onto the bus.");
        eprintln!("Before each change in the other tool, type what you are about to do and press Enter (\"seat belt chime off\"); \"stop\" or Ctrl+C ends.");
        let proto = elm.protocol;
        match elm.monitor(|line| {
            let f = bus::parse_line(line, proto, start.elapsed().as_secs_f64());
            step(&mut an, f)
        }) {
            Ok(ended) => eprintln!("({ended})"),
            Err(x) => watched = Err(e(x)),
        }
        (
            vin,
            format!(
                "the adapter {}",
                args.opt("adapter")
                    .map(str::to_string)
                    .or_else(|| std::env::var("ICARUS_ADAPTER").ok())
                    .unwrap_or_default()
            ),
            vehicle,
        )
    };
    if let Some(ifn) = &can_if {
        eprintln!("Learning on the CAN interface {ifn}. Icarus only listens. Type what you are about to do and press Enter before each change; \"stop\" or Ctrl+C ends.");
        let sock = socketcan::open(ifn).map_err(|x| x.to_string())?;
        loop {
            match sock.read(
                std::time::Duration::from_millis(100),
                start.elapsed().as_secs_f64(),
            ) {
                Err(x) => {
                    watched = Err(x.to_string());
                    break;
                }
                Ok(f) => {
                    if !step(&mut an, f) {
                        break;
                    }
                }
            }
        }
    }
    if let Some((path, baud, bitrate)) = &slcan_t {
        eprintln!("Learning on the SLCAN adapter {path}, opened listen-only. Type what you are about to do and press Enter before each change; \"stop\" or Ctrl+C ends.");
        let port = serial(path, *baud).map_err(|x| format!("{path}: {x}"))?;
        if let Err(x) = watch_slcan(port, *bitrate, start, |f| step(&mut an, f)) {
            watched = Err(x);
        }
    }
    if let Err(why) = &watched {
        eprintln!("The adapter was lost ({why}); saving what was seen until then.");
        an.lost(why);
    }
    an.finish();
    let modules = vin
        .as_deref()
        .and_then(|v| Some(vehicles::for_vin(all, v)?.for_vehicle(Some(v))))
        .map(|p| vehicles::candidates(&p))
        .unwrap_or_default();
    let text = icarus_obd::learning::session_text(&an, &source, &vehicle, &modules);
    let dir = logs(vin.as_deref())?;
    let saved = icarus_obd::learning::save(&dir, &text)?;
    // each entry printed names the session it was learned in (ICA-177)
    icarus_obd::learning::name_session(&saved, &mut an.learned, &mut an.settings, &mut an.services);
    print!("{}", learn_summary(&an, &saved));
    watched?;
    if ask {
        eprintln!("\nAsking Sarina about the session (she only reads)...");
        match icarus_obd::learning::ask_sarina(&saved) {
            Ok(answer) => println!("\nSarina:\n{answer}"),
            Err(x) => eprintln!("{x}"),
        }
    }
    Ok(())
}

/// What `icarus learn` prints when the watch ends: the counts and where the session was saved, each setting, output test
/// and service routine learned (a routine by its module, ID, parameters and name, then its `[[service]]` entry: ICA-220),
/// and what was seen but not learned.
fn learn_summary(an: &bus::Analyzer, saved: &std::path::Path) -> String {
    use std::fmt::Write;
    let mut t = String::new();
    let _ = writeln!(
        t,
        "\n{} frames. Learned: {} setting(s), {} test(s), {} routine(s); {} thing(s) seen but not learned. Saved: {}",
        an.frames,
        an.settings.len(),
        an.learned.len(),
        an.services.len(),
        an.notes.len(),
        saved.display()
    );
    for s in &an.settings {
        let _ = writeln!(t, "\n{}", settings::to_toml(s));
    }
    for x in &an.learned {
        let _ = writeln!(t, "\n{}", bus::to_toml(x));
    }
    for s in &an.services {
        let params = if s.params.is_empty() {
            "no parameters".to_string()
        } else {
            format!(
                "parameters {}",
                s.params
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        };
        let _ = writeln!(
            t,
            "\nroutine {:04X} on module {} (answers {:03X}), {params}: \"{}\"\n{}",
            s.routine,
            s.at(),
            s.rx(),
            s.name,
            icarus_obd::service::to_toml(s)
        );
    }
    for n in &an.notes {
        let _ = writeln!(t, "not learned: {n}");
    }
    // where they came from (ICA-177): kept apart from MAKE.toml, which an older Icarus must still read
    let source = an
        .settings
        .iter()
        .map(|s| &s.source)
        .chain(an.learned.iter().map(|t| &t.source))
        .chain(an.services.iter().map(|s| &s.source))
        .find(|s| !s.is_empty());
    if let Some(source) = source {
        let _ = writeln!(
            t,
            "\nTheir source: {source}. The Learning page keeps it beside the entry, in ~/.config/icarus/vehicles/MAKE.more \
             (a [[source]] with of, name and source); never in MAKE.toml, which an older Icarus must still read."
        );
    }
    if !an.settings.is_empty() || !an.learned.is_empty() {
        let _ = writeln!(t, "\nRename them (and the values \"was\" and \"set\") as you like, then add them to ~/.config/icarus/vehicles/MAKE.toml, or use the Learning page, which does both.");
    }
    if !an.services.is_empty() {
        let _ = writeln!(t, "\nA learned routine runs only once it is in the vehicle's file: the Learning page names it and adds it (unchecked, engine off, parked, 30 s at most, over a cable), or add its entry to ~/.config/icarus/vehicles/MAKE.toml by hand once you know what it does.");
    }
    folders::words(&t)
}

fn cmd_recalls(a: &[String]) -> Result<(), String> {
    let v = garage::Described::parse(&a.join(" "));
    let (Some(year), false, false) = (v.year, v.make.is_empty(), v.model.is_empty()) else {
        return Err("usage: icarus recalls \"2017 Toyota Tacoma\"   (year make model; sends only those to NHTSA)".into());
    };
    let list = nhtsa::recalls(&v.make, &v.model, year)?;
    println!(
        "{} recall(s) on record for the {year} {} {}:",
        list.len(),
        v.make,
        v.model
    );
    for r in &list {
        println!("\n{} ({}) {}", r.campaign, r.date, r.component);
        println!("  {}", r.summary);
        if !r.remedy.is_empty() {
            println!("  Remedy: {}", r.remedy);
        }
    }
    println!(
        "\nWhether one vehicle is affected and still open: its VIN at {}",
        nhtsa::VIN_RECALL_CHECK
    );
    Ok(())
}

const LOGS_USAGE: &str = "usage: icarus logs compare A B [C...] [--min-rows N]   (each a recording's path, or its file name in \
~/Documents/Icarus/logs or a vehicle's Logs folder; the first is the one the others are measured against)
       icarus logs compare --by-fuel [A B...] [--vin VIN] [--min-rows N]   (pooled by estimated blend)
       icarus logs compare --by-calibration [A B...] [--vin VIN] [--min-rows N]   (pooled by the calibration each ran)
       icarus logs wot FILE [--vin VIN] [--pedal 90] [--throttle 70] [--margin 0.03]   (full-throttle stretches: commanded and measured lambda)
       icarus logs derived FILE [--vin VIN]   (manifold vacuum, AFR as lambda x 14.7, total trims, the gear in use)
       icarus logs histogram FILE IMAGE.bin DEF.xdf|.a2l TABLE [--x COLUMN] [--y COLUMN] [--value COLUMN] [--min-hits N] [--clamp]   (a recording on a table's own axes)
       icarus logs experiment NAME [A B] [--min-seconds S] [--vin VIN]
       icarus logs observed [A B... | --vin VIN] [--by-fuel] [--min-count N] [--csv DIR]   (observed maps: what the tune did, as logged)
       icarus logs speedo FILE  (how far the speed the vehicle reports is off, over a whole drive recorded with GPS)
       icarus logs limits FILE   (what limited the vehicle: the speed limiter, the rev limit, the throttle held back)
       icarus logs mlg FILE [--out OUT.mlg] [--with-gps]   (the recording as a MegaLogViewer log)
       icarus logs events FILE [--all]   (each change of a lock, a door, the gear, 4WD...: its time and the other values then)";

/// `icarus replay --def DEF --stock IMG --edited IMG --log FILE --map TABLE` (ICA-150).
fn cmd_replay(a: &[String]) -> Result<(), String> {
    let args = parse_args(
        a,
        &["def", "stock", "edited", "log", "map", "x", "y", "limiter"],
    )?;
    if !args.pos.is_empty() {
        return Err(tuning::REPLAY_USAGE.into());
    }
    tuning::cmd_replay(&args)
}

/// `icarus logs compare`: recorded drives side by side at matching conditions (ICA-210).
fn cmd_logs(a: &[String]) -> Result<(), String> {
    use icarus_obd::drivelog::{self, compare};
    let args = parse_args(
        a,
        &[
            "min-rows",
            "min-seconds",
            "vin",
            "throttle",
            "pedal",
            "margin",
            "x",
            "y",
            "value",
            "min-hits",
            "min-count",
            "csv",
            "out",
        ],
    )?;
    let Some((what, files)) = args.pos.split_first() else {
        return Err(LOGS_USAGE.into());
    };
    if what == "experiment" {
        return fuel::cmd_experiment(&args);
    }
    if what == "observed" {
        let min_count = args
            .opt("min-count")
            .map(|v| {
                v.parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("--min-count needs a whole number of readings, 1 or more")
            })
            .transpose()?
            .unwrap_or(drivelog::observed::MIN_COUNT);
        let warm = if icarus_core::moddata::units::us_customary() {
            icarus_obd::units::both("°C", compare::WARM_C, 0)
        } else {
            format!("{:.0} °C", compare::WARM_C)
        };
        return fuel::observed(
            files,
            args.opt("vin"),
            args.opt("by-fuel").is_some(),
            min_count,
            args.opt("csv").map(std::path::Path::new),
            &warm,
        );
    }
    if what == "wot" {
        return tuning::cmd_wot(&args);
    }
    if what == "derived" {
        return tuning::cmd_derived(&args);
    }
    if what == "mlg" {
        return tuning::cmd_mlg(&args);
    }
    if what == "histogram" {
        return tuning::cmd_histogram(&args);
    }
    // one recording read as columns: how far the vehicle's reported speed is off over the whole drive (ICA-116), what
    // limited the vehicle (ICA-115)
    // each change of a lock, a door, the gear... with its time and the other values then (ICA-179)
    if what == "events" {
        let [file] = files else {
            return Err(LOGS_USAGE.into());
        };
        let path = fuel::resolve(file, &drivelog::folders())?;
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let most = match args.opt("all") {
            Some(_) => usize::MAX,
            None => drivelog::events::MOST_LISTED,
        };
        let said = drivelog::events::lines(&drivelog::events::find(&text), most);
        if said.is_empty() {
            println!(
                "No state-like values in this recording ({}).",
                drivelog::events::rule()
            );
        }
        for l in said {
            println!("{l}");
        }
        return Ok(());
    }
    if what == "speedo" || what == "limits" {
        let [file] = files else {
            return Err(LOGS_USAGE.into());
        };
        let path = fuel::resolve(file, &drivelog::folders())?;
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let s = drivelog::series(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if what == "speedo" {
            println!("{}", drivelog::speedo::words(&drivelog::speedo::fit(&s)?));
            return Ok(());
        }
        let found = drivelog::limits::find(&s);
        if let Err(why) = &found {
            return Err(format!(
                "what limited the vehicle cannot be told from this recording: {why}"
            ));
        }
        for l in drivelog::limits::lines(&found) {
            println!("{l}");
        }
        return Ok(());
    }
    let by_fuel = args.opt("by-fuel").is_some();
    let by_calibration = args.opt("by-calibration").is_some();
    if by_fuel && by_calibration {
        return Err("--by-fuel or --by-calibration, one at a time".into());
    }
    if what != "compare" || (files.len() < 2 && !by_fuel && !by_calibration) {
        return Err(LOGS_USAGE.into());
    }
    let min_rows = args
        .opt("min-rows")
        .map(|v| {
            v.parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("--min-rows needs a whole number of rows, 1 or more")
        })
        .transpose()?
        .unwrap_or(compare::MIN_ROWS);
    let warm = if icarus_core::moddata::units::us_customary() {
        icarus_obd::units::both("°C", compare::WARM_C, 0)
    } else {
        format!("{:.0} °C", compare::WARM_C)
    };
    if by_fuel {
        return fuel::compare_by_fuel(files, args.opt("vin"), min_rows, &warm);
    }
    if by_calibration {
        return tuning::compare_by_calibration(files, args.opt("vin"), min_rows, &warm);
    }
    let dirs = drivelog::folders();
    let paths: Vec<std::path::PathBuf> = files
        .iter()
        .map(|f| fuel::resolve(f, &dirs))
        .collect::<Result<_, String>>()?;
    let refs: Vec<&std::path::Path> = paths.iter().map(|p| p.as_path()).collect();
    let c = compare::compare_files(&refs, min_rows)?;
    print!("{}", compare::words(&c, &warm));
    Ok(())
}

fn cmd_tires(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["gear", "speed", "installed"])?;
    let [stock, new] = args.pos.as_slice() else {
        return Err("usage: icarus tires STOCK NEW [--gear STOCK_RATIO] [--installed NEW_RATIO] [--speed 65]   (sizes like 265/70R16 or 33x12.50R15)".into());
    };
    let (stock, new) = (
        icarus_core::tires::Tire::parse(stock)?,
        icarus_core::tires::Tire::parse(new)?,
    );
    let gear = args
        .opt("gear")
        .map(|g| {
            g.parse::<f64>()
                .map_err(|_| "--gear needs a ratio like 3.909")
        })
        .transpose()?;
    let installed = args
        .opt("installed")
        .map(|g| {
            g.parse::<f64>()
                .map_err(|_| "--installed needs a ratio like 4.88")
        })
        .transpose()?;
    if installed.is_some() && gear.is_none() {
        return Err("--installed needs the stock ratio too (--gear)".into());
    }
    let speed: f64 = args
        .opt("speed")
        .map(|v| v.parse().map_err(|_| "--speed needs a number"))
        .transpose()?
        .unwrap_or(65.0);
    let c = icarus_core::tires::change(stock, new, speed, gear, installed);
    for line in icarus_core::tires::explain(&c, speed, gear, installed) {
        println!("{line}");
    }
    Ok(())
}

fn cmd_garage(a: &[String]) -> Result<(), String> {
    match a {
        [] => {
            let all = garage::load();
            let locked = lock::read_only();
            let sessions = icarus_obd::sessionread::switched_on();
            if all.is_empty() && locked.is_empty() {
                println!("No vehicles named yet: icarus garage VIN \"2017 Toyota Tacoma 3.5L V6\"");
            }
            for (vin, name) in &all {
                let mut tag = if locked.contains(vin) {
                    "  (Read-Only)".to_string()
                } else {
                    String::new()
                };
                if sessions.contains(vin) {
                    tag += "  (session reads on)";
                }
                println!("{vin}  {name}{tag}");
            }
            for vin in locked.iter().filter(|v| !all.contains_key(*v)) {
                println!("{vin}  (Read-Only, not named)");
            }
            Ok(())
        }
        [what, v, rest @ ..] if what == "tires" => {
            let i = vin::decode(v)?;
            if rest == ["off"] {
                garage::set_tires(&i.vin, None)?;
                println!("{}: tire setting forgotten.", i.vin);
                return Ok(());
            }
            let args = parse_args(rest, &["at", "gear", "installed", "measured"])?;
            let [stock, installed] = args.pos.as_slice() else {
                return Err("usage: icarus garage tires VIN STOCK INSTALLED [--at wheels|transmission] [--gear STOCK_RATIO --installed NEW_RATIO] [--measured FACTOR], or VIN off".into());
            };
            let ratio = |k: &str| {
                args.opt(k)
                    .map(|v| {
                        v.parse::<f64>()
                            .map_err(|_| format!("--{k} needs a ratio like 3.91"))
                    })
                    .transpose()
            };
            let t = garage::TireSetting {
                stock: stock.clone(),
                installed: installed.clone(),
                at_transmission: match args.opt("at") {
                    None | Some("wheels") => false,
                    Some("transmission") => true,
                    Some(o) => return Err(format!("--at wheels or transmission, not {o}")),
                },
                stock_ratio: ratio("gear")?,
                installed_ratio: ratio("installed")?,
                measured: ratio("measured")?,
            };
            let f = t.factor()?;
            garage::set_tires(&i.vin, Some(t))?;
            // a factor measured before stays when the same tires are saved again
            let f = garage::tires(&i.vin).map_or(Ok(f), |t| t.factor())?;
            println!(
                "{}: saved. Its speed reading times {f:.3} is the real speed (icarus obd live shows it corrected).",
                i.vin
            );
            Ok(())
        }
        [what, v] if what == "history" => {
            let i = vin::decode(v)?;
            let h = icarus_obd::history::load(&i.vin);
            if h.is_empty() {
                println!(
                    "No codes in {}'s history yet (each reading of its codes is kept).",
                    i.vin
                );
            }
            for s in &h {
                println!("{}", icarus_obd::history::describe(s));
            }
            Ok(())
        }
        [what, rest @ ..] if what == "export" => garage_move::cmd_export(rest),
        [what, rest @ ..] if what == "import" => garage_move::cmd_import(rest),
        [what, rest @ ..] if what == "service" => maintenance::cmd_service(rest),
        [what, rest @ ..] if what == "gears" => tuning::cmd_gears(rest),
        [what, rest @ ..] if what == "pedal" => tuning::cmd_pedal(rest),
        [what, rest @ ..] if what == "calibrations" => tuning::cmd_calibrations(rest),
        [what, v, on] if what == "session-reads" && (on == "on" || on == "off") => {
            let i = vin::decode(v)?;
            icarus_obd::sessionread::set(&i.vin, on == "on")?;
            println!(
                "{}",
                if on == "on" {
                    format!(
                        "{}: session reads on. icarus obd data reads the requests that need the extended session (10 03) \
                         inside it, and puts each module back in its default session after. Never on a Read-Only \
                         vehicle or in a guest session.",
                        i.vin
                    )
                } else {
                    format!(
                        "{}: session reads off (no diagnostic session is opened for module data).",
                        i.vin
                    )
                }
            );
            Ok(())
        }
        [what, v, on] if what == "read-only" && (on == "on" || on == "off") => {
            let i = vin::decode(v)?;
            lock::set(&i.vin, on == "on")?;
            println!(
                "{}",
                if on == "on" {
                    format!("{}: Read-Only on. Icarus reads it and clears, tests and changes nothing on it.", i.vin)
                } else {
                    format!(
                        "{}: Read-Only off (each write still has its own checks).",
                        i.vin
                    )
                }
            );
            Ok(())
        }
        [v, name @ ..] => {
            let i = vin::decode(v)?;
            garage::set(&i.vin, &name.join(" "))?;
            println!(
                "{}",
                if name.is_empty() {
                    format!("{} forgotten.", i.vin)
                } else {
                    format!("{} is now \"{}\".", i.vin, name.join(" "))
                }
            );
            Ok(())
        }
    }
}

fn obd_pids(elm: &mut dyn Link) -> Result<(), String> {
    for (from, module, pids) in j1979::supported(elm).map_err(e)? {
        println!("{module} ({from}):");
        for p in pids {
            match j1979::pid(p) {
                Some(d) => println!("  {p:02X}  {} [{}]\n      {}", d.name, d.unit, d.about),
                None if p == 0x01 => println!("  01  Monitor status\n      The check-engine light, the code count and which emissions self-tests have run (icarus obd info)."),
                None if p == 0x03 => println!("  03  Fuel system status\n      Open loop (tables alone) or closed loop (corrected by the oxygen sensor) (icarus obd info)."),
                None if p == 0x1C => println!("  1C  OBD standard\n      Which OBD rules the vehicle was built to meet: OBD-II, EOBD, JOBD... (icarus obd info)."),
                None if p == 0x41 => println!("  41  Monitor status this drive cycle\n      Which emissions self-tests are enabled and have finished on this drive (icarus obd info)."),
                None if p % 0x20 != 0 => println!("  {p:02X}  (a value Icarus cannot read yet)"),
                None => {}
            }
        }
    }
    Ok(())
}

/// `icarus obd live PID... --raw` (ICA-268): each value asked once, and the bytes of each answer as they came, also of a
/// value Icarus has no formula for. Service 01 only.
fn obd_live_raw(elm: &mut dyn Link, pids: &[u8]) -> Result<(), String> {
    if elm.obd_on_uds() {
        return Err("--raw asks service 01, and this vehicle answers OBD over UDS instead".into());
    }
    for &p in pids {
        let name = j1979::pid(p).map_or("a value Icarus cannot read yet", |d| d.name);
        println!("01 {p:02X}  {name}");
        let answers = j1979::raw(elm, p).map_err(|x| x.to_string())?;
        if answers.is_empty() {
            println!("   no answer");
        }
        for a in answers {
            let bytes: Vec<String> = a.data.iter().map(|b| format!("{b:02X}")).collect();
            let what = match (a.refusal(), a.data.len()) {
                (Some(_), _) => "refused".to_string(),
                (None, n) => format!("{} data bytes", n.saturating_sub(2)),
            };
            println!("   {} {}: {} ({what})", a.from, a.module(), bytes.join(" "));
        }
    }
    Ok(())
}

fn obd_live(elm: &mut dyn Link, args: &Args) -> Result<(), String> {
    let mut pids: Vec<u8> = args
        .pos
        .iter()
        .map(|p| {
            u8::from_str_radix(p.trim_start_matches("0x"), 16)
                .map_err(|_| format!("{p} is not a PID in hex"))
        })
        .collect::<Result<_, _>>()?;
    if pids.is_empty() {
        pids = vec![0x0C, 0x05, 0x04, 0x06, 0x07, 0x0E, 0x44];
    }
    if args.opt("raw").is_some() {
        return obd_live_raw(elm, &pids);
    }
    for p in &pids {
        if j1979::pid(*p).is_none() {
            return Err(format!(
                "Icarus does not know PID {p:02X} yet (icarus obd pids lists what it knows; --raw shows its bytes)"
            ));
        }
    }
    let every = Duration::from_millis(
        args.opt("every")
            .map(|v| v.parse::<u64>().map_err(|_| "--every needs milliseconds"))
            .transpose()?
            .unwrap_or(500),
    );
    let count = args
        .opt("count")
        .map(|v| v.parse::<u64>().map_err(|_| "--count needs a number"))
        .transpose()?;
    // the vehicle's saved tires (icarus garage tires): its speed, corrected, in a column of its own
    let factor = if pids.contains(&0x0D) {
        j1979::vin(elm)
            .ok()
            .flatten()
            .and_then(|v| garage::tires(&v))
            .and_then(|t| t.factor().ok())
    } else {
        None
    };
    // a CSV of a real vehicle is a recording: it holds the recording lock while it is written (ICA-233's third review),
    // so the window keeps its own adapter off the vehicle meanwhile; another recording holding it refuses this one
    let _recording = if args.opt("csv").is_some() && elm.stand_in().is_none() {
        Some(icarus_obd::reclock::take().map_err(|e| {
            format!("{e} (a drive is being recorded: icarus record, or the window's Record drive): not recording here")
        })?)
    } else {
        None
    };
    let mut csv = args
        .opt("csv")
        .map(|p| std::fs::File::create(p).map_err(|e| format!("{p}: {e}")))
        .transpose()?;
    let names: Vec<String> = pids
        .iter()
        .map(|p| {
            let d = j1979::pid(*p).unwrap();
            format!("{} [{}]", d.name, d.unit)
        })
        .collect();
    let mut names = names;
    // the other values the same answers hold (ICA-300), after the ones asked for
    let mut other_cols: Vec<(u8, &str)> = Vec::new();
    for p in &pids {
        for (name, unit) in icarus_obd::j1979_parts::columns(*p) {
            names.push(format!("{name} [{unit}]"));
            other_cols.push((*p, name));
        }
    }
    if let Some(f) = factor {
        names.push(format!(
            "Vehicle speed, corrected for the tires (x{f:.3}) [km/h]"
        ));
    }
    // --derived (ICA-119): what the values asked for give, in columns of their own; the gear only with the vehicle's
    // ratios entered (icarus garage gears), and why not is said once
    let mut own: Vec<icarus_obd::channels::Ready> = Vec::new();
    let (derived_cols, drivetrain) = if args.opt("derived").is_some() {
        let d = if pids.contains(&0x0C) && pids.contains(&0x0D) {
            match j1979::vin(elm)
                .ok()
                .flatten()
                .map(|v| icarus_obd::derived::drivetrain(&v))
            {
                Some(Ok(d)) => Some(d),
                Some(Err(e)) => {
                    eprintln!("note: no gear column: {e}");
                    None
                }
                None => None,
            }
        } else {
            None
        };
        let cols = icarus_obd::derived::available(&pids, d.is_some());
        // values of my own (ICA-293), each with all its inputs asked for; the others say what they lack
        for ch in icarus_obd::channels::mine()? {
            let missing: Vec<String> = (ch.inputs.iter())
                .filter(|i| !matches!(i, icarus_obd::channels::Input::Pid(p) if pids.contains(p)))
                .map(|i| i.words())
                .collect();
            if missing.is_empty() {
                own.push(ch);
            } else {
                eprintln!(
                    "note: {}",
                    icarus_obd::channels::not_worked_out(&ch.channel.name, &missing)
                );
            }
        }
        if cols.is_empty() && own.is_empty() {
            eprintln!(
                "note: --derived adds nothing to these values (it needs 33 and 0B, 44, 24 or 34, 06 and 07, or 0C and 0D)"
            );
        }
        // what an AFR here is, and what the gear by ratio is and cannot tell, each said once
        let afrs = icarus_obd::derived::AFR_COMMANDED..icarus_obd::derived::AFR_COMMANDED + 3;
        if cols.iter().any(|k| afrs.contains(k)) {
            eprintln!("note: {}.", icarus_obd::derived::AFR_NOTE);
        }
        if let Some(d) = &d {
            eprintln!(
                "note: the gear is by ratio, named once engine speed against road speed has held within {:.0} % of one \
                 gear's ratio for {} readings in a row (a locked converter); a higher gear slipping steadily by the step \
                 between two ratios reads as the lower one.",
                d.tolerance() * 100.0,
                icarus_obd::derived::GEAR_HOLD_ROWS
            );
            if let Some(c) = d.caution() {
                eprintln!("note: {c}.");
            }
        }
        (cols, d)
    } else {
        (vec![], None)
    };
    names.extend(
        derived_cols
            .iter()
            .map(|k| icarus_obd::derived::NAMES[*k].to_string()),
    );
    names.extend(own.iter().map(|c| c.channel.column()));
    // --gps SOURCE: position and speed from a receiver in columns of their own (only in this file, never sent)
    let gps = args
        .opt("gps")
        .map(icarus_obd::gps::Follower::start)
        .transpose()?;
    if let Some(g) = &gps {
        // ICA-242: a listening source says whether it waits or is connected, and from where
        eprintln!("GPS: {}", g.said_now());
        names.extend(icarus_obd::gps::COLUMNS.iter().map(|c| c.to_string()));
    }
    if let Some(f) = csv.as_mut() {
        writeln!(
            f,
            "{}",
            icarus_obd::drivelog::adapter_line(&icarus_obd::link::Link::adapter(&*elm))
        )
        .map_err(|e| e.to_string())?;
    }
    println!("time_s, {}", names.join(", "));
    if let Some(f) = csv.as_mut() {
        writeln!(
            f,
            "time_s,{}",
            names
                .iter()
                .map(|n| format!("\"{n}\""))
                .collect::<Vec<_>>()
                .join(",")
        )
        .map_err(|e| e.to_string())?;
    }
    let mut battery = battery_first(elm, args, true)?;
    let start = Instant::now();
    let mut n = 0u64;
    // the gear by ratio takes the readings before this one too (ICA-119)
    let mut gear_hold = icarus_obd::derived::GearHold::default();
    // ICA-86: after the first minute, a value never answered or copying another is no longer asked (its column stays,
    // empty), so the rest are read more often; --all asks every value the whole time
    let mut pruner = (args.opt("all").is_none()).then(|| icarus_obd::prune::Pruner::new(&pids));
    let mut asked = pids.clone();
    loop {
        // Ctrl+C, where it is caught (a session recording is being kept: `take_record`): the view ends here, and what
        // was asked is written
        if actuator::interrupted() {
            eprintln!("stopped (Ctrl+C)");
            return Ok(());
        }
        if let Some(why) = battery.stops(elm) {
            return Err(why);
        }
        let t0 = Instant::now();
        // up to six values a request on CAN; the engine's answer when it gives one, else the first module's
        // a vehicle on OBD over UDS (ICA-188) is read as 22 F4xx, by the same formulas
        let mut others = Vec::new();
        let all = if elm.obd_on_uds() {
            icarus_obd::j1979_2::read_many_with(elm, &asked, &mut others)
        } else {
            j1979::read_many_with(elm, &asked, &mut others)
        }
        .map_err(|x| x.to_string())?;
        let value = |p: u8| {
            all.iter()
                .find(|(q, _)| *q == p)
                .and_then(|(_, r)| r.iter().find(|x| x.from == "7E8").or(r.first()))
                .map(|x| x.value)
        };
        let mut row: Vec<String> = pids
            .iter()
            .map(|p| value(*p).map(|v| format!("{v:.2}")).unwrap_or_default())
            .collect();
        let other = |p: u8| icarus_obd::j1979_parts::preferred(&others, p);
        row.extend(other_cols.iter().map(|(p, name)| {
            (other(*p).iter().find(|v| v.name == *name))
                .map(|v| format!("{:.2}", v.value))
                .unwrap_or_default()
        }));
        if let Some(f) = factor {
            row.push(
                value(0x0D)
                    .map(|v| format!("{:.2}", v * f))
                    .unwrap_or_default(),
            );
        }
        if !derived_cols.is_empty() {
            let gear = drivetrain.as_ref().and_then(|d| {
                gear_hold.row(
                    value(0x0C)
                        .zip(value(0x0D))
                        .and_then(|(rpm, kmh)| d.candidate(rpm, kmh)),
                )
            });
            let d = icarus_obd::derived::values(&value, gear);
            row.extend(
                derived_cols
                    .iter()
                    .map(|k| d[*k].map(|v| format!("{v:.2}")).unwrap_or_default()),
            );
        }
        row.extend(own.iter().map(|c| {
            let read = |i: &icarus_obd::channels::Input| match i {
                icarus_obd::channels::Input::Pid(p) => value(*p),
                icarus_obd::channels::Input::Named(_) => None,
            };
            (c.value(&read).ok().flatten())
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default()
        }));
        if let Some(g) = &gps {
            row.extend(g.cells().iter().enumerate().map(|(i, c)| {
                c.map(|v| icarus_obd::gps::cell_text(i, v))
                    .unwrap_or_default()
            }));
        }
        let secs = start.elapsed().as_secs_f64();
        if let Some(p) = pruner.as_mut() {
            let seen = |q: &u8| value(*q).or_else(|| other(*q).first().map(|v| v.value));
            p.see(secs, &pids.iter().map(seen).collect::<Vec<_>>());
            if let Some(dropped) = p.decide(secs) {
                for w in icarus_obd::prune::words(&dropped) {
                    eprintln!("note: {w} (--all keeps asking)");
                }
                asked.retain(|q| !dropped.iter().any(|(d, _)| d == q));
                pruner = None;
            }
        }
        let t = format!("{secs:.2}");
        println!("{t}, {}", row.join(", "));
        // a module left out of a value's answer is said as it happens (once), not only when the watch ends
        note_dropped(elm);
        if let Some(f) = csv.as_mut() {
            writeln!(f, "{t},{}", row.join(",")).map_err(|e| e.to_string())?;
        }
        n += 1;
        if count.is_some_and(|c| n >= c) {
            return Ok(());
        }
        if let Some(rest) = every.checked_sub(t0.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}

/// `icarus devices`: the recognized tuners and interfaces plugged in now (read from /sys), the paired Bluetooth OBD
/// adapters and maker-locked ones (`bluetoothctl devices Paired`), and which adapters are maker-locked; nothing is sent
/// to any device.
fn cmd_devices() -> Result<(), String> {
    #[cfg(windows)]
    {
        let ports = icarus_obd::winports::list().map_err(|e| format!("Windows' port list: {e}"))?;
        print!("{}", icarus_obd::winports::listing(&ports));
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        print!(
            "{}",
            icarus_obd::devices::listing_in(
                &icarus_obd::systree::ThisSystem,
                std::path::Path::new("/sys/bus/usb/devices")
            )
        );
        Ok(())
    }
}

/// `icarus doctor [--adapter A]` (ICA-216): every setup check (`icarus_obd::doctor`), read from this computer through its
/// system tree; with `--adapter` (only when given: never `ICARUS_ADAPTER`'s default), the adapter's own identity too. It
/// changes nothing; it ends with an error when something is to be fixed. `--adapter A --reset-protocol` (ICA-236) does
/// one thing instead: the adapter's stored protocol set back to automatic (`protocol_reset`).
fn cmd_doctor(a: &[String]) -> Result<(), String> {
    let tree = icarus_obd::systree::ThisSystem;
    if a.iter().any(|x| x == "--reset-protocol") {
        let c = protocol_reset(
            a,
            &tree,
            &icarus_obd::roles::Roles::load(),
            &icarus_obd::elm::reset_stored_protocol,
        )?;
        print!("{}", c.text());
        return match c.verdict {
            icarus_obd::doctor::Verdict::Ok => Ok(()),
            _ => Err("the adapter's stored protocol was not set back (above)".into()),
        };
    }
    let report = doctor_report(a, &tree, &icarus_obd::elm::identify_target)?;
    print!("{}", report.text());
    match report.count(icarus_obd::doctor::Verdict::Fail) {
        0 => Ok(()),
        n => Err(format!("{n} check(s) to fix (above)")),
    }
}

/// `icarus doctor`'s report on `tree`, the adapter (when `--adapter` names one) asked through `identify`.
fn doctor_report(
    a: &[String],
    tree: &dyn icarus_obd::systree::SystemTree,
    identify: &dyn Fn(&Target) -> Result<icarus_obd::elm::AdapterInfo, String>,
) -> Result<icarus_obd::doctor::Report, String> {
    use icarus_obd::doctor;
    let args = parse_args(a, &["adapter"])?;
    if !args.pos.is_empty() {
        return Err("usage: icarus doctor [--adapter A]".into());
    }
    let mut report = doctor::run(tree);
    if let Some(spec) = args.opt("adapter") {
        let target = Target::parse(spec)?;
        report.push(doctor::adapter_check(
            tree,
            spec,
            &target,
            icarus_obd::reclock::path().as_deref(),
            identify,
        ));
    }
    Ok(report)
}

/// `icarus cables [VEHICLE]` (ICA-131): which cable each job needs, as a grid of the adapters Icarus knows
/// (`devices::ADAPTERS`) against the vehicle's needs (`cables::needs_for`): the vehicle described ("2018 Toyota Tacoma",
/// its make found among `profiles`) or a VIN named in the garage; with none, any OBD-II vehicle's. Advice only: it opens
/// no adapter and sends nothing.
fn cables_text(a: &[String], profiles: &[icarus_obd::vehicles::Profile]) -> Result<String, String> {
    use icarus_obd::{cables, devices, garage, vehicles};
    let args = parse_args(a, &[])?;
    let asked = args.pos.join(" ");
    let asked = asked.trim();
    let (make, fit) = if asked.is_empty() {
        (None, vehicles::VehicleFit::with(None, None))
    } else if asked.len() == 17 && asked.chars().all(|c| c.is_ascii_alphanumeric()) {
        let named = garage::get(asked).ok_or(format!(
            "{} is not in the garage: describe the vehicle instead (icarus cables 2018 Toyota Tacoma)",
            icarus_obd::vin::masked(asked)
        ))?;
        (
            vehicles::for_vin(profiles, asked).map(|p| p.id.clone()),
            vehicles::VehicleFit::with(Some(asked), Some(&named)),
        )
    } else {
        let d = garage::Described::parse(asked);
        (
            vehicles::find(profiles, &d.make).ok().map(|p| p.id.clone()),
            vehicles::VehicleFit::with(None, Some(&d)),
        )
    };
    let needs = cables::needs_for(make.as_deref(), &fit);
    let mut out = String::new();
    if !asked.is_empty() && needs.models.is_empty() {
        out.push_str(&format!(
            "No built-in needs for {asked:?}: what any OBD-II vehicle needs instead.\n\n"
        ));
    }
    out.push_str(&cables::text(&devices::ADAPTERS, needs));
    Ok(out)
}

/// `icarus doctor --adapter A --reset-protocol` (ICA-236): the adapter's stored protocol set back to automatic
/// (`doctor::protocol_reset_check`, `ATSP00` through `reset`), on the adapter named (never `ICARUS_ADAPTER`'s default),
/// with `roles` the devices set to listen only.
fn protocol_reset(
    a: &[String],
    tree: &dyn icarus_obd::systree::SystemTree,
    roles: &icarus_obd::roles::Roles,
    reset: &dyn Fn(&Target) -> Result<icarus_obd::elm::ProtocolReset, String>,
) -> Result<icarus_obd::doctor::Check, String> {
    let args = parse_args(a, &["adapter"])?;
    let usage = "usage: icarus doctor --adapter A --reset-protocol";
    if !args.pos.is_empty() {
        return Err(usage.into());
    }
    let spec = args.opt("adapter").ok_or(format!(
        "{usage} (the adapter is named: the default adapter is never set back by itself)"
    ))?;
    let target = Target::parse(spec)?;
    Ok(icarus_obd::doctor::protocol_reset_check(
        tree,
        spec,
        &target,
        icarus_obd::reclock::path().as_deref(),
        roles,
        reset,
    ))
}

#[cfg(test)]
mod tests {
    /// ICA-173 and ICA-174: `icarus obd info` names the OBD standard, says each monitor's state this drive cycle beside
    /// its state since the clear, gives the in-use counters and says whether the counters since a clear were reset
    /// recently (a clear, the battery or another engine computer: never a clear as a fact), miles first.
    #[test]
    fn obd_info_says_the_standard_this_cycles_monitors_the_counters_and_a_recent_clear() {
        use icarus_obd::sim::SimCar;
        let lines = |car: SimCar| {
            let mut elm = super::Elm::connect(Box::new(car)).unwrap();
            super::monitor_info(&mut elm).unwrap().join("\n")
        };
        let t = lines(SimCar::new().since_clear(20, 2, 25));
        for want in [
            "engine (ECM/PCM) (7E8):",
            "  check-engine light ON, 1 confirmed code(s)",
            "  catalyst                     complete; this drive cycle: not complete yet",
            "  evaporative system           not yet run since codes were cleared; this drive cycle: not complete yet",
            "  oxygen sensor                complete; this drive cycle: complete",
            "OBD standard: OBD-II as defined by CARB (California)",
            "Codes recently cleared? counters recently reset: codes cleared, the battery disconnected, or the engine \
             computer replaced. 12 mi (20 km), 2 warm-ups and 25 min of engine running since (recent by distance",
            "  the counters cannot say which of the three it was: a reason to ask, not proof a fault was hidden",
            "How often the monitors have run, engine (ECM/PCM) (7E8):",
            "  ignition cycles: 1,482; drives that met the conditions for monitoring: 1,105",
            "  EGR / VVT: ran to a result 842 times; driving conditions counted 1,105 times (ratio 0.76)",
            "  evaporative system: ran to a result 96 times; driving conditions counted 310 times (ratio 0.31)",
        ] {
            assert!(t.contains(want), "missing {want:?} in\n{t}");
        }
        let t = lines(SimCar::new().since_clear(4000, 180, 5200));
        assert!(
            t.contains("Codes recently cleared? no sign of a recent clear: 2485 mi (4000 km), 180 warm-ups"),
            "{t}"
        );
        // the simulated vehicle as it is gives no counters since a clear: said, not guessed
        let t = lines(SimCar::new());
        assert!(t.contains("Codes recently cleared? cannot tell:"), "{t}");
    }

    /// ICA-216: `icarus doctor` on a made-up computer: every check said, the adapter's only with --adapter, nothing
    /// else on the line taken.
    #[test]
    fn doctor_reports_on_the_computer_it_is_given() {
        use icarus_obd::systree::MadeUp;
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let tree = MadeUp::new();
        let id = |_: &super::Target| -> Result<icarus_obd::elm::AdapterInfo, String> {
            Ok(icarus_obd::elm::AdapterInfo {
                id: "ELM327 v1.5".into(),
                speed: Some(115_200),
                ..Default::default()
            })
        };
        let r = super::doctor_report(&[], &tree, &id).unwrap();
        assert!(r.get("adapters").is_some() && r.get("adapter").is_none());
        assert!(
            r.text().contains("[check] Files: HOME is not set"),
            "{}",
            r.text()
        );
        let r = super::doctor_report(&s(&["--adapter", "sim"]), &tree, &id).unwrap();
        let c = r.get("adapter").unwrap();
        assert!(
            c.lines
                .contains(&"serial speed: answered at 115200 baud".to_string()),
            "{c:?}"
        );
        assert!(super::doctor_report(&s(&["extra"]), &tree, &id).is_err());
        assert!(tree.writes().is_empty());
    }

    /// ICA-131: `icarus cables 2018 Toyota Tacoma` gives the Tacoma's grid (the MX+ not capable of a flash over Bluetooth),
    /// a vehicle with no built-in needs says so and gets any OBD-II vehicle's, and no vehicle gives those too.
    #[test]
    fn cables_gives_the_grid_for_a_vehicle() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let profiles = icarus_obd::vehicles::builtin();
        let t = super::cables_text(&s(&["2018", "Toyota", "Tacoma", "3.5L"]), &profiles).unwrap();
        assert!(
            t.starts_with("What each job needs on 2016-2023 Toyota Tacoma"),
            "{t}"
        );
        assert!(
            t.contains(
                "ECU flash            not capable: Bluetooth: not wired, and a dropped link mid-write can brick the \
                 module"
            ),
            "{t}"
        );
        let t = super::cables_text(&s(&["2018", "Toyota", "Corolla"]), &profiles).unwrap();
        assert!(
            t.starts_with("No built-in needs for \"2018 Toyota Corolla\"")
                && t.contains("What each job needs on any OBD-II vehicle"),
            "{t}"
        );
        let t = super::cables_text(&[], &profiles).unwrap();
        assert!(
            t.starts_with("What each job needs on any OBD-II vehicle"),
            "{t}"
        );
        assert!(super::cables_text(&s(&["--adapter", "sim"]), &profiles).is_err());
    }

    /// ICA-236: `icarus doctor --adapter A --reset-protocol` sets the named adapter's stored protocol back (the simulated
    /// one here, said to be a stand-in), needs the adapter named, and refuses a J2534 cable with the reason, nothing sent.
    #[test]
    fn doctor_sets_the_named_adapters_stored_protocol_back() {
        use icarus_obd::systree::MadeUp;
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let tree = MadeUp::new();
        let roles = icarus_obd::roles::Roles::default();
        let reset = icarus_obd::elm::reset_stored_protocol;
        let c = super::protocol_reset(
            &s(&["--adapter", "sim", "--reset-protocol"]),
            &tree,
            &roles,
            &reset,
        )
        .unwrap();
        assert_eq!(c.verdict, icarus_obd::doctor::Verdict::Ok, "{c:?}");
        let text = c.text();
        assert!(
            text.contains("answered: OK")
                && text.contains("not a vehicle write")
                && text.contains("a stand-in"),
            "{text}"
        );
        let e =
            super::protocol_reset(&s(&["--reset-protocol"]), &tree, &roles, &reset).unwrap_err();
        assert!(e.contains("--adapter A"), "{e}");
        let c = super::protocol_reset(
            &s(&["--adapter", "openport", "--reset-protocol"]),
            &tree,
            &roles,
            &|_| panic!("nothing is sent to a J2534 cable"),
        )
        .unwrap();
        assert!(c.found.contains("not an ELM327 or STN adapter"), "{c:?}");
        assert!(tree.writes().is_empty());
    }

    /// ICA-178: `icarus obd scan` (its own path, `scan_lines`) on the simulated vehicle, made-up VINs throughout. Every
    /// stored VIN is printed masked as each module is found; the VIN check at the end flags by majority, one vote a
    /// physical module (Toyota's 700 is the engine computer at 7E0, `same_as`). A used engine computer not yet given this
    /// vehicle's VIN is flagged at 7E0 and 700, and not the modules keeping the vehicle's own; a used cluster among
    /// modules keeping the vehicle's VIN is flagged, with --make too; two that disagree accuse nobody; a scan whose 09 02
    /// gives nothing goes on with --make; an adapter lost partway prints what was found, the check over it and "scan
    /// stopped", and returns the error.
    #[test]
    fn obd_scan_flags_a_module_from_another_vehicle() {
        use icarus_obd::sim::{SimCar, VIN};
        const DONOR: &str = "5TFICARUSSIM04321";
        let run = |car: SimCar, args: &[&str]| {
            let mut elm = super::Elm::connect(Box::new(car)).unwrap();
            let a: Vec<String> = args.iter().map(|x| x.to_string()).collect();
            let args = super::parse_args(&a, &["make"]).unwrap();
            let mut lines = Vec::new();
            let r = super::scan_lines(&mut elm, &args, &mut |l| lines.push(l));
            let text = lines.join("\n");
            assert!(
                !text.contains(DONOR),
                "another vehicle's VIN in full:\n{text}"
            );
            (text, r)
        };
        let scan = |car: SimCar, args: &[&str]| {
            let (t, r) = run(car, args);
            r.unwrap();
            t
        };
        let block = |text: &str, at: &str| -> String {
            text.split("\n\n")
                .find(|b| b.starts_with(&format!("{at}  ")))
                .unwrap_or_else(|| panic!("{at} in\n{text}"))
                .to_string()
        };
        let flags = |text: &str| -> Vec<String> {
            text.lines()
                .filter(|l| l.contains("possibly from another vehicle"))
                .map(|l| l.split(": possibly").next().unwrap_or("").to_string())
                .collect()
        };
        // the used engine computer
        let t = scan(SimCar::new().with_donor_engine(DONOR), &[]);
        let mut f = flags(&t);
        f.sort();
        assert_eq!(
            f,
            ["VINs: 700 engine (UDS)", "VINs: 7E0 engine (ECM)"],
            "{t}"
        );
        assert!(
            t.contains("VINs: 7E0 engine (ECM): possibly from another vehicle (a swapped or used module): it answers 09 02 (the VIN a scan tool reads) with 5TFICARUSSI******, not the VIN 3 of the 4"),
            "{t}"
        );
        assert!(block(&t, "7C0").contains("VIN               5TFICARUSSI******"));
        assert!(!t.contains(VIN), "every stored VIN masked as found:\n{t}");
        assert!(
            t.contains("VINs: the VIN this vehicle answers 09 02 with is not the one most"),
            "{t}"
        );
        // a used cluster, with --make
        let car = SimCar::new()
            .with_module_vin(0x701, VIN)
            .with_module_vin(0x780, VIN)
            .with_module_vin(0x7C0, DONOR);
        let t = scan(car, &["--make", "toyota"]);
        assert_eq!(
            flags(&t),
            ["VINs: 7C0 instrument cluster (combination meter)"],
            "{t}"
        );
        assert!(
            t.contains("it keeps 5TFICARUSSI******, not the VIN 3 of the 4"),
            "{t}"
        );
        // two that disagree: said, nobody flagged
        let t = scan(SimCar::new().with_module_vin(0x7C0, DONOR), &[]);
        assert!(
            flags(&t).is_empty() && t.contains("cannot be told from two"),
            "{t}"
        );
        // no VIN from 09 02: with --make the scan goes on
        let t = scan(SimCar::new().with_vins(&[""]), &["--make", "toyota"]);
        assert!(
            t.contains("module(s) answered") && flags(&t).is_empty(),
            "{t}"
        );
        // the adapter lost partway: what was found is printed, with the check and why it stopped
        let (t, r) = run(SimCar::new().dying_after(60), &[]);
        assert!(r.is_err(), "{t}");
        assert!(
            t.contains("7E0  engine (ECM)") && t.contains("module(s) answered"),
            "{t}"
        );
        assert!(
            t.lines().last().unwrap().starts_with("scan stopped: "),
            "{t}"
        );
    }

    /// `--protocol`: hex 1 to C, "A" being J1939 (it was refused: the letter was stripped as a prefix), and the "A6" form.
    #[test]
    fn protocol_numbers_include_j1939() {
        use super::elm_protocol as p;
        assert_eq!(
            (p("6"), p("A"), p("a"), p("A6"), p("C")),
            (Some(6), Some(0xA), Some(0xA), Some(6), Some(0xC))
        );
        assert_eq!((p("0"), p("D"), p("10"), p("")), (None, None, None, None));
    }

    use super::*;

    /// ICA-225: this crate's tests build icarus-obd with its `test-home` feature (the dev-dependency), so the action log,
    /// the config folder and the vehicle library are only ever in a test's own home in the temporary folder, whatever
    /// HOME the tests were run with. Without it these tests wrote bench-make lines into the real home's action log.
    #[test]
    fn the_tests_keep_out_of_the_real_home() {
        assert!(
            icarus_obd::test_home_active(),
            "icarus-obd was built for these tests without its test-home feature: they would write the real home"
        );
        let tmp = std::env::temp_dir();
        let log = icarus_obd::audit::path().unwrap();
        assert!(log.starts_with(&tmp), "{log:?}");
        assert!(icarus_obd::vehicles::user_dir().unwrap().starts_with(&tmp));
        assert!(icarus_obd::garage::library().starts_with(&tmp));
        assert!(icarus_obd::lock::path().unwrap().starts_with(&tmp));
        let line = format!("ICA-225 guard {}", std::process::id());
        icarus_obd::audit::log(&line);
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains(&line), "{text}");
    }

    /// ICA-206: `obd setting` and `obd service` judge the link connect() opened, not the adapter as written. `sim` as
    /// written is wired (`Target::wired`), but a link opened on a port that is not a cable is refused; a link opened on a
    /// cable is taken whatever its path, as written, would say now (here a Bluetooth port's name).
    #[test]
    fn settings_and_routines_ask_the_open_link_whether_it_is_a_cable() {
        /// The simulated adapter behind a port that is not a cable.
        struct Radio(icarus_obd::sim::SimCar);
        impl icarus_obd::port::Port for Radio {
            fn send(&mut self, d: &[u8]) -> std::io::Result<()> {
                self.0.send(d)
            }
            fn recv(&mut self, b: &mut [u8], t: std::time::Duration) -> std::io::Result<usize> {
                self.0.recv(b, t)
            }
        }
        assert!(Target::parse("sim").unwrap().wired());
        let radio: Box<dyn Link> =
            Box::new(Elm::connect(Box::new(Radio(icarus_obd::sim::SimCar::new()))).unwrap());
        let e = cable(&*radio, "sim").unwrap_err();
        assert!(e.contains("sim, as it was opened, is not"), "{e}");
        let wired: Box<dyn Link> =
            Box::new(Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).unwrap());
        assert!(cable(&*wired, "/dev/rfcomm0").is_ok());
    }

    /// ICA-207: `obd module`/`obd scan` say a module that lists every code it can set, none failed, is clean, and still
    /// print a code with a failure bit.
    #[test]
    fn a_module_listing_only_codes_it_can_set_prints_clean() {
        let mut elm = Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).unwrap();
        for (tx, n) in [(0x700, 6), (0x701, 4)] {
            let codes = uds::module_dtcs(&mut elm, tx, tx + 8).unwrap();
            assert_eq!(
                code_lines(&codes),
                vec![format!(
                    "     trouble codes     no trouble codes ({n} it can set, none failed) (UDS)"
                )],
                "{tx:03X}"
            );
        }
        let code = |c: &str, status: u8| uds::ModuleDtc {
            code: c.into(),
            failure_type: Some(0),
            status,
            states: vec![],
        };
        let mixed = uds::ModuleCodes::split(
            uds::Dialect::Uds,
            Some(0xFF),
            vec![
                code("P0100", 0x50),
                code("P0301", 0x08),
                code("P0115", 0x40),
            ],
        );
        let lines = code_lines(&Ok(mixed));
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("P0301-00"), "{lines:?}");
        assert!(lines[1].ends_with("and 2 more it can set, none failed"));
    }

    /// ICA-200 and ICA-108: `obd clear --module` on a simulated vehicle whose profile (a profile written for the test,
    /// picked by the VIN) names no airbag module. A module the profile does not name (the ABS module at 7B0, as a sweep
    /// finds it) is refused with module data's reason, and nothing but the VIN read is sent (no codes read, nothing to the
    /// module, no clearing request); the listed airbag IDs (Toyota's 780, Nissan's 752 and its answer 772, Honda's
    /// 29-bit 18DA53F1) are refused too; the engine, which the profile names with a kind, gets as far as its codes.
    #[test]
    fn clear_module_refuses_a_module_of_unknown_kind_where_the_profile_names_no_airbag_module() {
        let mut ps = vehicles::builtin();
        ps.push(
            vehicles::parse(
                "kart",
                "a test",
                "name = \"Kart\"\nwmi = [\"ZZK\"]\n[[module]]\ntx = 0x7E0\nname = \"engine\"\nkind = \"engine\"\n",
            )
            .unwrap(),
        );
        let connect = || {
            let car = icarus_obd::sim::SimCar::engine_off().with_vin("ZZKICARUSKART0001");
            let mut e = Elm::connect(Box::new(car)).unwrap();
            e.take_sent();
            e
        };
        let mut e = connect();
        let why = clear_target(&mut e, "7B0", &ps).unwrap_err();
        assert!(
            why.contains("what 7B0 is, is not known") && why.contains("could be the airbag module"),
            "{why}"
        );
        let sent = e.take_sent();
        assert!(
            sent.iter()
                .all(|(_, to, d)| *to != 0x7B0 && d.first() == Some(&0x09)),
            "only the VIN read: {sent:?}"
        );
        for id in ["780", "752", "7A0/772", "18DA53F1"] {
            let mut e = connect();
            let why = clear_target(&mut e, id, &ps).unwrap_err();
            assert!(why.contains("is an airbag"), "{id}: {why}");
            assert!(
                e.take_sent()
                    .iter()
                    .all(|(_, _, d)| d.first() == Some(&0x09)),
                "{id}: only the VIN read"
            );
        }
        let (tx, rx, make, _) = clear_target(&mut connect(), "7E0", &ps).unwrap();
        assert_eq!((tx, rx, make.make.as_deref()), (0x7E0, 0x7E8, Some("kart")));
    }

    /// ICA-222 on the command line: `obd clear --module` on a simulated ECM with a blank VIN. Without a bench make the
    /// engine at 7E0 is refused (the make is not known, and that is said); with toyota kept on the connection (as
    /// `benchmake::bind` keeps it, tested in icarus-obd; binding here would write the real action log) it gets as far as
    /// its codes, named as the make chosen; 780 (the airbag module) stays refused; a new connection starts without it;
    /// and on a well-formed VIN of a make with no profile the kept make is refused. Only the VIN read goes out before each
    /// refusal. Review: the make is asked again right before the clear, so a VIN that reads otherwise after the prompt
    /// refuses it.
    #[test]
    fn clear_module_on_a_blank_vin_bench_ecm_takes_a_named_make() {
        let ps = vehicles::builtin();
        let bench = |vins: &[&str]| {
            let car = icarus_obd::sim::SimCar::engine_off().with_vins(vins);
            let mut e = Elm::connect(Box::new(car)).unwrap();
            e.take_sent();
            e
        };
        let only_vin = |e: &mut Elm| e.take_sent().iter().all(|(_, _, d)| d[..] == [0x09, 0x02]);
        let mut e = bench(&[""]);
        let why = clear_target(&mut e, "7E0", &ps).unwrap_err();
        assert!(
            why.contains("could be the airbag module") && why.contains("VIN blank"),
            "{why}"
        );
        assert!(only_vin(&mut e));
        e.keep_bench_make(Some("toyota".into()));
        let (tx, rx, make, _) = clear_target(&mut e, "7E0", &ps).unwrap();
        assert_eq!(tx, 0x7E0);
        assert_eq!(make.words(), "make chosen by me: toyota, VIN blank");
        assert_eq!(clear_recheck(&mut e, &ps, tx, rx, &make).unwrap(), make);
        let why = clear_target(&mut e, "780", &ps).unwrap_err();
        assert!(why.contains("airbag"), "{why}");
        // the same bench ECU on a new connection: no make until it is named again
        assert!(clear_target(&mut bench(&[""]), "7E0", &ps).is_err());
        // a friend's car (a well-formed VIN, no profile) with a make on its link: refused, the caution stays
        let mut f = bench(&["ZZFICARUSFRND0001"]);
        f.keep_bench_make(Some("toyota".into()));
        let why = clear_target(&mut f, "7E0", &ps).unwrap_err();
        assert!(why.contains("names no profile"), "{why}");
        assert!(only_vin(&mut f));
        // blank at the prompt, a well-formed VIN with no profile right before the clear: refused, nothing but VIN reads
        let mut flap = bench(&["", "ZZFICARUSFRND0001"]);
        flap.keep_bench_make(Some("toyota".into()));
        let (tx, rx, make, _) = clear_target(&mut flap, "7E0", &ps).unwrap();
        flap.take_sent();
        let why = clear_recheck(&mut flap, &ps, tx, rx, &make).unwrap_err();
        assert!(why.contains("names no profile"), "{why}");
        assert!(only_vin(&mut flap));
        // blank at the prompt, Toyota's VIN right before: the make is no longer the one confirmed (chosen by me)
        let mut other = bench(&["", sim::VIN]);
        other.keep_bench_make(Some("toyota".into()));
        let (tx, rx, make, _) = clear_target(&mut other, "7E0", &ps).unwrap();
        let why = clear_recheck(&mut other, &ps, tx, rx, &make).unwrap_err();
        assert!(
            why.contains("the make changed since the confirmation"),
            "{why}"
        );
    }

    /// ICA-172: --guest is taken out wherever it stands, and the action log's line names the command's own words only:
    /// never a value from the line (an adapter's address, a VIN), and nothing for a command that reaches no vehicle.
    #[test]
    fn guest_is_a_flag_of_every_command_and_its_line_names_no_value() {
        let line = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let mut a = line(&[
            "--guest",
            "obd",
            "codes",
            "--adapter",
            "bt:AA:BB:CC:DD:EE:FF",
        ]);
        assert!(take_flag(&mut a, icarus_obd::guest::FLAG));
        assert_eq!(a.len(), 4);
        assert_eq!(guest_through(&a).as_deref(), Some("icarus obd codes"));
        for (args, through) in [
            (
                &["obd", "--adapter", "sim", "codes"][..],
                Some("icarus obd"),
            ),
            (&["obd", "1ABCDEFGH12345678"], Some("icarus obd")),
            (
                &["obd", "setting-undo", "Chime"],
                Some("icarus obd setting-undo"),
            ),
            (
                &["record", "--adapter", "/dev/ttyUSB0"],
                Some("icarus record"),
            ),
            (
                &["learn", "--adapter", "bt:AA:BB:CC:DD:EE:FF"],
                Some("icarus learn"),
            ),
            (&["bus", "watch"], Some("icarus bus")),
            (&["mcp"], Some("icarus mcp")),
            (&["garage", "read-only", "1ABCDEFGH12345678", "on"], None),
            (&["vin", "1ABCDEFGH12345678"], None),
            (&[], None),
        ] {
            assert_eq!(guest_through(&line(args)).as_deref(), through, "{args:?}");
        }
        // the line itself: the command's words, plain characters only, 40 at most
        assert_eq!(
            icarus_obd::audit::guest_line("icarus obd codes"),
            "guest session: icarus obd codes: nothing of the vehicle is kept (no VIN, no codes, no report, no \
             recording) and nothing on it is changed"
        );
        let said =
            icarus_obd::audit::guest_line(&format!("icarus\n obd: #codes/{}", "x".repeat(80)));
        assert!(
            said.starts_with(&format!(
                "guest session: icarus obd codes{}: nothing of the vehicle",
                "x".repeat(24)
            )),
            "{said}"
        );
    }

    /// ICA-172, a guest run of the command: every write, a recording and a learning session are refused before the
    /// adapter is opened (the adapter named here does not exist: opening it would say so instead); a vehicle's name and
    /// its Read-Only switch are not written; the reads go, a report is shown without being saved (a save by itself would
    /// have been refused) and written where `--out` says; and the vehicle gets no folder.
    #[test]
    fn a_guest_run_writes_nothing_and_changes_nothing() {
        const FRIEND: &str = "3ABCDEFGH12345678";
        let line = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        assert!(icarus_obd::test_home_active());
        icarus_obd::guest::switch(true);
        for write in ["clear", "test", "service", "setting", "setting-undo"] {
            let e = cmd_obd(&line(&[
                write,
                "Chime",
                "--adapter",
                "/dev/no-such-adapter",
                "--yes",
            ]))
            .unwrap_err();
            assert!(
                e.starts_with("session read-only") && e.contains("guest session"),
                "{write}: {e}"
            );
        }
        let guest = |r: Result<(), String>, what: &str| {
            let e = r.unwrap_err();
            assert!(
                e.contains("guest session: ") && e.contains(what),
                "{what}: {e}"
            );
        };
        guest(
            record::cmd_record(&line(&["--adapter", "/dev/no-such-adapter"])),
            "a recording",
        );
        guest(
            cmd_learn(
                &line(&["--adapter", "/dev/no-such-adapter"]),
                icarus_obd::fence::Fence::default(),
            ),
            "a learning session",
        );
        guest(
            cmd_garage(&line(&[sim::VIN, "2017 Toyota Tacoma"])),
            "a vehicle's name",
        );
        guest(
            cmd_garage(&line(&["read-only", sim::VIN, "on"])),
            "the Read-Only list",
        );
        // ICA-189: nor the session reads switch
        guest(
            cmd_garage(&line(&["session-reads", sim::VIN, "on"])),
            "the session reads list",
        );
        // the reads go on a friend's vehicle, nothing of it kept
        let mut link = Elm::connect(Box::new(sim::SimCar::new().with_vin(FRIEND))).unwrap();
        obd_info(&mut link).unwrap();
        obd_codes(&mut link).unwrap();
        obd_health(&mut link).unwrap();
        obd_report(&mut link, &parse_args(&[], &["out"]).unwrap()).unwrap();
        keep_record(&mut link);
        let scratch = icarus_obd::TestDir::new("guest-report");
        let out = scratch.join("report.md");
        let by_hand = line(&["--out", &out.to_string_lossy()]);
        obd_report(&mut link, &parse_args(&by_hand, &["out"]).unwrap()).unwrap();
        assert!(std::fs::read_to_string(&out).unwrap().contains("P0171"));
        assert!(!garage::library().join(FRIEND).exists(), "no folder for it");
        assert!(icarus_obd::history::load(FRIEND).is_empty());
        assert!(
            !garage::library().join(FRIEND).exists(),
            "nor by asking for its history"
        );
    }

    /// ICA-192: --read-only is taken out wherever it stands (before the command, after it, twice), and nothing else is: the
    /// Garage's `read-only` word and the options around it stay.
    #[test]
    fn read_only_is_a_flag_of_every_command() {
        let mut a: Vec<String> = [
            "--read-only",
            "garage",
            "read-only",
            "VIN",
            "on",
            "--read-only",
        ]
        .iter()
        .map(|x| x.to_string())
        .collect();
        assert!(take_flag(&mut a, lock::SESSION_FLAG));
        assert_eq!(a, ["garage", "read-only", "VIN", "on"]);
        assert!(!take_flag(&mut a, lock::SESSION_FLAG), "taken once");
        let mut b: Vec<String> = ["obd", "clear", "--adapter", "sim", "--yes"]
            .iter()
            .map(|x| x.to_string())
            .collect();
        assert!(!take_flag(&mut b, lock::SESSION_FLAG));
        assert_eq!(b.len(), 5);
    }

    /// A recording made with --gps has the GPS's four columns, one made without has none (both on the simulators, into
    /// a file of the test's own).
    #[test]
    fn a_recording_with_and_without_gps() {
        let dir = icarus_obd::TestDir::new("rec");
        for (gps, file) in [(true, "with.csv"), (false, "without.csv")] {
            let path = dir.join(file).display().to_string();
            let mut a: Vec<String> = ["0C", "--count", "2", "--every", "100", "--csv", &path]
                .iter()
                .map(|x| x.to_string())
                .collect();
            if gps {
                a.extend(["--gps".to_string(), "sim".to_string()]);
            }
            let args = parse_args(&a, &["count", "every", "csv", "gps"]).unwrap();
            let mut elm = Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).unwrap();
            obd_live(&mut elm, &args).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            let header = text.lines().find(|l| l.starts_with("time_s")).unwrap();
            assert_eq!(header.contains("GPS latitude"), gps, "{header}");
            assert_eq!(header.contains("GPS speed [km/h]"), gps, "{header}");
            // ICA-234: elevation with the position
            assert_eq!(header.contains("GPS elevation [m]"), gps, "{header}");
        }
    }

    /// A 2x2 map, written for this test.
    const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle></XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Spark</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <units>deg</units>
      <decimalpl>1</decimalpl>
      <MATH equation="X/2"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

    /// ICA-141: `--delta` and `--percent` say each changed cell's difference and percentage; a cell 5 % up reads 5.0 %,
    /// and cells that did not change are not listed.
    #[test]
    fn diff_says_the_difference_and_the_percentage() {
        let def = icarus_core::def::parse_any(DEF.as_bytes())
            .unwrap()
            .definition;
        let mut stock = vec![0u8; 0x20];
        stock[0x10..0x14].copy_from_slice(&[40, 30, 40, 50]);
        let mut tuned = stock.clone();
        tuned[0x10] = 42; // 20.0 -> 21.0 deg: 5 %
        let both = DiffView {
            delta: true,
            percent: true,
        };
        let lines = diff_report(Some(&def), &stock, &tuned, both).unwrap();
        assert!(
            lines
                .iter()
                .any(|l| l.trim_end() == "  at 0 / 0: 20.0 -> 21.0 deg (+1.0 deg, +5.0 %)"),
            "{lines:?}"
        );
        assert_eq!(lines.iter().filter(|l| l.starts_with("  at ")).count(), 1);
        let plain = diff_report(Some(&def), &stock, &tuned, DiffView::default()).unwrap();
        assert!(
            plain
                .iter()
                .any(|l| l.trim_end() == "  at 0 / 0: 20.0 -> 21.0 deg"),
            "{plain:?}"
        );
        let only = DiffView {
            delta: false,
            percent: true,
        };
        let lines = diff_report(Some(&def), &stock, &tuned, only).unwrap();
        assert!(
            lines.iter().any(|l| l.ends_with("21.0 deg (+5.0 %)")),
            "{lines:?}"
        );
        // a drop, and a change from zero
        tuned[0x10] = 38;
        let lines = diff_report(Some(&def), &stock, &tuned, both).unwrap();
        assert!(
            lines.iter().any(|l| l.ends_with("(-1.0 deg, -5.0 %)")),
            "{lines:?}"
        );
        stock[0x10] = 0;
        tuned[0x10] = 4;
        let lines = diff_report(Some(&def), &stock, &tuned, both).unwrap();
        assert!(
            lines.iter().any(|l| l.contains("from 0, no percentage")),
            "{lines:?}"
        );
    }

    /// Two tables whose columns are one stored axis (3 bytes at 0x00, 10 20 30), made up for the tests.
    const SHARED: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle></XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Boost target</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="3" /><indexcount>3</indexcount><decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="3" /><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x2">
    <title>Boost limit</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="3" /><indexcount>3</indexcount><decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x20" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="3" /><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

    /// ICA-310: --dry-run is refused before anything runs where the command has none, and taken where it has.
    #[test]
    fn a_dry_run_is_never_ignored() {
        let ask = |line: &str| {
            let a: Vec<String> = line.split(' ').map(String::from).collect();
            dry_run_known(&a)
        };
        for line in [
            "obd clear --dry-run",
            "version delete IMAGE.bin tune --dry-run",
            "data remove subaru --dry-run",
            "data get --all --dry-run",
            "--dry-run",
        ] {
            assert!(
                ask(line).is_err_and(|e| e.contains("nothing was done")),
                "{line}"
            );
        }
        for line in [
            "set IMAGE.bin DEF NAME 5 --dry-run",
            "import obdb FILE.json --dry-run",
            "data get subaru --dry-run",
            "obd clear",
        ] {
            assert!(ask(line).is_ok(), "{line}");
        }
    }

    /// ICA-146: `icarus set ... --axis x --col N` writes a shared stored axis once; a breakpoint that is not rising is
    /// refused and nothing is written.
    #[test]
    fn set_axis_writes_a_shared_axis_once_and_keeps_it_rising() {
        let dir = icarus_obd::TestDir::new("cli-setaxis");
        let image = dir.join("stock.bin");
        let mut stock = vec![0u8; 0x30];
        stock[..3].copy_from_slice(&[10, 20, 30]);
        std::fs::write(&image, &stock).unwrap();
        let defp = dir.join("test.xdf");
        std::fs::write(&defp, SHARED).unwrap();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let (img, d) = (image.to_str().unwrap(), defp.to_str().unwrap());
        let out = dir.join("out.bin");
        let o = out.to_str().unwrap();
        // not rising: refused, nothing written
        let err = cmd_set(&s(&[
            img,
            d,
            "Boost target",
            "35",
            "--axis",
            "x",
            "--col",
            "1",
            "--out",
            o,
        ]))
        .unwrap_err();
        assert!(err.contains("rising"), "{err}");
        assert!(!out.exists());
        let err = cmd_set(&s(&[
            img,
            d,
            "Boost target",
            "25",
            "--axis",
            "y",
            "--col",
            "0",
            "--out",
            o,
        ]))
        .unwrap_err();
        assert!(err.contains("no stored"), "{err}");
        cmd_set(&s(&[
            img,
            d,
            "Boost target",
            "25",
            "--axis",
            "x",
            "--col",
            "1",
            "--out",
            o,
        ]))
        .unwrap();
        let written = std::fs::read(&out).unwrap();
        let changed: Vec<usize> = (0..written.len())
            .filter(|i| written[*i] != stock[*i])
            .collect();
        assert_eq!(changed, vec![1]);
        assert_eq!(written[1], 25);
        let def = load_def(d).unwrap();
        let e = def.element("Boost target").unwrap();
        let shared = def.axis_sharers(e, icarus_core::def::Side::X, 1).unwrap();
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].title, "Boost limit");
    }

    /// ICA-141 review: a block of cells changed 5 % is listed whole with `--percent` (past the plain limit of 12), what is
    /// not listed is counted, and the cells that did not change are said once.
    #[test]
    fn diff_lists_a_block_and_counts_what_it_does_not() {
        const BIG: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle></XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Big</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>10</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>10</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="10" mmedcolcount="10" />
      <units>deg</units>
      <decimalpl>1</decimalpl>
      <MATH equation="X/2"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;
        let def = icarus_core::def::parse_any(BIG.as_bytes())
            .unwrap()
            .definition;
        let mut stock = vec![0u8; 0x100];
        stock[0x10..0x74].fill(40); // 20.0 everywhere
        let mut tuned = stock.clone();
        // a 4 x 5 block, 20 cells, 20.0 -> 21.0
        for r in 0..4 {
            for c in 0..5 {
                tuned[0x10 + r * 10 + c] = 42;
            }
        }
        let pct = DiffView {
            delta: false,
            percent: true,
        };
        let lines = diff_report(Some(&def), &stock, &tuned, pct).unwrap();
        assert_eq!(lines.iter().filter(|l| l.starts_with("  at ")).count(), 20);
        assert!(lines
            .iter()
            .all(|l| !l.starts_with("  at ") || l.contains("(+5.0 %)")));
        assert!(
            lines
                .iter()
                .any(|l| l.contains("80 other cell(s) unchanged")),
            "{lines:?}"
        );
        let plain = diff_report(Some(&def), &stock, &tuned, DiffView::default()).unwrap();
        assert_eq!(plain.iter().filter(|l| l.starts_with("  at ")).count(), 12);
        assert!(
            plain
                .iter()
                .any(|l| l.contains("8 more cells changed, not listed (20 changed in all)")),
            "{plain:?}"
        );
        // past the listing limit with the view asked for too
        for b in &mut tuned[0x10..0x74] {
            *b = 42;
        }
        let lines = diff_report(Some(&def), &stock, &tuned, pct).unwrap();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("36 more cells changed, not listed (100 changed in all)")),
            "{lines:?}"
        );
    }

    /// ICA-146 review: an axis in a converted unit is read as `set` reads a value: a bare number is refused on the command
    /// line (the setting could mean either unit), a number with its unit is taken.
    #[test]
    fn set_axis_in_a_converted_unit_names_the_unit() {
        let dir = icarus_obd::TestDir::new("setaxis-unit");
        let def = SHARED.replace(
            "<indexcount>3</indexcount><decimalpl>0</decimalpl>",
            "<indexcount>3</indexcount><decimalpl>0</decimalpl><units>km/h</units>",
        );
        let image = dir.path().join("stock.bin");
        let mut stock = vec![0u8; 0x30];
        stock[..3].copy_from_slice(&[10, 20, 30]);
        std::fs::write(&image, &stock).unwrap();
        let defp = dir.path().join("test.xdf");
        std::fs::write(&defp, def).unwrap();
        let out = dir.path().join("out.bin");
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let (img, d, o) = (
            image.to_str().unwrap(),
            defp.to_str().unwrap(),
            out.to_str().unwrap(),
        );
        let run = |value: &str| {
            cmd_set(&s(&[
                img,
                d,
                "Boost target",
                value,
                "--axis",
                "x",
                "--col",
                "1",
                "--out",
                o,
            ]))
        };
        let err = run("25").unwrap_err();
        assert!(err.contains("name the unit"), "{err}");
        assert!(!out.exists());
        run("25 km/h").unwrap();
        assert_eq!(std::fs::read(&out).unwrap()[1], 25);
    }

    /// ICA-58: `icarus set ... --version NAME` keeps the change as a version (no image written), refused with --out; `icarus
    /// version rename` and `delete` then act on that file only.
    #[test]
    fn set_keeps_a_version_and_version_renames_and_deletes_it() {
        let dir = icarus_obd::TestDir::new("cli-setversion");
        let image = dir.join("stock.bin");
        let mut stock = vec![0u8; 0x20];
        stock[0x10..0x14].copy_from_slice(&[20, 30, 40, 50]);
        std::fs::write(&image, &stock).unwrap();
        let defp = dir.join("test.xdf");
        std::fs::write(&defp, DEF).unwrap();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let (img, d) = (image.to_str().unwrap(), defp.to_str().unwrap());
        assert!(cmd_set(&s(&[
            img,
            d,
            "Spark",
            "21",
            "--row",
            "0",
            "--col",
            "1",
            "--version",
            "Tow",
            "--out",
            "x.bin"
        ]))
        .unwrap_err()
        .contains("one or the other"));
        cmd_set(&s(&[
            img,
            d,
            "Spark",
            "21",
            "--row",
            "0",
            "--col",
            "1",
            "--version",
            "Tow",
            "--note",
            "towing",
        ]))
        .unwrap();
        let vs = icarus_core::version::list(&image, &stock);
        assert_eq!(vs.len(), 1);
        let (p, v) = &vs[0];
        assert_eq!(
            (v.name.as_str(), v.note.as_str(), v.changes.len()),
            ("Tow", "towing", 1)
        );
        assert_eq!(
            (v.changes[0].offset, v.changes[0].now.clone()),
            (0x11, vec![42])
        );
        assert_eq!(std::fs::read(&image).unwrap(), stock, "stock untouched");
        let files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".bin"))
            .collect();
        assert_eq!(files, ["stock.bin"], "no image written");
        cmd_version(&s(&["rename", img, p.to_str().unwrap(), "Towing"])).unwrap();
        let vs = icarus_core::version::list(&image, &stock);
        assert_eq!(vs[0].1.name, "Towing");
        assert!(!p.exists());
        cmd_version(&s(&["delete", vs[0].0.to_str().unwrap()])).unwrap();
        assert!(icarus_core::version::list(&image, &stock).is_empty() && image.exists());
        assert!(cmd_version(&s(&["delete", img]))
            .unwrap_err()
            .contains("not a version file"));
    }

    #[test]
    fn diff_shows_what_a_saved_version_changes() {
        let dir = icarus_obd::TestDir::new("cli-version");
        let oem = dir.join("Truck").join("OEM tunes");
        std::fs::create_dir_all(&oem).unwrap();
        let image = oem.join("stock.bin");
        let mut stock = vec![0u8; 0x20];
        stock[0x10..0x14].copy_from_slice(&[20, 30, 40, 50]);
        std::fs::write(&image, &stock).unwrap();
        let def = icarus_core::def::parse_any(DEF.as_bytes())
            .unwrap()
            .definition;
        // as on the Maps page: a cell changed, then "Save as version"
        let mut rom = Rom::new(stock.clone());
        let Kind::Table(t) = &def.element("Spark").unwrap().kind else {
            panic!()
        };
        def.set(&mut rom, &t.z, 1, 0, 22.0).unwrap();
        let (path, _) =
            icarus_core::version::save_edits(&rom, Some(&def), &image, "More spark", "").unwrap();
        assert_eq!(
            path,
            dir.join("Truck/Custom tunes/stock - More spark.version.toml")
        );
        let v = icarus_core::version::load(&path).unwrap();
        assert_eq!(v.changes[0].elements, vec!["Spark"]);
        let lines = diff_report(
            Some(&def),
            &stock,
            &v.apply(&stock).unwrap(),
            DiffView::default(),
        )
        .unwrap();
        assert_eq!(lines[0], "1 byte(s) differ in 1 place(s).");
        assert!(lines.iter().any(|l| l == "Spark (map)"), "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|l| l.trim_end() == "  at 1 / 0: 20.0 -> 22.0 deg"),
            "{lines:?}"
        );
        assert_eq!(
            std::fs::read(&image).unwrap(),
            stock,
            "stock stays as it was"
        );
    }

    use icarus_obd::canlink::{serve, CanLink, SimBus};

    /// `icarus obd info --adapter can0`: the command's own steps over the CAN interface's link, the simulated vehicle on an
    /// in-memory bus in place of the interface (no interface, no root).
    #[test]
    fn obd_info_over_a_can_interface() {
        assert_eq!(Target::parse("can0").unwrap(), Target::Can("can0".into()));
        let mut link = CanLink::connect(SimBus::new(sim::SimCar::new()), "can0").unwrap();
        obd_info(&mut link).unwrap();
        // it asked what obd info shows: the VIN, the modules' names and calibrations, the monitors
        let asked: Vec<Vec<u8>> = link
            .frames()
            .sent
            .iter()
            .filter(|f| f.id == 0x7DF)
            .map(|f| f.data[1..1 + f.data[0] as usize].to_vec())
            .collect();
        for want in [
            &[0x09, 0x02][..],
            &[0x09, 0x0A],
            &[0x09, 0x04],
            &[0x01, 0x01],
        ] {
            assert!(asked.iter().any(|a| a == want), "{want:02X?}: {asked:02X?}");
        }
        note_dropped(&mut link);
    }

    /// `icarus bus watch --adapter slcan:/dev/ttyACM0`, the serial port being a recorded SLCAN session: its frames are
    /// read (11-bit and 29-bit; remote frames passed over), and the channel was opened listen-only and closed, never `O`.
    #[test]
    fn bus_watch_reads_a_recorded_slcan_session_listen_only() {
        use icarus_obd::slcan::recorded::Session;
        let (session, sent) = Session::new(&[
            "t2C48031AF8001C000000",
            "t3B750100500000",
            "T18DAF1103410D00",
            "r7DF8",
            "t2C48031AF9001C000000",
            "t610420000000",
        ]);
        let session = std::cell::RefCell::new(Some(session));
        let a: Vec<String> = [
            "watch",
            "--adapter",
            "slcan:/dev/ttyACM0",
            "--seconds",
            "0.3",
        ]
        .map(String::from)
        .to_vec();
        // an empty fence: the test reads no profile or module-data set from the home folder
        let an = bus_watch(
            &a,
            &|path, baud| {
                assert_eq!((path, baud), ("/dev/ttyACM0", 115_200));
                Ok(Box::new(session.borrow_mut().take().unwrap()))
            },
            icarus_obd::fence::Fence::default(),
            &[],
        )
        .unwrap();
        assert_eq!(an.frames, 5, "every data frame, the remote one passed over");
        for id in [0x2C4, 0x3B7, 0x610, 0x18DA_F110] {
            assert!(an.ids.contains_key(&(id, id > 0x7FF)), "{id:X}");
        }
        assert_eq!(an.ids[&(0x2C4, false)].count, 2);
        let log = sent.lock().unwrap().clone();
        assert_eq!(log, ["C\r", "S6\r", "L\r", "C\r"]);
        assert!(!log.iter().any(|c| c.starts_with('O')), "{log:?}");
        // diagnostics are never sent through one
        let args = parse_args(&a[1..3], &["adapter"]).unwrap();
        let why = connect(&args).err().unwrap();
        assert!(why.contains("listen-only"), "{why}");
    }

    /// ICA-247: `--save FILE.asc` / `FILE.log` writes the watched frames in the other tools' formats, and they read back.
    #[test]
    fn bus_watch_saves_candump_and_asc() {
        use icarus_obd::slcan::recorded::Session;
        let dir = icarus_obd::TestDir::new("bus-save");
        for name in ["w.log", "w.asc"] {
            let (session, _sent) = Session::new(&["t2C48031AF8001C000000", "T18DAF1103410D00"]);
            let session = std::cell::RefCell::new(Some(session));
            let file = dir.path().join(name).display().to_string();
            let a: Vec<String> = [
                "watch",
                "--adapter",
                "slcan:/dev/ttyACM0",
                "--seconds",
                "0.3",
                "--save",
                &file,
            ]
            .map(String::from)
            .to_vec();
            bus_watch(
                &a,
                &|_, _| Ok(Box::new(session.borrow_mut().take().unwrap())),
                icarus_obd::fence::Fence::default(),
                &[],
            )
            .unwrap();
            let got = icarus_obd::canlog::read_file(&file).unwrap();
            let ids: Vec<(u32, bool)> = got.iter().map(|r| (r.id, r.ext)).collect();
            assert_eq!(ids, [(0x2C4, false), (0x18DA_F110, true)], "{name}");
            assert_eq!(
                got[0].data,
                [0x03, 0x1A, 0xF8, 0x00, 0x1C, 0x00, 0x00, 0x00],
                "{name}"
            );
            assert_eq!(got[1].data, [0x41, 0x0D, 0x00], "{name}");
            assert!(0.0 <= got[0].at && got[0].at <= got[1].at, "{name}");
        }
        let a: Vec<String> = ["watch", "--can", "can0", "--save", "x.txt"]
            .map(String::from)
            .to_vec();
        let e = bus_watch(
            &a,
            &|_, _| unreachable!(),
            icarus_obd::fence::Fence::default(),
            &[],
        )
        .err()
        .unwrap();
        assert!(e.contains(".log"), "{e}");
    }

    /// ICA-198: --ack is refused outside a bench session before anything is opened or written.
    #[test]
    fn bus_watch_ack_is_refused_outside_a_bench_session() {
        let dir = icarus_obd::TestDir::new("bus-ack");
        let file = dir.path().join("ack.log").display().to_string();
        let a: Vec<String> = [
            "watch",
            "--adapter",
            "/dev/ttyUSB0",
            "--ack",
            "--save",
            &file,
        ]
        .map(String::from)
        .to_vec();
        let err = bus_watch(
            &a,
            &|_, _| unreachable!(),
            icarus_obd::fence::Fence::default(),
            &[],
        )
        .err()
        .unwrap();
        assert!(err.contains("bench session only"), "{err}");
        assert!(!dir.path().join("ack.log").exists());
    }

    /// Review of ICA-247: a watch whose adapter is lost saves the frames it had before it returns the error, and a name
    /// that cannot be written is refused before the watch starts.
    #[test]
    fn bus_watch_saves_what_it_saw_when_the_adapter_is_lost() {
        let dir = icarus_obd::TestDir::new("bus-save-lost");
        let file = dir.path().join("lost.log").display().to_string();
        let port = Dying {
            out: Default::default(),
            stream: "t2C48031AF8001C000000\rT18DAF1103410D00\r"
                .bytes()
                .collect(),
            listening: false,
        };
        let port = std::cell::RefCell::new(Some(port));
        let a: Vec<String> = [
            "watch",
            "--adapter",
            "slcan:/dev/ttyACM0",
            "--seconds",
            "20",
            "--save",
            &file,
        ]
        .map(String::from)
        .to_vec();
        let err = bus_watch(
            &a,
            &|_, _| Ok(Box::new(port.borrow_mut().take().unwrap())),
            icarus_obd::fence::Fence::default(),
            &[],
        )
        .err()
        .unwrap();
        assert!(err.contains("unplugged"), "{err}");
        let got = icarus_obd::canlog::read_file(&file).unwrap();
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.iter().all(|r| !r.data.is_empty()));
        // an unwritable name stops before any adapter is opened
        let bad = dir
            .path()
            .join("no-such-dir")
            .join("x.asc")
            .display()
            .to_string();
        let a: Vec<String> = ["watch", "--adapter", "slcan:/dev/ttyACM0", "--save", &bad]
            .map(String::from)
            .to_vec();
        let err = bus_watch(
            &a,
            &|_, _| unreachable!(),
            icarus_obd::fence::Fence::default(),
            &[],
        )
        .err()
        .unwrap();
        assert!(err.contains("no-such-dir"), "{err}");
    }

    /// A stand-in SLCAN adapter that streams its lines once listening, then fails as an unplugged one does.
    struct Dying {
        out: std::collections::VecDeque<u8>,
        stream: std::collections::VecDeque<u8>,
        listening: bool,
    }

    impl icarus_obd::port::Port for Dying {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            match String::from_utf8_lossy(data).trim_end_matches('\r') {
                "L" => self.listening = true,
                "C" => self.listening = false,
                _ => {}
            }
            self.out.push_back(b'\r');
            Ok(())
        }

        fn recv(&mut self, buf: &mut [u8], _timeout: Duration) -> std::io::Result<usize> {
            if self.out.is_empty() && self.listening {
                if self.stream.is_empty() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "the adapter was unplugged",
                    ));
                }
                self.out.append(&mut self.stream);
            }
            let n = buf.len().min(self.out.len());
            for (i, b) in self.out.drain(..n).enumerate() {
                buf[i] = b;
            }
            Ok(n)
        }
    }

    /// ICA-220: `icarus learn`'s summary lists each routine learned, by its module, ID, parameters and name, with its
    /// `[[service]]` entry (unchecked, the learner's cautious conditions) and how it gets into the vehicle's file.
    #[test]
    fn the_learning_summary_lists_the_routine() {
        let mut an = bus::Analyzer::watching(icarus_obd::fence::Fence::default());
        let frame = |id: u32, data: &[u8], at: f64| bus::Frame {
            id,
            ext: false,
            data: data.to_vec(),
            at,
        };
        an.mark("Oil life reset", 0.5);
        an.add(&frame(0x7E0, &[0x02, 0x10, 0x03], 1.0));
        an.add(&frame(0x7E8, &[0x02, 0x50, 0x03], 1.1));
        an.add(&frame(0x7E0, &[0x05, 0x31, 0x01, 0x02, 0x03, 0x01], 2.0));
        an.add(&frame(0x7E8, &[0x04, 0x71, 0x01, 0x02, 0x03], 2.1));
        an.finish();
        assert_eq!(an.services.len(), 1, "{:?}", an.notes);
        let t = learn_summary(&an, std::path::Path::new("/scratch/learning-test.md"));
        for want in [
            "Learned: 0 setting(s), 0 test(s), 1 routine(s)",
            "Saved: /scratch/learning-test.md",
            "routine 0203 on module 7E0 (answers 7E8), parameters 01: \"Oil life reset\"",
            "[[service]]\nname = \"Oil life reset\"\nmodule = 0x7E0\nroutine = 0x0203\n",
            "params = [0x01]",
            "extended = true",
            "max_seconds = 30",
            "conditions = [\"engine-off\", \"stationary\"]",
            "wired = true",
            "checked = false",
            "the Learning page names it and adds it",
        ] {
            assert!(t.contains(want), "{want} in\n{t}");
        }
        // nothing learned: no routine lines, no advice
        let none = learn_summary(
            &bus::Analyzer::watching(icarus_obd::fence::Fence::default()),
            std::path::Path::new("/scratch/x.md"),
        );
        assert!(
            none.contains("0 routine(s)") && !none.contains("[[service]]"),
            "{none}"
        );
    }

    /// Review of ICA-221: `icarus learn` on an adapter that dies partway saves the session all the same (the mark, the
    /// setting learned, the routine still waiting noted, and a line saying the adapter was lost), then returns the error.
    #[test]
    fn a_learning_session_is_saved_when_the_adapter_is_lost() {
        let lines = [
            "t7C03021003",
            "t7C83025003",
            "t7C05042EA00100",
            "t7C84036EA001",
            "t7E050431010201",
        ];
        let port = Dying {
            out: Default::default(),
            stream: lines
                .iter()
                .flat_map(|l| format!("{l}\r").into_bytes())
                .collect(),
            listening: false,
        };
        let port = std::cell::RefCell::new(Some(port));
        let dir = icarus_obd::TestDir::new("learn-lost");
        let (mtx, mrx) = std::sync::mpsc::channel();
        mtx.send("Seat belt chime off".to_string()).unwrap();
        let a: Vec<String> = ["--adapter", "slcan:/dev/ttyACM0", "--seconds", "20"]
            .map(String::from)
            .to_vec();
        let r = learn_session(
            &a,
            icarus_obd::fence::Fence::default(),
            &[],
            &|_, _| Ok(Box::new(port.borrow_mut().take().unwrap())),
            &|vin| {
                assert_eq!(vin, None);
                Ok(dir.to_path_buf())
            },
            mrx,
        );
        let why = r.unwrap_err();
        assert!(why.contains("unplugged"), "{why}");
        let saved = icarus_obd::learning::sessions(&dir);
        assert_eq!(saved.len(), 1, "{saved:?}");
        let text = std::fs::read_to_string(&saved[0]).unwrap();
        for want in [
            "Seat belt chime off",
            "the adapter was lost (",
            "unplugged",
            "7E0: routine 0201 started: no answer seen, not learned",
            "A001",
        ] {
            assert!(text.contains(want), "{want} in\n{text}");
        }
    }

    /// The same through `--adapter vcan0` on a real virtual CAN interface, when one exists (made once with root:
    /// `sudo ip link add vcan0 type vcan && sudo ip link set vcan0 up`): a thread plays the simulated vehicle on a second
    /// socket.
    #[test]
    #[ignore = "needs a vcan0 interface"]
    fn obd_info_over_a_real_vcan0() {
        let Ok(mut car_side) = socketcan::open("vcan0") else {
            eprintln!("no vcan0 here: skipped");
            return;
        };
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = stop.clone();
        let car = std::thread::spawn(move || {
            let mut sim = SimBus::new(sim::SimCar::new());
            serve(&mut car_side, &mut sim, || {
                done.load(std::sync::atomic::Ordering::Relaxed)
            })
        });
        let args = parse_args(&["--adapter".into(), "vcan0".into()], &["adapter"]).unwrap();
        let link = connect(&args);
        let r = link.and_then(|mut l| {
            assert_eq!(l.adapter(), "SocketCAN vcan0");
            obd_info(&mut *l)
        });
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        car.join().unwrap().unwrap();
        r.unwrap();
    }

    /// ICA-233's fourth review: `icarus obd ...` never talks through a device set to listen only, also by a link to its
    /// port, and says so before anything is opened (the port and its link made up in the temporary folder, the roles
    /// this test's own).
    #[cfg(unix)]
    #[test]
    fn obd_commands_never_talk_through_a_listening_device() {
        let d = icarus_obd::TestDir::new("cli-obd-listen");
        let port = d.join("ttyUSB0");
        std::fs::write(&port, "").unwrap();
        let link = d.join("usb-made-up-OBDLink_SX-if00-port0");
        std::os::unix::fs::symlink(&port, &link).unwrap();
        let mut roles = icarus_obd::roles::Roles::default();
        roles.set_listen(&port.display().to_string(), true);
        let by_id = format!("{}@115200", link.display());
        let args = parse_args(&["--adapter".into(), by_id], &["adapter"]).unwrap();
        let why = connect_as(&args, &roles, Search::ObdIi).err().unwrap();
        assert!(why.contains("set to listen only"), "{why}");
        let sim = parse_args(&["--adapter".into(), "sim".into()], &["adapter"]).unwrap();
        assert!(
            connect_as(&sim, &roles, Search::ObdIi).is_ok(),
            "another adapter as before"
        );
    }

    /// ICA-233's fourth review: `obd live --csv` of a real vehicle is refused before its adapter is opened while another
    /// recording holds the lock (a lock of this test's own, in the temporary folder); the simulated vehicle is not kept
    /// off, and with the lock free it goes ahead.
    #[test]
    fn a_csv_waits_for_no_recording_and_says_so_before_connecting() {
        let d = icarus_obd::TestDir::new("cli-csv-lock");
        let lock = d.join("recording.lock");
        let real = "bt:AA:BB:CC:DD:EE:01";
        assert_eq!(free_to_record(real, Some(&lock)), Ok(()));
        let other = icarus_obd::reclock::take_in(&lock).unwrap();
        let why = free_to_record(real, Some(&lock)).unwrap_err();
        assert!(why.starts_with(icarus_obd::reclock::BUSY), "{why}");
        assert_eq!(free_to_record("sim:drive", Some(&lock)), Ok(()));
        drop(other);
        assert_eq!(free_to_record(real, Some(&lock)), Ok(()));
    }
}
