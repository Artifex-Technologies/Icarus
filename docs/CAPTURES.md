# Learning module data from a capture

Another tool that already knows a vehicle (a phone app such as OBDLink's, a shop scan tool, a dealer tool) shows which
identifiers each module answers. Icarus reads a recording of that tool at work and turns it into two things:

1. a **transcript**: every request the tool sent a module and what came back, with the time, as CSV;
2. a **module-data set** (Icarus's own format, `~/.config/icarus/data/SET/`): every identifier a module answered on a data
   read (UDS `22`, KWP2000 `21`) becomes a request with one placeholder value covering its answer's bytes, unnamed
   (`22 1234 (8 bytes)`) and not verified, with the answers seen kept as samples (a `22` read of several identifiers at
   once counts as a read of each, K-line and J1850 modules too). Identity reads (KWP2000 `1A`, and UDS `22 F190`, the VIN,
   and `22 F18C`, the module's serial number) are listed as seen, not imported: a module's identity is read in a later
   build.

```sh
icarus import btlog obdlink.pklg --make toyota --transcript obdlink.csv   # a phone's Bluetooth log
icarus import buslog drive.log --make toyota --transcript drive.csv      # a bus log (icarus bus watch --raw)
icarus data obdlink --sample                                             # the identifiers and their sample answers
```

`btlog` and `buslog` read any kind of capture (the format is told by its first bytes), an adapter transcript in text
included. `--name SET` names the set (else it is named after the file), `--dry-run` writes no set (the transcript is still
written when asked for), `--replace` replaces a set of that name (the values I named in it stay), `--transcript -` prints
the CSV on stdout (and everything else on stderr, so the CSV can be redirected on its own). Captures up to 256 MiB are read.
Without `--make`, the make comes from a VIN in the capture when there is one (and the set takes its model year); with
neither, the set names no make, and the gates refuse every module of unknown kind (it could be the airbag module).

## Capturing an iPhone's Bluetooth on Linux

1. On the iPhone, install Apple's Bluetooth logging profile (from Apple's developer "Profiles and Logs" page; it is
   installed under Settings, General, VPN & Device Management, and expires after a few days). Restart the iPhone if the
   profile says to.
2. Connect the iPhone to the Linux computer with its cable and trust the computer (`usbmuxd` running, libimobiledevice
   installed: `idevice_id -l` lists the phone).
3. Start the log, then use the app on the vehicle (connect, open the data lists you want, let them run), then stop it
   with Ctrl+C:

   ```sh
   idevicebtlogger -f pcap obdlink.pcap     # or: idevicebtlogger obdlink.pklg (Apple PacketLogger, its default)
   ```

4. `icarus import btlog obdlink.pcap --make toyota --transcript obdlink.csv`.

To match values to names later, record the phone's screen at the same time (the iPhone's own screen recording). The
transcript's `clock_utc` column is the phone's clock (UTC) for each request, `time_s` the seconds since the log started.

## Capturing on the bus (any tool, any make)

A Y-splitter on the OBD port carries both: the other tool on one branch, an adapter on the laptop on the other, listening
only. `icarus bus watch --adapter /dev/ttyUSB0 --raw --seconds 600 > drive.log` (an OBDLink EX or another STN adapter
in monitor mode), or `candump -l can0` on a CAN interface. Then `icarus import buslog drive.log`. A `candump -l` log
holds the computer's clock: the transcript's `clock_utc` is that clock (UTC) for each request, and `time_s` counts from
the log's first frame. `icarus bus watch --raw` begins with a `# began:` line (the local time watching began); its
`time_s` counts from there and `clock_utc` stays empty.

Two things to know when reading a whole-bus log:
- **Times.** An adapter hands frames over in batches, over USB as over Bluetooth, and each frame gets the time its batch
  came: on my truck 16 to 25 ms at a time. The order is right; a gap or a rate under about 50 ms is the batch's, not the bus's.
  A watch shorter than a second holds only about half of what the bus sent in it.
- **Logs from before 2026-11-14** are cut short by a fault fixed that day: frames were dropped or shortened by their first
  byte. `icarus import buslog` says so when a log looks like one.

## What is kept (privacy)

A phone's Bluetooth log holds everything the phone sent and received over Bluetooth while it ran: headphones, the car's
hands-free, a watch. Icarus keeps only the OBD conversation:

- Only HCI ACL data is read. HCI commands and events, where Bluetooth addresses, device names and link keys travel, are
  skipped unread; no Bluetooth address, device name or key is written to any output.
- A channel is kept only when it is an adapter's conversation (one side sends the adapter's `>` prompt, the other side's
  lines are AT, ST and hex commands). Every other channel (audio, hands-free, contacts, messages) is dropped as it is found,
  never written or quoted; the output says only how many were dropped.
