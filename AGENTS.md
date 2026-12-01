# Desk controller

Rules for anyone who changes this repository, human or LLM agent.
Keep it under a dozen rules. If it grows, move a rule into a check, or drop it.

## Checks

`nix flake check` builds the app, runs `cargo test`, and runs clippy and `cargo fmt --check`.
Run it before you report a change as done. Do not report a change as done on inspection alone.

## Rules

Each rule shows one violating example and its fix.

### 1. Hardware facts live in the protocol note

Device behaviour lives in `linak-ble-protocol.md`, at the root of this repository.
Read it before you write or debug device traffic. Do not infer a frame from the code.
Any constant that comes from the device carries a reference back to the note.

```bash
# BAD:
OFFSET=6300

# GOOD: desk offset, DPG 0x81. See linak-ble-protocol.md.
OFFSET=6300
```

### 2. An error message names the next action

The desk fails silently, so every message the user reads must state what to do.

```
BAD:  error: write failed
GOOD: error: no client ID registered, run 'linakctl auth' first
```

### 3. A shell under test runs in the VM

Never start a GNOME Shell on the host, in any form, headless included.
One leaked an orphan `ibus-daemon` that took 13.1 GB and one core in 10 minutes.
See `gnome-shell-panel.md`, "The development loop".

```bash
# BAD:
dbus-run-session -- gnome-shell --wayland --headless --virtual-monitor 1280x800

# GOOD:
nix run .#devvm
```

### 4. A pull request says how much an LLM wrote

The author reads every line before asking for review, and says so.
A reviewer reads LLM output with that in mind.

```
BAD:  Fixes the stop button.
GOOD: Fixes the stop button. LLM use: most of the diff. I read every line and ran 'nix flake check'.
```
