# LINAK DPG standing desk over BLE on Linux

Reverse-engineered notes for controlling a LINAK desk from Linux with BlueZ.
Written 2026-09-03 and updated 2026-09-16, against a LINAK `DESK 2055`.

This file is the specification of record for device behaviour in this repository.
Read it before you write or debug desk traffic. Do not infer a frame from the code.

Two conventions hold throughout.

`AA:BB:CC:DD:EE:FF` stands for your desk's Bluetooth address, and `AA_BB_CC_DD_EE_FF`
for the same address inside a BlueZ object path. Find yours with `bluetoothctl devices`.

Values marked **reference desk** were measured on one `DESK 2055`. The desk offset and
the handset memory positions differ between desks, so read them from the device instead
of copying the numbers here.

## The desk

| Field | Value | Source |
|---|---|---|
| Advertised name | `DESK 2055` | GAP `0x2a00` |
| Manufacturer | `LINAK A/S` | Device Information `0x2a29` |
| Model | `DPG` | Device Information `0x2a24` |
| Address | random, differs per desk | scan |

Manufacturer and model come from the standard Device Information service, `0x180a`, and
not from anything LINAK-specific. Read on 2026-09-08, `0x2a24` returned `44 50 47`,
which is ASCII `DPG`, and `0x2a29` returned `4c 49 4e 41 4b 20 41 2f 53`, which is
`LINAK A/S`.

`DPG` names two things in this note. It is the model string above, and it is the
request-reply protocol on service `99fa0010`. "The DPG channel" always means the second
one.

LINAK sells the matching handsets as DPG1B, DPG1C and DPG1M. They do not publish what
the three letters stand for. Their product page and the DPG1C data sheet write only
"DPG desk panel", so treat `DPG` as an opaque product name.

The desk advertises service UUID `99fa0001-338a-1024-8a49-009c0215f78a`.
That UUID identifies it as LINAK before you pair.

The model string is three characters and carries no version, so it does not tell a
DPG1B from a DPG1C. It still works as a second discovery filter behind the advertised
UUID, because it separates a desk from another LINAK product.

## Pairing

The desk advertises all the time, but it refuses to pair until the handset is in pairing
mode. Hold the Bluetooth button on the handset until the LED blinks, then pair inside
the window.

Without the button press, pairing fails like this:

```
Failed to pair: org.bluez.Error.ConnectionAttemptFailed
Failed to connect: org.bluez.Error.Failed le-connection-abort-by-local
```

The LE link comes up, then the desk drops it before GATT service discovery finishes.
Both errors mean the same thing: press the button on the handset.

Discovery and pairing must happen in one `bluetoothctl` session.
A separate session reports `Device ... not available`, because the scan cache does not
carry over.

```bash
{ echo "agent on"; echo "default-agent"; echo "scan le"; sleep 8
  echo "scan off"; echo "pair AA:BB:CC:DD:EE:FF"; sleep 25
  echo "quit"; } | bluetoothctl
```

`agent on` is not decoration. A D-Bus client must register an `org.bluez.Agent1` object
before it calls `Device1.Pair`, and `bluetoothctl` does that with `agent on`. The desk
pairs just works, and the kernel still asks user space to confirm such a pairing. BlueZ
rejects that confirmation when it finds no agent, so a bare `Pair` call fails. BlueZ
answers the confirmation itself for a bond the caller asked for, so the agent object
never sees a method call. It also prefers an agent owned by the caller over the default
agent, so a client can register its own and leave a desktop agent in place.

Read 2026-09-16 from the sources of the running stack, and not from a pairing run:
`net/bluetooth/smp.c:889` in Linux 6.12.93 sends the confirmation for just works, and
`src/device.c:7402` in BlueZ 5.84 needs an agent before it auto-accepts. Nothing bounds
the `Pair` call from the client side: zbus sets no method timeout, and dbus 1.14.10
defaults `reply_timeout` to never. The kernel drops the attempt after 30s,
`net/bluetooth/smp.c:58`.

A `Pair` call against a desk that is already bonded answers
`org.bluez.Error.AlreadyExists` and changes nothing. Read 2026-09-16 on the reference
desk with `gdbus call --system -d org.bluez -o <device path> -m org.bluez.Device1.Pair`.
So a pairing tool can run twice without a special case for the second run.

