# EGR on an engine stand: what a factory computer expects outside its vehicle

A factory engine computer run on a stand (a diesel on a stand, say) is missing the vehicle around it. The "EGR stuff" that stops a test is usually the computer not getting something it expects, so it holds the EGR closed or sets a code. This list is what to give it first. It is also printed by `icarus obd egr --stand`.

Icarus reads and explains: `icarus obd egr --adapter A` shows commanded against actual EGR (PIDs 2C/2D, or 69 on newer diesels), the EGR temperature (6B), the computer's own EGR test results (Mode 06, MIDs 31-34) judged, and each stored EGR code in plain words with what it checks. The Live data page has the same as an EGR card. It reads only: Icarus builds no EGR delete, bypass or monitor suppression, and no EGR valve test. The goal here is a stand where the EGR works as designed.

## Power and the computer's own conditions

- A steady supply of the vehicle's voltage (12 V or 24 V) that holds up while the starter turns, an ignition-switched feed and the main relay as the vehicle wires them, and every ground to the computer and to the engine block. A sagging supply sets codes and can stop tests.
- The immobilizer: a computer taken from a vehicle expects its own key and immobilizer module as a set, and will not run the engine without them. Keep the set together (the maker's way). Icarus does not bypass an immobilizer.

## The other modules it listens to

- Messages the computer expects on the CAN bus from modules that are not on the stand: vehicle speed (the ABS or stability module), the transmission module, the instrument cluster, the body module and the gateway. A missing one sets U-codes and can limit torque or hold the engine in a limp mode, which keeps the EGR closed. Fit the modules, or feed the messages with a bus simulator.
- The bus wired with 120 ohm termination at both ends (about 60 ohms across the two wires with everything off).

## Sensors the EGR strategy reads

- Coolant temperature (EGR is held off until the engine is warm), intake air temperature, boost or manifold pressure, mass air flow, and barometric pressure, each present, plugged in and reading believable values.
- The EGR valve's position sensor, and the EGR temperature sensor (before or after the cooler, by engine): an unplugged sensor reads at an end of its range (this tool says so) and sets a circuit code that holds the monitor off.
- Exhaust-side sensors where the engine has them: exhaust pressure or the pressure difference across the particulate filter, exhaust temperature, and the oxygen or lambda sensor.
- Crankshaft and camshaft position, and the accelerator pedal (both tracks) with the brake and clutch switches in a state the computer accepts.

## Signals it expects from the driver and vehicle

- An accelerator pedal signal, so the computer sees light-load running: EGR is usually active only at part load, warm, and not at full throttle or often at idle. A bare idle on a stand may never open the valve.
- A vehicle speed, or a speed it accepts as stopped, and the brake and clutch switch states.

## EGR wiring and plumbing

- The valve's connector wired as on the vehicle (motor or solenoid drive, position feedback, supply and ground), and the intake throttle and the cooler's bypass flap actuator where the engine has them. An unplugged actuator sets a control circuit code.
- A vacuum-operated valve needs its vacuum supply (the engine-driven vacuum pump) and the electric vacuum solenoid that the computer drives, with the hoses connected.
- The EGR pipe from the exhaust to the intake whole and tight, the cooler clear and its coolant lines connected, and no leak between the valve and the intake.
- A pressure difference to move gas: EGR flows because exhaust pressure is higher than intake pressure. A free-flowing open exhaust and a no-load stand give little, so the computer sees insufficient flow even with a healthy valve. Some restriction after the turbine, and a load, give it something to work against.

## Reading it with Icarus

- icarus obd egr: commanded against actual, EGR temperature, the engine computer's own EGR test results and each EGR code explained. The EGR card on the Live data page shows the same. Nothing in it changes the engine.
- Read with the engine warm, running at a steady part load; read again after fixing one thing at a time. Clearing codes does not make the monitor pass: it must run and pass.

## What the limits in the tool mean

The "follows the command" and "close to its limit" judgments use my own rules of thumb (10 points between commanded and actual; the last tenth of a Mode 06 result's range), not a standard's limits. The engine computer's own monitor decides pass or fail. The PID 69 and 6B layouts are from memory of SAE J1979 and have been tried only on the simulated diesel (`--adapter sim:diesel`), not yet on a real engine.