- Adapter commands (AT, ST) are followed for what they change (headers, request IDs) and counted, never written: their
  answers hold the adapter's serial number and the battery voltage.
- A VIN (or text like one: 17 or more characters a VIN may hold) is masked with `*` in the transcript and the set, unless
  `--keep-vin` is given: in answers (`22 F190`, `1A 90`, `09 02`) and in requests (a VIN written with `2E F190` or
  `3B 90`), also where it is split over several messages (`09 02` on K-line and J1850 gives it four bytes at a time).
  The whole field of a VIN's own identifier is masked whatever it holds; more is masked than need be rather than less. The VIN is used, unwritten, to pick the make and
  model year when `--make` is not given.
- A module's serial number is masked with `*` in the transcript and the set always, `--keep-vin` or not: the answers to
  `22 F18C` (UDS's ECU serial number; also in a read of several identifiers, everything after F18C) and `1A 89` (the
  supplier's serial number in KWP2000 as BMW uses it; other makes may keep something else there, and it is masked all
  the same), and a `2E F18C` write. No value needs it, and it tells one module, and so one vehicle, from every other.
- The capture file itself is never copied: the set records its file name and sha256 only.

A bus log holds only CAN frames; Icarus keeps the diagnostic ones (IDs 700-7FF, 29-bit 18DA/18DB, and where the log
shows them used for diagnostics BMW's 6F1 with its answers on 6xx and GM's 24x with their answers on 64x) and ignores
the rest.

The captures, transcripts and sets of a real vehicle stay outside this repository.

## What is imported, and what is only listed

