# Battery and charging

What the battery and the alternator do at rest, while starting and while running. Back to the [README](../README.md).

## Battery and charging

`icarus obd charging --battery agm` (or the Battery and charging card): the voltage the engine computer sees for about 20
seconds, judged for the battery fitted. Engine running: whether the alternator charges it well (an AGM wants about
14.4-14.8 V to finish a charge; under 13 V is not charging, over about 14.8 V overcharges). Engine off after sitting: about
how charged it is. A vehicle with battery management (BMW, VW/Audi, Mercedes, many newer Fords and Rams) also stores the
battery type, set by "battery registration": a per-make configuration change for later.

The verdict says where its voltage came from: "Measured by the engine computer (PID 42)", or, where the vehicle does not
offer that value, "Measured by the adapter at the OBD port (ATRV)". An adapter's own reading can be off (a clone's by
about 1.5 V), so a verdict from it that is not good, or would be another within 0.3 V, says to check with a multimeter
on the battery before acting on it.

A cranking test: `icarus obd charging --crank --battery agm [--maker-min 9.6] [--seconds 30]`, or Start the test in the
same card. With the engine off for 2 seconds (it checks engine speed and takes the median of the voltage meanwhile as
the resting voltage), it tells me to start the engine, then reads only the battery voltage (the adapter's ATRV, or a
J2534 cable's battery reading) as fast as the adapter answers until the voltage reaches the charging level (13.2 V for
an AGM, 13.0 V for a flooded battery) or 30 seconds pass. Icarus sends nothing to start the engine. It reports the lowest
reading, the drop from resting and how many reads a second the adapter gave, judged by the battery maker's lowest
cranking voltage when I give it, else by rules of thumb for a 12 V battery near 70 °F: under 9.6 V weak, 9.6 to 10 V
borderline, 10 V or more healthy. A starter pulls any battery down more than a volt, so an engine that started with a
smaller dip is "not caught" (the adapter was too slow to see the bottom), never healthy; a dip read at fewer than 4
reads a second (counted through the dip, not the whole wait) is "too slow to judge", and one with a read unanswered in
it is "not caught" (an adapter that stops answering under the starter's load suggests a deep dip; a read missed just
before the first low reading counts, one followed by a reading at rest does not), unless it is weak anyway. The test is refused while a recording is on (the window's Record drive, or another program's), since it reads
the voltage as fast as the adapter answers. The engine counts as started on two readings in a row at
the charging level and at least 0.2 V above resting (more than ATRV's 0.1 V step). No start within the time ends the
test with nothing judged. A key off that answers CAN ERROR or UNABLE TO CONNECT counts as no answer (the engine off); a
resting voltage at the charging level with the key on is the battery's surface charge, and the test asks me to wait or
to switch the headlights on for a minute first. On the command line, the VIN is read (09 02) before the test, so the
result can be kept under the vehicle. Each result goes into `cranking.toml` in the vehicle's folder (written whole with the
folder locked); none for the simulated vehicle, a replayed capture, a blank VIN or a guest session.

Before a write, the battery is the adapter's reading at that moment. Changing a setting and running a service routine
are refused under 12.0 V, and when the adapter cannot measure it. From 12.0 V to under 12.4 V they go ahead with a note
that a charger on the battery is safer (and that a multimeter settles a reading that close); at 12.4 V or more nothing
is said. The note comes before the yes: on the command line before the prompt, in the window in the confirmation (the
battery is measured as the confirmation opens). It is words only: it refuses nothing and lets nothing through, and the
write measures again and decides by itself.
