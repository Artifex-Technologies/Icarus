# Icarus: notes for Claude Code

## What this is

Icarus is an all-in-one vehicle tool in Rust for Linux: trouble codes and live data from every module (OBD-II, UDS,
KWP2000), actuator tests and module settings with safeguards, a CAN bus view, and tuning files (TunerPro XDF maps, diffs,
edits with checksums). A Cargo workspace: `crates/icarus-core` (images, definitions, formulas, XDF, module data),
`crates/icarus-obd` (adapters, the ELM327/STN language, OBD-II, UDS, the simulated vehicle), `crates/icarus` (the command),
`crates/icarus-app` (the window). What it is built to do and the rules it follows: [docs/DESIGN.md](docs/DESIGN.md).

## Build and test

```sh
systemd-run --user --scope -q -p MemoryMax=8G -p MemorySwapMax=0 env CARGO_BUILD_JOBS=4 nice -n 19 cargo test --workspace
systemd-run --user --scope -q -p MemoryMax=8G -p MemorySwapMax=0 env CARGO_BUILD_JOBS=4 nice -n 19 cargo build --release
cargo fmt --all --check     # the whole workspace is in rustfmt's default style (since 2026-11-21): keep it so
```

`cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check` must pass; no test needs a vehicle, an adapter or a network (the simulated vehicle in
`crates/icarus-obd/src/sim.rs` stands in). Trying the CLI on `sim` writes reports and the action log into the real home: run
it with HOME/XDG_STATE_HOME pointed at a scratch folder. There is no CI workflow in this repository; Labyrinth OS's
`icarus-git` recipe runs the tests when it builds the package.

## Rules

- **Privacy and vehicles.** Before pushing, check the diff names no host name, network address, SSID, MAC or Bluetooth
  address, and **no VIN, ECU image, calibration or log from a real vehicle** (they stay outside the repository; `.gitignore`
  keeps `*.bin` and `/private` out). The repository is public, which is why nothing from a real vehicle may ever be committed.
  Write docs in the first person as the owner, and "Sarina", not "her".
- Work lands through pull requests: one per finished item, on a branch named after its ID, merged with a merge commit once CI is green (`gh pr merge --merge --delete-branch`); small doc fixes may go straight to main. Stage files by explicit path; `git pull --rebase` first.
- **Clean-room:** the reference projects (LibreTune, FoxTune, ZedSuite, Denso ECU Toolkit, ecutools, HyperTuner: GPL; Atlas:
  proprietary) are for ideas and file formats only, never code. Third-party definition files and ECU images are never
  committed; tests use small files written for them.