Measured 2026-09-16 with `linakctl pair`, which runs the same three steps over D-Bus:
scan, pair, trust. The whole command took 10.6s on a desk with the handset button held,
against 1.2s on a desk that was already bonded.

During a scan, BlueZ sets `RSSI` on the device object of each desk it hears. Read
2026-12-01 on the reference desk: no `RSSI` before an LE scan, and `-61` four seconds into
one. The desk was paired and connected, and it still reported `RSSI`. So the signal
strength picks the closest of several desks, and a desk with no `RSSI` is out of range.
Only one desk was in range, so the comparison between desks: did not verify.

A scan with a discovery filter on `99fa0001` does not hear a connected desk. Read
2026-12-01 on the reference desk, connected: over 6s, a scan with that filter set no
`RSSI`, and a scan with no filter set `-60`, `-66` and `-54`. So a client that compares
`RSSI` must scan without the UUID filter, and select desks by the `UUIDs` property of
each device object. Whether a desk that is not connected advertises `99fa0001`: did not
verify directly. A first `linakctl pair` with the filter found an unpaired desk, so it
advertises the UUID in that state.

Set `trust` on the device afterwards.

Trust does not hold the link open.
After four days idle the reference desk read `Connected: no` while still paired, bonded
and trusted. A `bluetoothctl connect` brought it back in 1.11s and needed no button
press.

## GATT map

BlueZ gives each remote device one D-Bus object, called the device object. For this desk
it is `/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF`. It carries the `org.bluez.Device1`
interface, which holds `Paired`, `Connected` and `ServicesResolved`, and the `Connect`
and `Disconnect` methods. Every service and characteristic path below is a child of it.

Handles are stable across reconnects, but re-derive them after a BlueZ upgrade.
The `serviceNNNN/charNNNN` names below are BlueZ handles, not device identifiers, so
treat them as an example and resolve your own from the UUIDs.

| Service | UUID | Role |
|---|---|---|
| `service000c` | `99fa0001` | Control |
| `service0012` | `99fa0010` | DPG (command and response) |
| `service001b` | `99fa0020` | Reference output (height, speed) |
| `service0016` | `0x180a` | Device Information (manufacturer, model) |
| `service0038` | `99fa0030` | Reference input (move-to) |

| Characteristic | UUID | Path | Flags |
|---|---|---|---|
| Control input | `99fa0002` | `service000c/char000d` | write, write-without-response |
| Error | `99fa0003` | `service000c/char000f` | read, notify |
| DPG | `99fa0011` | `service0012/char0013` | read, write, notify |
| Height and speed | `99fa0021` | `service001b/char001c` | read, notify |
| Move-to | `99fa0031` | `service0038/char0039` | write, write-without-response |
| Manufacturer name | `0x2a29` | `service0016/char0017` | read |
| Model number | `0x2a24` | `service0016/char0019` | read |

The reference services carry one channel per actuator, and the desk drives one column,
so only channel 1 of each holds anything. Read 2026-09-16, `99fa0022` to `99fa0028` all
returned `00 00 01 00`, `99fa0029` returned `01`, and `99fa002a` returned no bytes.
`99fa0032` to `99fa0034` are write-only, like `99fa0031`. No preset and no travel limit
lives in either service.

To build the map for your own desk, or to rebuild it after a firmware or stack change:

```bash
D=/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF
for p in $(busctl tree org.bluez | grep -oE "${D}/service[0-9a-f]+/char[0-9a-f]+" | sort -u); do
  u=$(gdbus call --system -d org.bluez -o "$p" \
        -m org.freedesktop.DBus.Properties.Get org.bluez.GattCharacteristic1 UUID \
      | grep -oE "[0-9a-f]{8}-[0-9a-f]{4}")
  echo "$u $p"
done
```

The script also lists GAP at `service0001` and `0x1801` at `service0008`. This tool uses
neither, so they carry no row above.

## The client-ID gate

This is the whole problem, and it costs hours if you do not know it.

**The desk accepts every movement write at the GATT layer and returns success, then does
nothing.** Movement stays dead until a 17-byte client ID is registered on the DPG
channel.

