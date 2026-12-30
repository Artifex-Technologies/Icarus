# Sarina and other assistants

What an assistant may ask Icarus, and what it never gets. Back to the [README](../README.md).

## Sarina (or another assistant)

`icarus mcp` is a Model Context Protocol server on stdin/stdout with seven read-only tools: `explain_code` (what a code
means, where to start, the parts), `vehicle_check` (identity, check-engine light, readiness, whether the codes were cleared recently, codes explained,
freeze frame, current values, on-board test results; the VIN's last 6 characters, its serial number, hidden unless `show_vin` is true),
`vehicle_modules` (every module's failed codes; a module that lists only codes it can set says "no trouble codes (N it
can set, none failed)"), `module_data` (each module's own values; never the VIN or a module's serial
number, which no set reads), `learning_sessions` (what Icarus saved while watching another tool, the VIN and serial numbers
masked), `drive_logs` (recorded drives summarized) and `tires_gears`. What a tool says may go on to a model in the cloud,
so no tool gives the whole VIN unless asked for it, nor any module's serial number. Nothing that clears
codes, runs a test or writes is offered to a model; a test fails if a tool with such a name appears. Nothing from an
immobilizer, smart-key or certification module reaches a model either: `vehicle_modules` does not ask them, `module_data`
sends them no data request, and a learning session never holds their messages. The adapter comes from `--adapter`
(`icarus mcp --adapter can:can0`), else `ICARUS_ADAPTER` in the server's environment (`sim` for the simulated vehicle),
else the one the window remembers. A Linux CAN interface works for `vehicle_check`, `vehicle_modules` and
`module_data`, with two limits: no battery voltage is given (a CAN interface has none to read), and `vehicle_modules`
reaches only the modules on that interface's bus (not Ford's medium-speed CAN, the K-line or J1850). The other four tools
read no vehicle. An SLCAN adapter is refused (it only listens); a J2534 cable and a DoIP vehicle are the command line's
for now. For Sarina, a definition file of its own:

```json
{"mcpServers": {"icarus": {"command": "/home/me/.local/bin/icarus", "args": ["mcp"],
  "env": {"ICARUS_ADAPTER": "bt:AA:BB:CC:DD:EE:FF"}, "read_only": true, "timeout_seconds": 120}}}
```

named by `SARINA_MCP_FILE` when Sarina should have it (in `~/.sarina/mcp.json` Sarina's nightly evals would see the five
tools too).