- **Writes.** Icarus is meant to do more than read (my decision, 2026-11-08): actuator tests, clearing codes, changing a
  module's settings, coding and flashing all belong in it. Each kind of write has its own module and allow-list (actuator
  tests in `crates/icarus-obd/src/actuator.rs`, clearing in `clear.rs`, settings in `settings.rs`, service routines in
  `service.rs`) and the same safeguards (each calls `lock::writes_allowed`, and the adapter link refuses changes to a
  Read-Only vehicle underneath):
  the value or image there before is read and kept first, with a way back; only what was learned on my own vehicle or
  verified for it (no guessed IDs in a real vehicle's profile: an unverified ID could drive something else); conditions
  (parked, engine off where it matters, voltage held up); wired for anything that writes memory; the airbag modules never.
  A new kind of write is built that way, not left out. Flashing and coding wait for the conditions in docs/DESIGN.md
  ("Never brick a module", "Writing a module (flash): the conditions"), built and tested on a bench ECU first.
- Disassembling ECU firmware happens in Limbo, as for any binary.
- Nothing that clears, tests or writes is ever offered through `icarus mcp`.

## Contracts

- What Icarus provides (`icarus mcp`, the build Labyrinth OS packages, vehicle profiles) and what it uses (yggdrasil-ui,
  Sarina's question command, Limbo, NHTSA): [docs/CONTRACTS.md](docs/CONTRACTS.md).

## Open work

docs/plans/BACKLOG.md and docs/plans/LOG.md (private; ask the owner).

## Know-how

- Icarus is packaged as `icarus-git` (the recipe is in Labyrinth_OS `packages/pkgbuilds/icarus-git`, with the store's copy in
  `profile/airootfs/usr/share/labyrinth/pkgbuilds`), published in Labyrinth's `[labyrinth]` package repository and listed in
  Agora's catalog, so it updates through Agora and pacman like the other apps.
- Adapters: `sim`, `bt:MAC[#channel]`, `ble:MAC[#unconfirmed]` (LE-only adapters, `ble.rs`, ICA-187; tests use its scripted peripheral), `/dev/ttyUSB0[@baud]`, `tcp:HOST:PORT`, `can:can0` (SocketCAN, `canlink`'s own
  ISO-TP; tests use `canlink::SimBus`), `slcan:/dev/ttyACM0[@baud][#bitrate]` (bus watching only, listen-only `L`, never
  `O`; tests use `slcan::recorded::Session`), `openport[:/dev/ttyACM0]` (a Tactrix OpenPort 2.0 J2534 cable, `openport.rs`
  under `passthru::PassThruLink`; tests use its stand-in `Cable`), `mongoose:/dev/ttyACM0` (a Drewtech Mongoose Pro,
  `mongoose.rs`: raw CAN, so `canlink::CanLink` over it; its stand-in `Cable` sits on `SimBus`), `sim:j2534`,
  `replay:FILE` (a capture played back, `replay.rs`: VINs masked, nothing written, nothing kept as a vehicle's; the
  file stays outside the repository, and `--record` refuses to write one inside a git working tree) and `sim:replay=FILE` (the simulated vehicle on a drive recording), `sim:bench[:OPTION,...]` (a bench engine computer,
  `simecu.rs`: reads only, nothing kept as a vehicle's), `doip:HOST[:PORT][#TARGET]` (a vehicle over Ethernet,
  ISO 13400-2, `doip.rs`, read-only; tests use its simulated entity `doip::sim::Entity` on 127.0.0.1); `--record FILE`
  writes a session `replay:` plays back; `ICARUS_ADAPTER` sets a default.
- Shared repositories are references only, whatever their license: they show what is missing and how a device or format
  works; nothing is copied from them (no code, no data), and docs/REFERENCES.md credits what was learned from each. One
  exception, my choice (2026-11-27): OBDex's CC0 trouble-code texts stay bundled (crates/icarus-obd/data/obdex). Any other
  bundled data needs my decision the same way.
- `crates/icarus-obd/src/flash.rs` (ICA-157) is the write path, simulator only: it compiles for tests or the non-default
  `flash-sim` feature, never in the installed build, and refuses every real link and family. Never enable the feature in the
  recipe, and never add an entry that reaches it from the command, the window or `icarus mcp`. The virtual bench's
  programming ECU (`progecu.rs`, ICA-151) is under the same rule.
- `crates/icarus-obd/src/uds.rs` lets only reading services out; each write lives in its own module behind its allow-list.
- `crates/icarus-obd/src/discover.rs` (ICA-125) asks a module what it has (`09 00`, `19 0A`, `22 F180-F1FF`, the `21` bit
  maps of a make that keeps them) through a default-deny allow-list of its own (`discover::allowed`, the link
  `Allowed`, which also holds a call to the one module it was vetted for): reads only, paced, and only of a module that
  is known (the make's profile names its address, or the vehicle's module-data set gives it a kind) and outside the
  kinds kept to identity (`Vehicle::kept_to_identity`). A read added there must be one `lock::changes_vehicle` already
  counts as a read.
- Interfaces and tuners with Windows-only software, and how Icarus reaches them: [docs/INTERFACES.md](docs/INTERFACES.md).
