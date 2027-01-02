# Contracts

What other projects may rely on from Icarus, and what it uses from them. One section per contract.

## Provided by Icarus

### `icarus mcp` (a Model Context Protocol server)

stdin/stdout, seven read-only tools: `explain_code`, `vehicle_check`, `vehicle_modules`, `module_data`, `learning_sessions`,
`drive_logs`, `tires_gears`.
`vehicle_modules` gives each module's codes that failed (UDS status with a failure bit; every KWP2000 code); a module that
lists only codes it can set, none failed, is one line, "`<ID> <name>`: no trouble codes (N it can set, none failed).", and
one with failed codes and others ends with "and N more it can set, none failed.".
`vehicle_check` gives the VIN with its last 6 characters (the serial number) as `******` unless it is called with
`show_vin: true`. No tool gives a module's serial number: `learning_sessions` gives sessions with the VIN and serial
numbers masked (bytes as `2A`, the line marked `[VIN masked]` or `[serial number masked]`), and `module_data` never reads
`22 F190` or `22 F18C`.
Nothing that clears codes, runs a test or writes is offered to a model; a test fails if a tool with such a name appears.
Nothing of a bench ECM is offered either (ICA-194): no tool runs the bench check or reads its baselines, and a test fails
if a tool's name or description mentions the bench.
Nothing of a whole-ECU backup is offered either (ICA-156): no tool lists, shows, exports or reads a backup, and there is no
read-memory tool, so no flash dump, EEPROM or immobilizer area and no VIN kept with one reaches a model (a test fails if a
tool's name or description mentions a backup, a vault, an EEPROM or a memory read, or if this file stops saying a whole-ECU backup is offered to none).
Nothing of the identifier sweep is offered either (ICA-126): `icarus obd discover` and `icarus obd find` are started by me at
the command line, and no tool starts, resumes or describes one; `icarus mcp` may read only what a sweep left (a module-data set
of unnamed values), and a test fails if a tool's name or description speaks of discovering or sweeping.
Nothing of an ECM swap or the recovery ladder is offered either (ICA-195, ICA-196): no tool runs `icarus ecu swap` or `icarus
ecu recover`, reads their records, or gives a model B2799, any immobilizer status or Toyota's registration steps, so none of
it reaches an assistant or Norn (a test fails if a tool's name or description mentions a swap, a recovery, B2799 or the
immobilizer, or if this file stops saying an ECM swap check and the recovery ladder are offered to none).
Nothing from an immobilizer, smart-key or certification module reaches a model: `vehicle_modules` does not ask them,
`module_data` sends them no data request, and a learning session never holds their messages. The
adapter comes from `--adapter` (`icarus mcp --adapter can:can0`, ICA-67), else `ICARUS_ADAPTER` in the server's
environment (`sim` for the simulated vehicle): an OBD adapter or a Linux CAN interface; `ICARUS_READ_ONLY=1` there
holds the session's Read-Only floor as for any command. The definition file for an
assistant and the tools in full: [ASSISTANTS.md](ASSISTANTS.md).
Used by: Sarina (through a definition file named by `SARINA_MCP_FILE`, opt-in).

No flash or restore tool is offered either (ICA-157): nothing that writes a module's memory, writes a calibration, restores a
backup or recovers an ECU is an `icarus mcp` tool, and no tool names or describes one. The simulator-only write path
(`crates/icarus-obd/src/flash.rs`) is built only for tests or with the non-default `flash-sim` feature, which the `icarus-git`
recipe never turns on, so the installed build holds no transfer code at all (a test fails if a tool's name or description
mentions a flash or a restore, or if this file stops saying so).

### The build for packages

`cargo build --release -p icarus -p icarus-app` gives `icarus` (the command) and `icarus-app` (the window); `cargo test
--workspace` must pass with no vehicle, adapter or network, and with HOME pointed at a scratch folder. `packaging/` holds the
desktop entry, the icons, the udev rule `70-icarus-tuners.rules` (the person at the seat may open the listed tuners and
cables) and the user service `icarus-record.service` (`icarus record --auto`; installed to `/usr/lib/systemd/user/`, never
enabled by the package: I turn it on with `systemctl --user enable --now icarus-record`). `VERSION` is Icarus's own version. Used by: Labyrinth OS's `icarus-git` recipe (and through it Agora's catalog).

### Vehicle profiles (`crates/icarus-obd/vehicles/*.toml`, `~/.config/icarus/vehicles/`)

One TOML file per make (module addresses, quirks, `[codes]`, `[[test]]`, `[[setting]]`, `[[service]]`), picked by the VIN; a user file of the
same name replaces a built-in one. Addresses from public sources carry `checked = false` until seen on a vehicle. A
`[[module]]`'s `tx`/`rx` are 11-bit CAN IDs (up to `0x7FF`) or 29-bit ones written with all eight digits (`0x18DA30F1`,
answered from `0x18DAF130` unless `rx` is given); `[[range]]` (`from`, `to`, `answer_offset`, `name`) names up to 64
11-bit request IDs a scan asks, each answered `answer_offset` higher. A `[[module]]`'s optional `kind` says what it is;
`"immobilizer"`, `"smart-key"`, `"certification"`, `"power-source"` and `"steering-lock"` fence it by address (identity reads only; no test, setting, routine
or clear; nothing learned from it), and an entry of any profile aimed at it is left out when the profiles load. A
`[[setting]]`'s optional `mask` (as long as its values) names its bits of an identifier other settings share; a change,
its read-back and its undo touch only those. A `[[setting]]` has `values` (named byte values) or, since ICA-186,
`number = { bytes, min, max, scale, unit }` (an unsigned big-endian number in that unit, within the mask when it has one),
never both and never neither; a file with both or neither is refused. A numeric `[[setting]]` is taken only in the
built-in profiles and in a user's `MAKE.more`: in a user's `MAKE.toml` it is left out, with a message naming `MAKE.more`,
since an older Icarus would refuse the whole file for it (and lose the key modules it fences). `[bus]` names IDs the modules send unasked, by
their hex ID (three digits, or eight for 29-bit): `"0AA" = "wheel speeds"`; the Bus page shows them, with each module's
request and answer IDs, in its "what" column (a user file adds to the built-in table).
A profile's `[[answered]]` (`model`, `modules`: request IDs) names the addresses seen answering on one model: they show as
checked on that model only (by its name in the garage, else its VIN), and everything else stays as it is.

A built-in profile's `[[listed]]` (`tx`, `ext`, `name`, `models`, `source`) is what a public list says is at an address on
some models (ICA-292): `icarus obd module` and a refusal show it as listed, no scan asks it, and it opens no gate.
A `[[test]]`, `[[setting]]` or `[[service]]` for a module behind a gateway has `ext`, its address byte (`module = 0x750`,
`ext = 0x40`; ICA-274, ICA-275). It goes in `MAKE.more`, not `MAKE.toml`, since an older Icarus refuses a whole
file for the field; what it sends carries the byte, only to a module the make's profile names there. The change log names
such a module `750.40`, a line an older Icarus skips.
Every `[[module]]`, `[[test]]`, `[[setting]]` and `[[service]]` may carry `source` (where it came from: a document, a URL
pinned to a version, or "learned by watching another tool on DATE, session FILE"). A `[codes]` entry is a meaning as text,
or a table or a list of tables with `meaning` and optional `years` (`[[from, to]]`), `models`, `engines` and `source`; of
several, the vehicle's own is taken, and a limited one never fits a vehicle whose year, model or engine is not known.
Files without these fields load as before; an unknown field is refused. A built-in `[[module]]` may carry `same_as`
(the request ID of the module it is, answering at another address), counted once when the modules' VINs are compared.
Only the built-in profiles carry these fields in
place: for a user's `MAKE.toml` they go in `MAKE.more` beside it (`[[source]]` with `of`, `name` or `tx`/`ext`, and
`source`; `[codes]`; since ICA-186, `[[setting]]` entries, numeric ones among them), which an older Icarus never reads,
so `MAKE.toml` stays one it reads.
Used by: Icarus itself, and anyone writing down a module found on a vehicle.

## Used by Icarus (provided elsewhere)

| Contract | Provider | Used here by |
| --- | --- | --- |
| The `yggdrasil-ui` crate (git dependency pinned to a commit; the pin has eframe/egui 0.38, so `icarus-app` is on eframe 0.38 with Yggdrasil's feature list: no `system_fonts`, no `sctk-adwaita`) | Yggdrasil | `crates/icarus-app` (the window's look) |
| `labyrinth-ask-sarina` (a read-only question, answer on stdout) and `sarina` present | Labyrinth OS / Sarina | the Learning page's suggestions (`crates/icarus-obd/src/learning.rs`), optional |
| Limbo's guests (Windows-only tuner software under Wine) | Limbo | [INTERFACES.md](INTERFACES.md) |
| NHTSA's public vPIC and recalls services (asked first) | NHTSA | the VIN look-up and recalls |