The response frame is `01 11 <flag> <16-byte ID>`.
Byte 3 is a registration flag.
`0x00` means no controller is registered and every movement write is dropped.
`0x01` means a controller is registered and movement works.

```
7f 86 00  ->  01 11 00 <16 bytes, contents vary>
                    ^^ flag 0x00, movement dropped

7f 86 00  ->  01 11 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f 10 11
                    ^^ flag 0x01, movement works
```

This note first read byte 3 as the first byte of the ID.
That reading was wrong, and an ID starting with `0x01` hides the error, because a
registered flag is also `0x01`.
A read on 2026-09-07 returned flag `0x00` with the previously written 16-byte tail
intact, so the two fields are separate.

**Read the flag before every movement write.**
It is the only cheap way to tell an authorised client from one whose writes the desk
drops.

Register like this. The 17 payload bytes are the client ID, and any value works.

```bash
DPG=/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF/service0012/char0013
gdbus call --system -d org.bluez -o $DPG \
  -m org.bluez.GattCharacteristic1.WriteValue \
  "[0x7f,0x86,0x80,0x01,0x02,0x03,0x04,0x05,0x06,0x07,0x08,0x09,0x0a,0x0b,0x0c,0x0d,0x0e,0x0f,0x10,0x11]" "{}"
```

### The flag survives a reconnect

Measured 2026-09-07.
The flag and the ID both survive a `bluetoothctl disconnect` and reconnect.
A move to a new target worked straight after the reconnect, with no registration step in
that connection. So registration is not a per-connection handshake.

The flag does decay over a longer gap.
After four days idle it read `0x00`, and 30 move writes over 8.2s produced no motion.
Registering again set it to `0x01`, and the same move then finished in under 1s.

The flag also survives a re-pair.
Measured 2026-09-16. The bond was removed with `Adapter1.RemoveDevice`, the desk was
paired again, and DPG 0x86 still read flag `0x01` with the same ID in it. So the ID
lives in the desk and not in the bond.

What clears the flag is not verified.
A desk power cycle, handset use, and the official app are the candidates.

### Handing over the slot

The write is reversible. Write a different ID to hand control to another client.
The official app writes its own ID, so expect the app and a script to fight over the
slot. What happens when the app takes the slot back is not verified.

## Frame formats

All from `linak_bt_desk`, then confirmed against a real desk.

**DPG read:** `7f <cmd> 00`, then read the same characteristic.
**DPG write:** `7f <cmd> 80` followed by the payload.

A DPG response is `01 <length> <payload...>`.
A first byte other than `0x01` means the command failed.
`<length>` counts the payload bytes that follow it, and it does not count itself or the
first byte. So the whole frame is `<length> + 2` bytes long.

The payload starts with one byte of its own before any value. On `0x86` that byte is the
registration flag. On `0x81` it reads `0x01`, and its meaning there is not verified.

| DPG cmd | Name | Frame on the reference desk | Decoded |
|---|---|---|---|
| `0x08` | product info | `20 21 04 15 83 17` | not decoded |
| `0x0a` | get setup | varies | not decoded |
| `0x80` | capabilities | `fc 01` | not decoded |
| `0x81` | desk offset | `01 03 01 9c 18` | base 630.0mm |
| `0x86` | user ID | `01 11 <flag> <16 bytes>` | client ID slot |
| `0x89` | memory position 1 | `01 07 01 79 04 9e d8 75 01` | 1145 |
| `0x8a` | memory position 2 | `01 07 01 a3 0b ce c5 70 01` | 2979 |
| `0x8b` | memory position 3 | `01 07 01 f9 13 8e d2 71 01` | 5113 |
| `0x8c` | memory position 4 | `01 07 01 88 16 8b 01 72 01` | 5768 |

The `0x81` frame was read from the desk on 2026-09-08. Earlier revisions of this table
recorded `01 9c 18` for it, which is the payload without the length byte, so a parser
written from that row reads the offset from the wrong two bytes.

The four memory rows were re-read on 2026-09-16, and the same correction applies to
them. Earlier revisions recorded `01 79 04` for `0x89`, which is the first byte, then
the payload length read as a position byte. The payload length is 7, not 3, so the
position sits at offset 3 and not at offset 1.