| Seen | What happens |
| --- | --- |
| A data read (`22`, `21`) one module answered | a request in the set, one hex placeholder value over the shortest answer's bytes, up to 8 different answers as samples, marked unverified for every year |
| A `22` read of several identifiers at once (`22 1234 5678`) | one request per identifier, its answer (`62 1234 .. 5678 ..`) split at each identifier's echo: the split that fits every answer to that request and the lengths single reads of those identifiers gave (the one with the most identifiers in it); an answer that still splits more than one way is listed, not imported |
| A K-line or J1850 module (a header such as `81 10 F1`) | imported like a CAN one, the module known by its address (`10`, the header's target byte; `ids = "kline"`), with the protocol the capture set (`protocol`: `iso14230`, `iso9141`, `j1850pwm`, `j1850vpw`; none under automatic protocol) and the first header byte (`header_byte`: KWP2000's format byte, J1850's priority and type); `icarus obd data` does not reach K-line yet |
| Which K-line or J1850 headers count as "every module" | KWP2000: a format byte with its top two bits set (`C0`-`FF`) or target `33`; J1850 and ISO 9141-2: the first byte's addressing bit (`04`) clear, or target `6A`, so Ford's `C4 10 F5` (priority 6, to one module) is that module's; with no protocol known, any first byte of `C0` or above, and targets `33` and `6A` |
| The same, refused or unanswered every time | listed with the module's refusal code or the adapter's words (NO DATA) |
| An identity read (`1A`) | listed as "seen, not imported" (a module's identity is read in a later build) |
| A read of the VIN (`22 F190`) or of a module's serial number (`22 F18C`), alone or in a read of several | listed as "the VIN (identity): seen, not imported" or "the module's serial number (identity): ...": a set that read them would hand them whole to whatever reads the module's data (`icarus mcp`'s `module_data` among them), so module data never reads them, in any set |
| An answer longer than one value can cover (over 8191 bytes) | listed, the rest of the capture imported |
| A write, test, routine, clearing, security access, session or reset (`2E`, `2F`, `31`, `3B`, `14`, `27`, `10`, `11`...) | listed as "seen, not imported" |
| Standard OBD-II (`01`, `09`...) and anything sent to every module (`7DF`, BMW's `6F1` to `DF` or the E-series' `EF`, K-line's functional addresses `33` and `6A`) | listed as "seen, not imported" |
| An airbag or occupant module | identity only, as for every set (the vehicle gates of `icarus obd data` apply when the set is written and when it is used) |
| An immobilizer, smart-key, certification, power-source or steering-lock module (by an address a vehicle profile gives that kind, or its kind or name in the set) | identity only, the same way: none of its reads becomes a request in the set |
| A module behind a gateway that nothing names (Toyota's 750 and the like) | its reads are kept in its file but not sent, since it could be one of those: give the file a `kind` once you know what the module is (`icarus data SET --refused` lists them) |

Everything the gates of `icarus obd data` refuse (an answer ID used as a request ID, a second module on one request ID, a
module of unknown kind on a make without a named airbag module) is refused here too, with the reason. A set learned from a
capture is read-only data like any other: `icarus obd data` sends only its reads, paced. A module left with no request
after the gates gets no file in the set (it is listed with the reasons).

## Naming a value

1. Find the moment in the screen recording where the app shows the value, and the rows of the transcript at that time
   (`clock_utc`): the identifier whose answer bytes follow the value on the screen is the one.
2. Name it with `icarus data name`, one value per number on the screen: where it sits (`--byte`, from 0 after the
   identifier's echo; `--bit`, `--bits`, `--signed`) and how it scales (`--mul`, `--div`, `--add`, `--unit`). Without
   `--keep` the placeholder itself becomes the named value; with `--keep --id NEW_ID` it stays and the named value is
   added beside it (one answer, several values). A layout makes it a number unless `--kind text` or `--kind hex` says
   otherwise. The module file is checked as Icarus checks every module file and written back (nothing is written when
   it does not pass); the samples stay, and what each decodes to is shown:

   ```sh
   icarus data name obdlink 7E0 RAW_22_1234 --keep --id ECT --name "Coolant temperature" --byte 1 --bits 8 --add -40 --unit °C
   icarus data name obdlink 7E0 RAW_22_1234 --id MODE --name "Mode" --bits 8 --kind hex
   ```

   A value can also be written by hand in its module file in `~/.config/icarus/data/SET/` (for example `7E0.toml`:
   `name`, `byte`, `bits`, `mul`/`div`/`add`, `unit`), then checked with
   `icarus data check ~/.config/icarus/data/SET/7E0.toml --make toyota`.
3. `icarus data SET --sample` shows what each sample answer decodes to, and with three samples or more what kind of thing
   each byte is: constant, a counter, a few bits (the mask of those that changed) or analog. `icarus obd suggest --from
   obdlink.csv` compares the transcript's module answers with the standard values the app read in it (a byte or pair
   that follows one, or that J1979's own scaling turns into one), with no adapter; a pair it calls "low byte first" is
   named with `--bits 16 --low-byte-first`.
4. On the vehicle, `icarus obd data 7E0 --set SET --adapter A` reads it live; `icarus obd data --check 7E0 VALUE_ID` marks it
   as checked once it matched a gauge or the app.

## The formats Icarus reads

- **pcap**, link type 201 (Bluetooth HCI H4 with a 4-byte direction word: its lowest bit set when the phone received the
  packet) or 187 (plain H4; then the RFCOMM command/response bit tells the two sides apart). pcapng and Android's btsnoop
  are recognised and refused (`editcap -F pcap` converts pcapng).
- **Apple PacketLogger** (`.pklg`): records of a 4-byte length (of what follows it), 4-byte seconds, 4-byte microseconds,
  one type byte (02 ACL data the phone sent, 03 ACL data it received; commands, events, audio and notes are skipped) and
  the packet; big-endian, or little-endian told by the first record.
- Inside: HCI ACL fragments put back together into L2CAP packets per connection and direction (without directions, one
  packet open for each side, each fragment given to the one it fits by the side's own fragment size, what is left and
  the RFCOMM checksum; when both sides cut fragments of one size, a fragment that could be either's is read both ways
  until what follows tells, so the two sides' fragments may interleave); RFCOMM channels found from
  the L2CAP connection requests (PSM 3) and forgotten at their disconnection, each channel known by the ID its packets
  carry in each direction (the two sides choose their IDs apart, and reuse them: an SDP query and the RFCOMM channel after
  it often both get 0x40), or, for a channel opened before the log began, by RFCOMM frames whose checksums
  hold; RFCOMM data frames (UIH) with or without a credit byte; Apple's iAP2 link packets on an MFi accessory's channel
  (such as the OBDLink MX+ with an iPhone): both checksums checked, the external-accessory session's bytes taken out
  (sessions told by each packet's session byte; the control session, whose messages start `40 40`, left out whole, also
  a message of it split over several packets), a packet sent twice read once; Bluetooth LE adapters from ATT writes and
  notifications.
- **The adapter's language** (ELM327 and STN): commands end at a carriage return, answers at the `>` prompt; the settings
  that change requests and answers are followed once the adapter answered OK (`ATZ`/`ATD`/`ATWS`, `ATSP`/`ATTP` and
  `ATDPN`'s answer, `ATSH` with 3, 6 or 8 digits (6 under automatic protocol: 29-bit CAN when they start DA or DB,
  else K-line or J1850 header bytes such as `81 10 F1`) and `ATCP`, `ATCRA`/`ATAR`/`ATCF`+`ATCM` (3 or 8 digits; `ATCFC0/1`
  is flow control, not the filter), `ATCEA`, `ATH`, `ATCAF`,
  `ATS`, `ATD0/1`) and STN's one-shot `STPX H:..., D:..., R:...`; answers with and without headers, long answers as CAN
  frames or as the adapter's `0:`/`1:` lines, CAN formatting off with the app's own flow control, response pending
  (`7F xx 78`) skipped; an empty command repeats the last one.
- **Bus logs**: `icarus bus watch --raw` lines (`time  ID  bytes`, the watch's own words skipped) and `candump` (both its
  log format `(time) can0 ID#DATA` and its screen format). ISO-TP per sender, extended addressing told per ID by which
  way its frames make more whole messages (an ID that reads as well both ways, as sub-addresses 10-3F can, follows the ID
  it talks to), each request paired with its answer by service and echo (from the usual answer ID first, and behind a
  gateway with the request's address byte first: two modules behind 750 are told apart), within five seconds and among
  the last 64 requests still waiting (a log without times waits by count).

- **An adapter transcript in text**: the conversation as a terminal shows it. A line beginning with the adapter's
  prompt `>` holds the command typed there, and the lines after it, up to the next prompt, are the adapter's answer; a
  line beginning with `#` is a note, and blank lines are skipped. It is read by the same code as the adapter's language
  above, so `ATSH`, `ATCRA`, `ATCEA`, `ATH1` and the rest say where each request went. `icarus --record FILE` writes
  this form, and one is easily written by hand:

  ```text
  # a made-up module
  >ATH1
  OK
  >ATSH 7E0
  OK
  >22 12 34
  7E8 05 62 12 34 0B B8
  ```

## Playing a capture back

`--adapter replay:FILE` answers Icarus's requests from a capture in any of these forms (README, "Playing a capture
back"): each request by the module it went to and its bytes, in recorded order, starting over at the end, `NO DATA`
for what the capture does not hold. The privacy rules above hold with no way around them: the VIN and the modules'
serial numbers are masked as the file loads (there is no `--keep-vin` for a replay), adapter commands are followed and
never shown, and of a Bluetooth log only the adapter's conversation is read. "Response pending" (`7F xx 78`) is counted
with each request as it is read, and said again that many times before the answer. Text is read up to 32 MiB (a
Bluetooth log up to 256 MiB), a transcript up to a million commands, and a replay holds up to a million requests.

A session recorded with `--record FILE` is masked by the same rules, which cover the VIN and the serial numbers listed
under "What is kept" and nothing else: whatever else a module said (an odometer, an as-built block, a maker's own
serial identifier) is in the file. I treat one as private until I have read it.

## Known limitations

- A replay answers only requests the capture holds, byte for byte: several standard values asked in one request are
  not put together from answers to each asked alone, nor the other way around. Requests on K-line and J1850 are not
  replayed, and of a capture with both 11-bit and 29-bit requests only the width of its first one is. A request longer
  than one CAN frame is not asked of a replay, and BMW-style extended addressing is not replayed faithfully.
- A replayed answer that did not name its sender (a capture made with headers off) is given the ID the adapter listened
  to, else the module's usual answer ID, and for a request to every module the engine computer's (7E8, 18DAF110).
- Not yet tried on a real phone's log or a real bus log: the formats are read as their public descriptions give them, and
  tested on small files written for the tests.
- Bus logs: BMW's and GM's modules (requests on 6F1 with the module's address, and on 240-24F) are kept in the set with
  their reads, but `icarus obd data` does not reach BMW's gateway yet, and since neither make's built-in profile names an
  airbag module, a module of either gets its reads only once its file gives it a kind (`kind = "body"`).
- Modules on K-line, J1850 and 29-bit CAN are imported, but `icarus obd data` does not reach them yet.
- A Bluetooth capture that does not say who sent each packet (pcap link type 187): when the phone and the adapter cut
  their packets into fragments of the same size and both have one open, a fragment in the middle of a packet could be
  either side's. Icarus reads it both ways and keeps the reading that each packet's length, its RFCOMM header and its
  text bear out. When none of them tells (two packets of one length whose text gives no hint), the fragment goes to the
  side whose turn it is, which can be wrong, and the import's notes say how many times that happened. A capture with
  directions (link type 201, PacketLogger) never has this problem.


## Bus captures in other tools formats (ICA-247)

`icarus bus watch ... --save FILE.log` writes the frames as candump log lines and `--save FILE.asc` as Vector ASC; the extension picks the format (remote frames and extended IDs survive). The file is created before the watch starts (a name that cannot be written is refused at once, and an existing file is overwritten) and written when it ends, also when the adapter is lost partway. The interface is named in the file when it is a CAN interface, otherwise `adapter`. ASC times are seconds from the start and its header date is the Unix epoch's. A file holds 200,000 frames at most: a watch keeps the first ones and says how many were left out, and opening a bigger file is refused with the line where it passes the limit. The Bus page opens either format (up to 64 MiB, read off the UI thread; a bad line is refused with its number; candump's CAN FD lines and lines with a trailing flags field are not read) and saves the last watch or the file opened the same way. Remote frames in an opened file are kept for saving but not counted in the table or the load, and graphs follow a live watch only.

Bus load, frames a second and, on SocketCAN, the controller state and error counters show on the Bus page (ICA-248). The load is an upper bound: it assumes the worst-case bit stuffing (up to about a fifth over the real figure), and it counts data frames only, since SocketCAN does not hand over remote and error frames. With a DBC open, up to six decoded signals can be graphed over time (ICA-249); a series has a point per view (a few a second), not per frame, so a fast signal is sampled. All of it only reads.
