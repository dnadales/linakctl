# linakctl

Command line control for a Linak standing desk over Bluetooth Low Energy.

Device behaviour lives in `linak-ble-protocol.md`, which is the specification of record
for the desk. It defines `DPG` and every frame this tool writes.

## Development shell

```bash
nix develop
```

The shell gives you `cargo`, `rustc`, `clippy`, `rustfmt`, and `rust-analyzer`.
These tools are not on the system PATH, so run every `cargo` command inside the shell.

## Run

Inside the development shell:

```bash
linakctl
```

`linakctl` in the shell is a wrapper over `cargo run`, so it rebuilds the working tree first.
To run the release build without the shell:

```bash
nix run .
```

## Commands

One row per command. This table is the prose half of the command contract.
The executable half lives in `tests/smoke.rs`.

| Command | Arguments | Output | Exit |
|---|---|---|---|
| `height` | | `<raw> raw, <absolute> tenths mm absolute` on stdout | 0 |
| `pair` | | `paired <address>` on stdout | 0 |
| `--help` | | usage on stdout | 0 |
| (none) | | usage on stderr | 2 |
| anything else | | `error: unknown command '<name>', run 'linakctl --help'` on stderr | 2 |

Exit codes: 0 success, 2 wrong invocation, 4 the desk could not be reached.

Starting `bluetoothd` stays with the user, because it needs privilege `linakctl` does
not have.

Every error on stderr names the next action.

`height` brings the link up itself when the desk is paired but not connected. It then
waits for BlueZ to finish GATT service discovery, because the characteristic paths do not
exist before that. Both steps cost about a second each, so the first call after an idle
desk is slow and every later call is fast. `linak-ble-protocol.md`, "Latency", carries the
measured times. A desk that was never paired needs `linakctl pair` first, and `height` names
that command.

`pair` stores the address of the desk it paired in `$XDG_STATE_HOME/linakctl/current`,
which defaults to `~/.local/state/linakctl/current`. Every other command uses that desk,
and only while it is paired. BlueZ lists more desks than that one: after a scan, the desks
in range that this machine never paired, and at a hot desk, the desks you paired on other
days. `linakctl` then resolves every D-Bus path from the UUID table in
`linak-ble-protocol.md`, "GATT map". So the code carries no desk address and no BlueZ
handle, and a BlueZ upgrade does not break it. `height` reads
the desk offset over the DPG channel on every call, so the absolute height is right on
any desk.

`pair` covers the first run, so a new desk needs no `bluetoothctl`. It registers a
pairing agent on the system bus, because BlueZ rejects a pairing confirmation when no
agent is registered. It then scans for the LINAK service UUID, pairs the desk with the
strongest signal, and marks it trusted. In an office the scan hears more than one desk,
and the closest is the one whose handset you hold. The scan runs 2s after the first desk
answers, so that every desk in range reports a signal. Holding the Bluetooth button on the handset stays with the
user, because that part is physical. The command prints that instruction before it scans.
A second run against a desk that is already paired exits 0 and only sets `Trusted`.
See `linak-ble-protocol.md`, "Pairing".

`cargo test` covers the exit codes, the height decode, the offset decode, and the choice
of desk. It does not talk to a desk.
To check `height` against real hardware, run it in the development shell and compare
the reading against the handset display.
`pair` carries no automated test, because it needs an unpaired desk and a button press.
To check it, remove the bond with `bluetoothctl remove <address>`, then run `linakctl
pair`.

## Checks

```bash
nix flake check
```

This builds the app, runs the tests, then runs `cargo clippy -- -D warnings` and `cargo fmt --check`.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.

This project is not affiliated with or endorsed by LINAK A/S.
LINAK is a trademark of LINAK A/S.