**Control input** to `99fa0002`, two bytes:

| Bytes | Action |
|---|---|
| `47 00` | up |
| `46 00` | down |
| `ff 00` | stop |
| `fe 00` | wake |

Repeat the up or down command every 200ms.
The desk applies a safety stop if the stream breaks.

**Move-to** writes the target to `99fa0031` as a little-endian `uint16`, repeated every
200ms. Stop when the reported position equals the target, or when the reported speed
reaches zero.

A target far above the travel sends the desk to the bottom stop. Measured 2026-12-01 on
the reference desk, from position 1145: targets 65535 (`ff ff`) and 32767 (`ff 7f`) both
drove the desk down at speed -6208 to position 0, in about 5.6s. Target 6600 drove it up.
See "Reading height". Where between 6601 and 32767 the desk turns down: did not verify.
So a client that wants the top must not write a large number.

The desk ignores a target near its current position. It accepts the write and reports
speed 0, so a client sees no error. Measured 2026-09-16 on the reference desk, over one
sweep in each direction near position 2700.

| Distance from the current position | Result |
|---|---|
| 2, 5, 8 and 10 units | never moved |
| 12 units | moved up, did not move down |
| 15 and 20 units | always moved |

A small target is not repeatable. One run moved 10 units up from position 2700, and
another moved 3 units up from 2702. A later run at position 2900 ignored five targets
from 2 to 10 units. Every target of 15 units or more moved the desk, so a client that
needs the desk to act must ask for 15 units, which is 1.5mm.

## Reading height

`99fa0021` returns four bytes: position as little-endian `uint16`, then speed as
little-endian `int16`. A move down reads a negative speed. Read 2026-12-01: `63874` as
`uint16`, which is `-1662`.

```bash
POS=/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF/service001b/char001c
gdbus call --system -d org.bluez -o $POS -m org.bluez.GattCharacteristic1.ReadValue "{}"
# ([byte 0xa3, 0x0b, 0x00, 0x00],)  ->  position 2979, speed 0
```

The desk offset is the height of the desk's lowest mechanical position above the floor.
The desk reports position as travel above that stop, so position reads 0 at the bottom
and carries no information about how high the desk stands. Absolute height needs both
numbers.

The offset is a stored calibration figure, and not something the desk measures. So it is
per-desk, and a wrong offset shifts every reading by a constant. Whether the LINAK app
can rewrite it: did not verify.

Units are tenths of a millimetre above the lowest mechanical position.
Absolute height is position plus the desk offset from DPG `0x81`.

On the reference desk the offset is 6300, so 630.0mm, and position 2979 is 927.9mm.
Read DPG `0x81` rather than copying 6300.
The 630.0mm is not checked against a tape measure.

The characteristic supports `notify`, so height can be streamed during a move instead of
polled.

**The desk exposes no minimum or maximum height.**
Every readable characteristic was read and neither value is there.
The travel range comes from a sweep with the handset.

Measured 2026-09-16 on the reference desk. The handset was held to each stop, then
`linakctl height` read the position.

| Stop | Position | Absolute height |
|---|---|---|
| Bottom | 0 | 6300, so 630.0mm |
| Top | 6405 | 12705, so 1270.5mm |

On 2026-12-01 the handset top stop read 6410, so it varies by a few units between runs.

Travel is 640.5mm. The bottom stop reads position 0, which confirms that position is
travel above the lowest mechanical position. The bottom reading also confirms the 6300
offset from DPG `0x81`, because absolute height at position 0 is the offset itself.

These are the limits the handset reaches. A direct write to `99fa0031` moves past the top
one, then the desk drives down by itself. Measured 2026-12-01 on the reference desk, over
three runs of `gdbus` writes of target 6600 every 200ms. The desk rose at speed 6208,
passed 6405, turned to a negative speed, and stopped. It hit no obstacle, and nobody
touched the handset.

| Run | Start | Peak | Last reading before the reversal | End |
|---|---|---|---|---|
| 1 | 1145 | 6529 or more | not logged | 6142 |
| 2 | 2979 | 6523 | 6521 | 6141 |
| 3 | 1145 | 6532 | 6496 | 6143 |

