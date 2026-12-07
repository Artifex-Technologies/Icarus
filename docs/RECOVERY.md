# Recovery ladder (ICA-196)

What I do when an engine computer (ECU) is left in a bad state, rung by rung, and what each rung needs. It starts at
prevention and goes up only when the rung below did not bring the ECU back. `icarus ecu recover` is a read-only advisor
that names the next rung from what the ECU answers; it performs none of them. Every rung above 0 is my act, in Toyota's
tool or in an outside tool, with Icarus checking before and after where ICA-157 says so.

Nothing here is a secret, and nothing in it comes from a real vehicle: part numbers, bulletins and procedures only.

## The rungs

| Rung | What | What it needs |
|------|------|---------------|
| 0 | **Prevention** | Before any write: a verified whole backup in the vault (ICA-156), a steady supply (13.5 V held, never below 11.8 V or above 16.0 V, T-SB-0134-16), a wired adapter, the gates of ICA-155. A spare of the same part number on the bench for every first. |
| 1 | **An OBD retry, or Toyota's reflash with Techstream** (T-SB-0134-16) | The supply held with a charger; Techstream. For an ECU that answers tester present only (a programming-only state after an interrupted reflash) the reflash is run again; for a dropped link, read again first. |
| 2 | **A restore of the ECU's own backup** | A verified whole backup of this very ECU, and the tool that made it: the restore is my act in that tool, checked before and after by ICA-157 (identity matched to the ECU, read back and compared). |
| 3 | **Bench boot mode through BOOT** | Outside tools only: PCMflash 49; BitBox reads only (it writes nothing); Autotuner advertises Gen2 bench recovery, which is vendor-listed and untested here. Needs the ECU out of the truck on a harness with a BOOT wire, and ICA-161 closed. BOOT is released afterwards (a BOOT left asserted keeps the ECU in boot mode, not running). |
| 4 | **Board level** | None known for Gen2. If rung 3 does not bring the ECU back, this rung does not exist for me; go to rung 5. |
| 5 | **Replacement** | By Toyota's route: the VIN written with Techstream, the ECU communication ID registered per TIS, B2799 cleared. Needs the truck's registered keys (Procedure F: start with a registered key, engine running more than 3 s). Or ICA-157's restore (b), once it is proven. |

## What is never done, at any rung

- A donor's image or EEPROM onto the truck.
- The truck's backup into another vehicle.
- Decoding or editing immobilizer or key data. The EEPROM and immobilizer area is kept byte for byte and never shown.
- Anything that starts the truck without its registered keys, bypasses the immobilizer or virginizes an ECU.
- Creating a pairing or registering keys from scratch: that stays Toyota's (Techstream, TIS).
- Using reverse-engineered immobilizer security.

## What the advisor looks at

`icarus ecu recover --adapter A [--swap LABEL] [--where bench] [--boot asserted|released] [--backup VAULT-LABEL] [--bench-tried yes]`
asks only what `icarus ecu swap` asks (tester present, the VIN, the calibration IDs, the codes; the bench check's
allow-list and nothing that changes an ECU), compares it with the record `icarus ecu swap before` kept, and names the
rung:

| The ECU | Next rung |
|---------|-----------|
| answers with the identity expected, no immobilizer code | 0 (nothing to recover; codes are for diagnosis) |
| answers tester present only (programming-only), as after an interrupted write at block N or a supply sag | 1 (Toyota's reflash, supply first) |
| the link to the adapter dropped, so its state is not known | 1 (restore the link, read again) |
| silent in the truck | 1 (an OBD retry: ignition, supply, fuses), then 3 if it stays silent |
| silent on the bench | 3 (read again through BOOT; release BOOT first if it is asserted) |
| silent on the bench after rung 3 was tried | 4 (none known), then 5 |
| runs, but a calibration ID differs from the truck's, with a verified backup | 2 |
| runs, but a calibration ID differs, with no verified backup | 5 (no write on a guess) |
| runs with another VIN (or none), or reports B2799 after a swap (an `after` record kept under `--swap LABEL`) | 5 (Toyota's route) |
| runs with the identity expected (the truck's own) and stores B2799, no swap record | 0 (a diagnosis note: the code is read for diagnosis, not recovered from) |

A request that times out (no prompt from the adapter) counts as a dropped link only when the adapter then does not answer its
own voltage read; otherwise the ECU is taken as silent. An ECM that gives calibration IDs but a blank VIN, where the truck's
VIN is expected, is not the truck's (another VIN).

Interrupted writes at block N and a link drop during a write are covered by ICA-157's recovery tests; this document cites
them and does not repeat them.

## Rehearsals

The simulated bench ECM (`sim:bench:fault=...`, `simecu.rs`) can be left in each state a failed task leaves a real one in,
and each rehearsal runs the ladder to a recovered ECU whose identity matches:

| `fault=` | The state | What brings it back | Rung named |
|----------|-----------|---------------------|-----------|
| `sag` | a supply that sagged below 11.8 V during a reflash: tester present only | the supply back, then Toyota's reflash again (refused while the supply is low) | 1 |
| `interrupted-read` | a bench read cut short: not running | the main flash read again | 3 |
| `eeprom` | an EEPROM task: runs as another calibration | the main flash read again | 2 (with a verified backup) |
| `boot` | BOOT left asserted: silent | BOOT released and the ECU powered up again | 3 |

An act that does not fit the state (a reflash for a BOOT left asserted) is refused by the simulator. The bench rungs on
the real spare run in M9 (ICA-22's done-when); nothing here touches hardware.

## After a replacement

`icarus ecu swap before` records the installed ECM first (calibration IDs and CVNs, the VIN masked, the label's part
number, a photo's path, the codes of every module and B2799, a warning if no verified whole backup is in the vault), and
checks the replacement: its label number in the same hardware family (an inference from Toyota's reflash bulletins,
T-SB-0077-16 and T-SB-0062-18 for the 2016-2017 automatics 89661-04K50 to 04K55, and T-SB-0043-20 for the 6MT's
04K60 to 04K64, until bench identity reads confirm it), a bench baseline of it, and its calibration IDs against Toyota's
published ones. `icarus ecu swap after` reads again and lists what Toyota's steps leave: "VIN differs: Toyota VIN write
needed", "B2799: Toyota registration needed". Icarus performs none of them. The records are kept outside the repository
(`~/Documents/Icarus/Swaps`).