Run 1 logged one reading in five, so its real peak can lie above 6529. Runs 2 and 3
logged every reading. So the desk goes about 12mm past the handset top stop, then backs
off about 38mm, and the end position repeats to within 1 unit. Why it reverses: did not
verify. The candidates are a mechanical end stop that trips the collision detection, and
a top limit the controller enforces after an overshoot. Whether other desks stop at
other positions: did not verify.

A move to 6142 works. Measured 2026-12-01 with `linakctl move 12442` from position 2979:
150 readings rose without one drop, and the desk stopped at 6142 in 10.6s. So `linakctl
calibrate` writes target 6600 and stores where the desk stops as the limit of that desk, and
`linakctl` sends no target above that limit, from `move <n>` or from a slot.

## Presets

DPG `0x89` to `0x8c` hold the four handset memory positions. They are per-desk.
Read 2026-09-16 on the reference desk.

| Preset | DPG cmd | Raw | Absolute |
|---|---|---|---|
| Memory 1 | `0x89` | 1145 | 744.5mm |
| Memory 2 | `0x8a` | 2979 | 927.9mm |
| Memory 3 | `0x8b` | 5113 | 1141.3mm |
| Memory 4 | `0x8c` | 5768 | 1206.8mm |

A memory reply is `01 07 01 <position little-endian u16> <4 bytes>`, so the payload is
7 bytes and the position sits at offset 3. The leading `01` of the payload is the extra
first byte that every DPG payload carries, and its meaning here is not verified.

The desk holds four slots and no more. `0x8d` and `0x8e` both replied with the single
byte `0b`, which is not a DPG frame, so neither names a fifth slot.

The trailing 4 bytes are not decoded, and a client never sends them. The desk writes
them itself on every store, so a write that carries them has them overwritten. See
"Writing a preset" below.

As read from the handset-set slots they were `9e d8 75 01`, `ce c5 70 01`,
`8e d2 71 01` and `8b 01 72 01`, with `0x01` last in all four. A store from this tool
put `df a7 41 06` in memory 3, and a second store five seconds later put `f0 a7 41 06`,
so the low byte counts up with time. Read as a little-endian u32 the handset values give
around 24.2 to 24.5 million and the desk values give around 104.9 million, so the two
writers do not share one time base. The unit and the epoch are not decoded.

### Recall needs no new command

Moving to a preset needs nothing beyond what this note already carries. Read the slot,
then write its position to `99fa0031` the same way as any other target.

Verified 2026-09-16. The desk sat at position 3000, and `linakctl move 9279`, which is
memory 2 plus the offset, finished in 1.4s and reported position 2979.

### Writing a preset

A store is `7f <cmd> 80 01 <position little-endian u16>`, where `<cmd>` is the same
`0x89` to `0x8c` that reads the slot. The payload is 3 bytes, and not the 7 the matching
read returns.

Verified 2026-09-16 on memory 3, `0x8b`. The slot held 5113. A store of 5000 read back
as `01 07 01 88 13 f0 a7 41 06`, so the position took the new value. A store of 5113 put
the original position back.

The desk owns the trailing 4 bytes. A store that carried the slot's own 4 bytes verbatim
read back with different ones, so the desk writes them and ignores what the client
sends. This is why the write payload is shorter than the read payload.

The leading `01` of the payload is copied from the read frame. Whether the desk needs it,
and whether it names the slot: did not verify.

A store does not move the desk, and it does not take the current position. The client
chooses the value. So `linakctl` must read the height first to store where the desk
stands.

## Latency

Measured 2026-09-07 on `hci0`, with the desk already paired, bonded and trusted.

| Step | Time |
|---|---|
| `bluetoothctl connect` from a down link | 1.11 s |
| The DPG registration sequence | 3.35 s |
| One `ReadValue` on `99fa0021` | 117 ms |
| `gdbus` start plus a local D-Bus property read | 5 ms |
| A shell client printing height with two `gdbus` reads | 240 to 340 ms |
| `linakctl height`, one property read and one GATT read | 118 ms |
| From the first move write until the position changes | 1.3 s |

The 1.3s start delay was measured on 2026-09-16, over one 183mm move traced at 420ms
intervals. Speed rose over three readings to 6208, held, then dropped to 0 as the desk
arrived. The whole move took 5.5s, and `linakctl move --preset 2` took 6.97s.

A client that ends a move on a run of speed-0 readings must tolerate that 1.3s. A still
reading means two different things, and one counter cannot carry both. Before the desk
moves it means the desk has not started. After the desk moves it means the desk stopped.

`linakctl` gives the start 4s, and it ends a moving desk on 5 still readings. So a target
the desk ignores costs the full 4s before it reports. Measured 2026-09-16, a target 5
units away returned in 4.56s, and a 183mm move returned in 6.78s.

The process start costs about 5ms of the 117ms read.
The other 112ms is radio time, set by the BLE connection interval.
No amount of process reuse removes it.

A resident process that holds the link removes the 1.11s connect.
It does not remove the 112ms per read.
To cut the read cost, subscribe to `99fa0021` with `notify` and serve the last value from
memory.

Measured 2026-09-16, over three runs from a down link.
`org.bluez.Device1.Connect` returns in 1.09 to 1.21s, and `ServicesResolved` still reads
false at that moment. It turns true 1.11 to 1.17s later. So the first read waits about
2.3s, and the second half of that wait is GATT service discovery.

## Debugging notes

- `gdbus` beats driving `bluetoothctl` from a pipe. The interactive tool needs a `menu gatt` step, drops output, and swallows errors.
- `gdbus` prints a byte array as `([byte 0x01, 0x02],)` for multi-byte values but as `(b'\001',)` for some short ones. Parse both forms.
- A successful `WriteValue` returns `()`. That tells you nothing about whether the desk acted.
- To prove the read path is live, move the desk with the handset and re-read `99fa0021`. If the number changes, the link is fine and the problem is authorisation.
- Passing `{'type': <'command'>}` to `WriteValue` forces write-without-response. It made no difference.
- `StartNotify` from a one-shot `gdbus call` does not stick. BlueZ drops the subscription when the calling process exits, and `Notifying` reads `false` straight after. To hold a subscription, keep one process on the bus.
- Straight after a `bluetoothctl connect`, the characteristic object paths do not exist yet, and a call on one fails with `org.freedesktop.DBus.Error.UnknownObject`. BlueZ creates them when GATT service discovery finishes. `Connected: yes` does not mean the paths are there. Wait for `ServicesResolved: true` on the device object.
- A shell client that parses `gdbus` output with `grep` and `read` yields position 0 when the read fails, because the variables stay empty and the arithmetic gives 0. Treat a raw position of 0 as no reading unless the link is up and the desk really sits at the bottom stop. Check `Connected` on the device object before you trust a read.

## Not answered

- Capabilities byte `fc 01`. Not decoded.
- The unit and the epoch of the trailing 4 bytes of a memory reply, DPG `0x89` to `0x8c`.
- Whether the leading `01` of a memory store payload is needed, and what it names.
- Product info `20 21 04 15 83 17`. Not decoded.
- What clears the registration flag in DPG `0x86`. It survives a reconnect, and it read `0x00` after four days idle.
- How long an idle link stays up. It held for 20 minutes under light polling.
- Whether the official LINAK app reclaims the client-ID slot and kills script control.
- Whether the handset needs the pairing button again after a BlueZ restart.

## Sources

- https://www.linak.com/products/controls/dpg - the DPG product page. It does not expand the three letters.
- https://cdn.linak.com/-/media/files/data-sheet-source/en/control-dpg1c-data-sheet-eng.pdf - DPG1C data sheet. It does not expand them either.
- https://github.com/anetczuk/linak_bt_desk - frame formats and the client-ID step. The `_connect` method in `linak_dpg_bt/linak_device.py` is the sequence worth copying.
- https://github.com/anetczuk/LinakDeskApp - GUI on top of the above. Moves the desk, so it is the reference for what works.
- https://github.com/anson-vandoren/linak-desk-spec - notes from decompiling the Android app. Weaker on the authorisation step.
- https://github.com/Laeborg/hass-linak-dpg - Home Assistant integration. Reads height, but movement is unimplemented. Useful as a signal that the client-ID gate stops people.
