use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const USAGE: &str = "usage: linakctl <command>\n\ncommands:\n  height             print the desk height\n  pair               pair the desk in front of you and make it the desk linakctl uses\n  move <n>           move the desk to <n> tenths mm absolute\n  move --preset <n>  move the desk to handset memory slot <n>, 1 to 4\n  presets            print the handset memory slots\n  calibrate          store the travel limit of the desk, which moves it to its top\n  set-preset <n>     store the current height in handset memory slot <n>\n";

// The UUIDs the desk advertises. BlueZ re-derives its object paths after an upgrade, so
// linakctl resolves the paths from these. See linak-ble-protocol.md, "GATT map".
const DESK_UUID: &str = "99fa0001-338a-1024-8a49-009c0215f78a";
const HEIGHT_UUID: &str = "99fa0021-338a-1024-8a49-009c0215f78a";
const DPG_UUID: &str = "99fa0011-338a-1024-8a49-009c0215f78a";
const MOVE_UUID: &str = "99fa0031-338a-1024-8a49-009c0215f78a";

/// One desk, with every path resolved and the offset read.
struct Desk {
    conn: Connection,
    height: String,
    dpg: String,
    move_to: String,
    offset: u32,
    address: String,
}

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
        Some("--help") => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some("height") => height(),
        Some("move") => move_to(),
        Some("presets") => presets(),
        Some("set-preset") => set_preset(),
        Some("pair") => pair(),
        Some("calibrate") => calibrate(),
        Some(other) => {
            eprintln!("error: unknown command '{other}', run 'linakctl --help'");
            ExitCode::from(2)
        }
    }
}

fn height() -> ExitCode {
    let desk = match desk() {
        Ok(desk) => desk,
        Err(code) => return code,
    };

    let value = match read_char(&desk.conn, &desk.height) {
        Ok(value) => value,
        Err(err) => {
            return fail(&format!(
                "height read failed ({err}), run 'linakctl height' again, which connects the desk when the link is down"
            ))
        }
    };

    report(&value, desk.offset)
}

/// Prints one height line.
fn report(value: &[u8], offset: u32) -> ExitCode {
    match format_height(value, offset) {
        Some(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        None => fail(&format!(
            "the desk returned {} bytes of height, expected at least 2, run 'linakctl height' again, and record that reply in linak-ble-protocol.md if it repeats",
            value.len()
        )),
    }
}

/// What `move` was asked for. The slot is resolved against the desk, so it cannot
/// become a position until the link is up.
enum Target {
    Absolute(u32),
    Preset(u8),
}

/// Moves the desk to an absolute height in tenths of a millimetre, or to a preset.
/// The argument is parsed before the link comes up, so a wrong one costs no connection.
fn move_to() -> ExitCode {
    let mut arguments = std::env::args().skip(2);
    let target = match arguments.next().as_deref() {
        Some("--preset") => match arguments.next().as_deref().and_then(preset_cmd) {
            Some(cmd) => Target::Preset(cmd),
            None => return bad_slot(),
        },
        Some(absolute) => match absolute.parse::<u32>() {
            Ok(absolute) => Target::Absolute(absolute),
            Err(_) => return bad_target(),
        },
        None => return bad_target(),
    };

    let desk = match desk() {
        Ok(desk) => desk,
        Err(code) => return code,
    };
    let limit = match travel_limit(&desk) {
        Ok(limit) => limit,
        Err(code) => return code,
    };

    let (target, absolute) = match target {
        Target::Absolute(absolute) => match raw_target(absolute, desk.offset, limit) {
            Some(target) => (target, absolute),
            None => {
                return fail(&format!(
                    "target {absolute} is outside {} to {}, run 'linakctl height' to read the current height",
                    desk.offset,
                    desk.offset + u32::from(limit)
                ))
            }
        },
        // The handset stores a slot up to its own top stop, which lies above the limit.
        Target::Preset(cmd) => match read_preset(&desk, cmd) {
            Ok(raw) if raw <= limit => (raw, u32::from(raw) + desk.offset),
            Ok(raw) => {
                let slot = cmd - PRESET_CMDS[0] + 1;
                return fail(&format!(
                    "preset {slot} holds {raw} raw, above the top limit {limit} raw, park the desk lower and run 'linakctl set-preset {slot}'"
                ));
            }
            Err(code) => return code,
        },
    };

    if let Err(err) = register(&desk) {
        return fail(&format!(
            "cannot register a client ID with the desk ({err}), run 'linakctl move {absolute}' again"
        ));
    }

    match run_move(&desk, target) {
        Ok(Move::Stopped(value)) => report(&value, desk.offset),
        // A desk that drops every write reads the same as one that has arrived. Only the
        // distance left tells them apart.
        Ok(Move::NeverMoved(value)) => match raw_position(&value) {
            Some(position) if position.abs_diff(target) >= MIN_MOVE => fail(&format!(
                "the desk accepted the writes and did not move towards {absolute}, check that nothing blocks it, then run 'linakctl move {absolute}' again"
            )),
            _ => report(&value, desk.offset),
        },
        Ok(Move::Timeout) => fail(&format!(
            "the desk did not reach {absolute} in {MOVE_TIMEOUT:?}, run 'linakctl height' to read where it stopped"
        )),
        Err(err) => fail(&format!(
            "the move failed ({err}), run 'linakctl height' to read where the desk stopped"
        )),
    }
}

fn bad_target() -> ExitCode {
    eprintln!("error: move needs a target in tenths mm absolute, run 'linakctl height' to read the current one");
    ExitCode::from(2)
}

fn bad_slot() -> ExitCode {
    eprintln!("error: a preset slot is a number from 1 to 4, run 'linakctl presets' to read them");
    ExitCode::from(2)
}

/// Prints one line per handset memory slot.
fn presets() -> ExitCode {
    let desk = match desk() {
        Ok(desk) => desk,
        Err(code) => return code,
    };

    for (slot, cmd) in PRESET_CMDS.iter().enumerate() {
        match read_preset(&desk, *cmd) {
            Ok(raw) => println!("{} {}", slot + 1, format_position(raw, desk.offset)),
            Err(code) => return code,
        }
    }
    ExitCode::SUCCESS
}

/// Stores the current height in one handset memory slot. The desk answers success on a
/// store it dropped, the same as it does on a movement write, so this reads the slot
/// back and compares. See linak-ble-protocol.md, "The client-ID gate".
fn set_preset() -> ExitCode {
    let Some(cmd) = std::env::args().nth(2).as_deref().and_then(preset_cmd) else {
        return bad_slot();
    };

    let desk = match desk() {
        Ok(desk) => desk,
        Err(code) => return code,
    };

    let raw = match read_char(&desk.conn, &desk.height).as_deref().map(raw_position) {
        Ok(Some(raw)) => raw,
        Ok(None) => return fail(
            "the desk returned a height too short to hold a position, run 'linakctl height' to read it again",
        ),
        Err(err) => return fail(&format!(
            "height read failed ({err}), run 'linakctl height' again, which connects the desk when the link is down"
        )),
    };

    // A slot above the limit is one that `move --preset` refuses.
    let limit = match travel_limit(&desk) {
        Ok(limit) => limit,
        Err(code) => return code,
    };
    if raw > limit {
        let slot = cmd - PRESET_CMDS[0] + 1;
        return fail(&format!(
            "the desk stands at {raw} raw, above the top limit {limit} raw, park the desk lower and run 'linakctl set-preset {slot}' again"
        ));
    }

    // Whether a store needs a registered client ID: did not verify. Registering is one
    // read when the desk already holds an ID, so this pays for the certainty.
    if let Err(err) = register(&desk) {
        return fail(&format!(
            "cannot register a client ID with the desk ({err}), run 'linakctl set-preset' again"
        ));
    }

    if let Err(err) = write_char(&desk.conn, &desk.dpg, &store_frame(cmd, raw)) {
        return fail(&format!(
            "the store failed ({err}), run 'linakctl presets' to read what the slots hold"
        ));
    }

    match read_preset(&desk, cmd) {
        Ok(stored) if stored == raw => {
            println!("{}", format_position(stored, desk.offset));
            ExitCode::SUCCESS
        }
        Ok(stored) => fail(&format!(
            "the desk accepted the store and the slot still holds {stored}, not {raw}, run 'linakctl presets' to read every slot"
        )),
        Err(code) => code,
    }
}

/// Stores the travel limit of the desk. The desk exposes no limit, and a target above its
/// top makes it run up, reverse and stop, so this writes such a target and stores where
/// the desk stops. See linak-ble-protocol.md, "Reading height".
fn calibrate() -> ExitCode {
    let desk = match desk() {
        Ok(desk) => desk,
        Err(code) => return code,
    };

    println!("the desk will rise to its top, then drive down a little and stop");
    println!("clear the space above it, then press Enter");
    let mut line = String::new();
    if !matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0) {
        eprintln!("error: calibrate moves the desk only after a press of Enter, run 'linakctl calibrate' in a terminal");
        return ExitCode::from(2);
    }

    if let Err(err) = register(&desk) {
        return fail(&format!(
            "cannot register a client ID with the desk ({err}), run 'linakctl calibrate' again"
        ));
    }

    let value = match run_move(&desk, PROBE_TARGET) {
        Ok(Move::Stopped(value)) => value,
        Ok(Move::NeverMoved(_)) => return fail(
            "the desk accepted the writes and did not move, check that nothing blocks it, then run 'linakctl calibrate' again",
        ),
        Ok(Move::Timeout) => return fail(&format!(
            "the desk did not stop in {MOVE_TIMEOUT:?}, run 'linakctl height' to read where it stopped, then run 'linakctl calibrate' again"
        )),
        Err(err) => return fail(&format!(
            "the move failed ({err}), run 'linakctl height' to read where the desk stopped, then run 'linakctl calibrate' again"
        )),
    };

    let Some(end) = raw_position(&value) else {
        return fail("the desk returned a height too short to hold a position, run 'linakctl calibrate' again");
    };
    let Some(limit) = probe_limit(end) else {
        return fail(&format!(
            "the desk stopped at {end} raw, which is not a top linakctl can use, park the desk lower and run 'linakctl calibrate' again, and open an issue at https://github.com/dnadales/linakctl/issues if it repeats"
        ));
    };

    if let Err(err) = write_state(&desk.address, &limit.to_string()) {
        return fail(&format!(
            "{err}, make that directory writable, then run 'linakctl calibrate' again"
        ));
    }
    println!("travel limit {}", format_position(limit, desk.offset));
    ExitCode::SUCCESS
}

/// The state file that holds the address of the desk linakctl uses. Every other state
/// file is named after a desk address and holds that desk's travel limit.
const CURRENT: &str = "current";

/// `$XDG_STATE_HOME/linakctl`, or `~/.local/state/linakctl`. The XDG spec ignores a
/// relative `XDG_STATE_HOME`, so this does too.
fn state_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(base.join("linakctl"))
}

/// The trimmed content of one state file, or `None` when it does not exist.
fn read_state(name: &str) -> Option<String> {
    let text = std::fs::read_to_string(state_dir()?.join(name)).ok()?;
    Some(text.trim().to_string())
}

/// Writes one state file. The error names the path, so the message can name the fix.
fn write_state(name: &str, value: &str) -> Result<(), String> {
    let dir = state_dir().ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(name), format!("{value}\n")))
        .map_err(|err| format!("cannot write {} ({err})", dir.join(name).display()))
}

/// The travel limit that `calibrate` stored for this desk.
fn travel_limit(desk: &Desk) -> Result<u16, ExitCode> {
    read_state(&desk.address)
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| {
            fail(&format!(
                "no travel limit is stored for desk {}, run 'linakctl calibrate'",
                desk.address
            ))
        })
}

/// The D-Bus path this process serves its pairing agent at, and the capability it
/// claims. NoInputNoOutput keeps the desk on just-works pairing, which asks for no PIN.
/// See linak-ble-protocol.md, "Pairing".
const AGENT_PATH: &str = "/linakctl/agent";
const AGENT_CAPABILITY: &str = "NoInputNoOutput";

/// The pairing agent BlueZ looks up before it answers a pairing confirmation. BlueZ
/// answers that confirmation itself for a bond this process asked for, so these methods
/// do not run on the desk's just-works path. The object exists so that the lookup finds
/// one. A method left out here answers UnknownMethod, which fails a desk that wants a
/// PIN instead of leaving it to hang. See linak-ble-protocol.md, "Pairing".
struct Agent;

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn request_confirmation(&self, _device: OwnedObjectPath, _passkey: u32) {}
    fn request_authorization(&self, _device: OwnedObjectPath) {}
    fn cancel(&self) {}
    fn release(&self) {}
}

/// How long to scan before giving up. The recipe in the note scans 8s, and the desk
/// advertises all the time, so the handset button does not gate this wait.
/// See linak-ble-protocol.md, "Pairing".
const SCAN_TIMEOUT: Duration = Duration::from_secs(8);

/// How often to list the BlueZ objects while the scan runs. One listing carried 88
/// objects and 34kB on the reference machine, so this is far slower than the property
/// poll in `wait_for_services`.
const SCAN_POLL: Duration = Duration::from_millis(500);

/// How long the scan runs after the first desk answers, so that every desk in range
/// reports an RSSI before `loudest_desk` compares them. How long a desk takes to report
/// its first RSSI: did not verify. See linak-ble-protocol.md, "Pairing".
const SCAN_SETTLE: Duration = Duration::from_secs(2);

/// Pairs a desk this machine has never paired, so a first run needs no `bluetoothctl`.
fn pair() -> ExitCode {
    match run_pair() {
        Ok(address) => {
            println!("paired {address}");
            ExitCode::SUCCESS
        }
        Err(code) => code,
    }
}

/// The pairing flow. `ExitCode` carries no `?`, so the flow sits here and `pair` prints.
/// An argument after `pair` is ignored, as it is by every other command.
fn run_pair() -> Result<String, ExitCode> {
    println!("hold the Bluetooth button on the handset until the LED blinks");

    let conn = Connection::system().map_err(|err| {
        fail(&format!(
            "cannot reach the system D-Bus bus ({err}), check that bluetoothd runs"
        ))
    })?;

    // BlueZ rejects a pairing confirmation when no agent is registered, so this comes
    // before the Pair call. See linak-ble-protocol.md, "Pairing".
    register_agent(&conn).map_err(|err| {
        fail(&format!(
            "cannot register a pairing agent with bluetoothd ({err}), check that it runs with 'systemctl status bluetooth', then run 'linakctl pair' again"
        ))
    })?;

    let objects = managed_objects(&conn).map_err(|err| {
        fail(&format!(
            "cannot ask bluetoothd for the adapter ({err}), check that it runs with 'systemctl status bluetooth'"
        ))
    })?;

    let adapter = find_adapter(&objects).ok_or_else(|| {
        fail("BlueZ exports no Bluetooth adapter, check the adapter with 'bluetoothctl show'")
    })?;

    let (device, address) = match scan_for_desk(&conn, &adapter) {
        Ok(Some(desk)) => desk,
        Ok(None) => {
            return Err(fail(&format!(
                "no LINAK desk answered in {SCAN_TIMEOUT:?}, hold the Bluetooth button on the handset until the LED blinks, then run 'linakctl pair' again"
            )))
        }
        Err(err) => {
            return Err(fail(&format!(
                "cannot scan for the desk ({err}), check that the adapter is powered with 'bluetoothctl show', then run 'linakctl pair' again"
            )))
        }
    };

    pair_desk(&conn, &device).map_err(|err| {
        fail(&format!(
            "pairing desk {address} failed ({err}), hold the Bluetooth button on the handset until the LED blinks, then run 'linakctl pair' again"
        ))
    })?;

    set_trusted(&conn, &device).map_err(|err| {
        fail(&format!(
            "desk {address} is paired and not trusted ({err}), run 'linakctl pair' again"
        ))
    })?;

    write_state(CURRENT, &address).map_err(|err| {
        fail(&format!(
            "desk {address} is paired, and {err}, so linakctl does not know to use it, make that directory writable, then run 'linakctl pair' again"
        ))
    })?;

    Ok(address)
}

/// Serves the agent and registers it with BlueZ. The registration dies with the process,
/// so nothing unregisters it. It is not made the default agent, because BlueZ prefers an
/// agent owned by the caller, which leaves a desktop agent on the same bus in place.
fn register_agent(conn: &Connection) -> zbus::Result<()> {
    conn.object_server().at(AGENT_PATH, Agent)?;
    // RegisterAgent takes "os", so the path travels as an ObjectPath and not a string.
    conn.call_method(
        Some("org.bluez"),
        "/org/bluez",
        Some("org.bluez.AgentManager1"),
        "RegisterAgent",
        &(ObjectPath::try_from(AGENT_PATH)?, AGENT_CAPABILITY),
    )?;
    Ok(())
}

/// The adapter to scan with. The desk has no device object before the scan, so the
/// adapter cannot come from the device. The lowest path wins, so two adapters give the
/// same answer on every run.
fn find_adapter(objects: &Objects) -> Option<String> {
    objects
        .iter()
        .filter(|(_, interfaces)| interfaces.contains_key("org.bluez.Adapter1"))
        .map(|(path, _)| path.to_string())
        .min()
}

/// Narrows discovery to LE, then scans until the desk appears. Returns
/// `None` on a timeout. Discovery stops on every path that started it.
fn scan_for_desk(conn: &Connection, adapter: &str) -> zbus::Result<Option<(String, String)>> {
    // Transport defaults to "auto", so "le" narrows the scan rather than enabling it. No
    // UUID filter, because a scan with one does not hear a connected desk, and then
    // `loudest_desk` gets no RSSI for it. See linak-ble-protocol.md, "Pairing".
    let filter: HashMap<&str, Value> = HashMap::from([("Transport", "le".into())]);
    conn.call_method(
        Some("org.bluez"),
        adapter,
        Some("org.bluez.Adapter1"),
        "SetDiscoveryFilter",
        &(filter,),
    )?;
    adapter_call(conn, adapter, "StartDiscovery")?;
    let found = poll_for_desk(conn);
    adapter_call(conn, adapter, "StopDiscovery")?;
    found
}

/// One adapter method that takes no argument.
fn adapter_call(conn: &Connection, adapter: &str, method: &str) -> zbus::Result<()> {
    conn.call_method(
        Some("org.bluez"),
        adapter,
        Some("org.bluez.Adapter1"),
        method,
        &(),
    )?;
    Ok(())
}

/// Lists the BlueZ objects until a desk appears, then for `SCAN_SETTLE` more, and
/// returns the loudest desk. Returns `None` when no desk appears before the timeout.
fn poll_for_desk(conn: &Connection) -> zbus::Result<Option<(String, String)>> {
    let deadline = std::time::Instant::now() + SCAN_TIMEOUT;
    let mut settle = None;
    loop {
        let now = std::time::Instant::now();
        let desk = loudest_desk(&managed_objects(conn)?);
        if desk.is_some() && now >= *settle.get_or_insert(now + SCAN_SETTLE) {
            return Ok(desk);
        }
        if now >= deadline {
            return Ok(desk);
        }
        std::thread::sleep(SCAN_POLL);
    }
}

/// Pairs the desk. A desk that is already bonded answers AlreadyExists, which is not a
/// failure: the run then only sets Trusted, so a second run is safe.
fn pair_desk(conn: &Connection, device: &str) -> zbus::Result<()> {
    if let Err(err) = conn.call_method(
        Some("org.bluez"),
        device,
        Some("org.bluez.Device1"),
        "Pair",
        &(),
    ) {
        if !is_already_paired(&err) {
            return Err(err);
        }
    }
    Ok(())
}

/// The error BlueZ answers a Pair call with when the desk is already bonded.
/// Read 2026-09-16 from the reference desk. See linak-ble-protocol.md, "Pairing".
fn is_already_paired(err: &zbus::Error) -> bool {
    matches!(err, zbus::Error::MethodError(name, ..) if name.as_str() == "org.bluez.Error.AlreadyExists")
}

/// Marks the desk trusted, the write twin of `device_flag`.
fn set_trusted(conn: &Connection, device: &str) -> zbus::Result<()> {
    conn.call_method(
        Some("org.bluez"),
        device,
        Some("org.freedesktop.DBus.Properties"),
        "Set",
        &("org.bluez.Device1", "Trusted", Value::from(true)),
    )?;
    Ok(())
}

/// Finds the desk, connects it when the link is down, then resolves every path it uses.
fn desk() -> Result<Desk, ExitCode> {
    let command = std::env::args().nth(1).unwrap_or_default();

    let conn = match Connection::system() {
        Ok(conn) => conn,
        Err(err) => {
            return Err(fail(&format!(
                "cannot reach the system D-Bus bus ({err}), check that bluetoothd runs"
            )))
        }
    };

    let objects = match managed_objects(&conn) {
        Ok(objects) => objects,
        // ponytail: check whether org.bluez has an owner on the system bus first, so
        // this message can state that bluetoothd is not running instead of asking the
        // user to diagnose it. Starting a system service needs privilege linakctl does
        // not have, so the action itself stays with the user.
        Err(err) => {
            return Err(fail(&format!(
                "cannot ask bluetoothd for the desk state ({err}), check that it runs with 'systemctl status bluetooth'"
            )))
        }
    };

    let Some(address) = read_state(CURRENT) else {
        return Err(fail(
            "no desk is chosen, run 'linakctl pair' at the desk you want to use",
        ));
    };
    let Some(device) = find_desk(&objects, &address) else {
        return Err(fail(&format!(
            "desk {address} is not paired, run 'linakctl pair' at the desk you want to use"
        )));
    };

    match device_flag(&conn, &device, "Connected") {
        Ok(true) => {}
        Ok(false) => {
            if let Err(err) = connect(&conn, &device) {
                return Err(fail(&format!(
                    "cannot connect to desk {address} ({err}), check that the desk has power and is in range"
                )));
            }
        }
        Err(err) => {
            return Err(fail(&format!(
                "cannot ask bluetoothd for the desk state ({err}), check that it runs with 'systemctl status bluetooth'"
            )))
        }
    }

    // BlueZ creates the characteristic paths when GATT service discovery finishes, which
    // is after `Connected` reads true. See linak-ble-protocol.md, "Debugging notes".
    match wait_for_services(&conn, &device) {
        Ok(true) => {}
        Ok(false) => {
            // Drop the link first. A retry with the link up finds `Connected` true, waits
            // out the same timeout, and gets no further.
            let _ = disconnect(&conn, &device);
            return Err(fail(&format!(
                "desk {address} did not finish GATT service discovery in {SERVICES_TIMEOUT:?}, linakctl asked BlueZ to drop the link, run 'linakctl {command}' again"
            )));
        }
        Err(err) => {
            return Err(fail(&format!(
                "cannot ask bluetoothd whether the desk services are resolved ({err}), check that it runs with 'systemctl status bluetooth'"
            )))
        }
    }

    // The characteristic paths appear only once service discovery finishes, so this
    // listing comes after the wait.
    let objects = match managed_objects(&conn) {
        Ok(objects) => objects,
        Err(err) => {
            return Err(fail(&format!(
                "cannot list the desk characteristics ({err}), run 'linakctl {command}' again"
            )))
        }
    };

    let (Some(height), Some(dpg), Some(move_to)) = (
        find_char(&objects, &device, HEIGHT_UUID),
        find_char(&objects, &device, DPG_UUID),
        find_char(&objects, &device, MOVE_UUID),
    ) else {
        return Err(fail(&format!(
            "desk {address} carries no height, DPG or move-to characteristic, rebuild the UUID map in linak-ble-protocol.md"
        )));
    };

    let reply = match dpg_query(&conn, &dpg, DPG_OFFSET) {
        Ok(reply) => reply,
        Err(err) => {
            return Err(fail(&format!(
                "desk offset read failed ({err}), run 'linakctl {command}' again, which connects the desk when the link is down"
            )))
        }
    };

    let offset = match dpg_offset(&reply) {
        Some(offset) => offset,
        None => {
            return Err(fail(&format!(
                "the desk answered DPG 0x81 with {reply:02x?}, which carries no offset, run 'linakctl {command}' again, and record those bytes in linak-ble-protocol.md if they repeat"
            )))
        }
    };

    Ok(Desk {
        conn,
        height,
        dpg,
        move_to,
        offset,
        address,
    })
}

type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

/// Every object BlueZ exports, with its interfaces and their properties.
fn managed_objects(conn: &Connection) -> zbus::Result<Objects> {
    let reply = conn.call_method(
        Some("org.bluez"),
        "/",
        Some("org.freedesktop.DBus.ObjectManager"),
        "GetManagedObjects",
        &(),
    )?;
    let body = reply.body();
    body.deserialize()
}

fn text(props: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    String::try_from(props.get(key)?.clone()).ok()
}

/// Every device object that advertises the LINAK service, with its `Device1` properties.
/// BlueZ carries no device object for a desk it has never seen.
fn desks(
    objects: &Objects,
) -> impl Iterator<Item = (&OwnedObjectPath, &HashMap<String, OwnedValue>)> {
    objects.iter().filter_map(|(path, interfaces)| {
        let props = interfaces.get("org.bluez.Device1")?;
        let uuids = Vec::<String>::try_from(props.get("UUIDs")?.clone()).ok()?;
        uuids
            .iter()
            .any(|uuid| uuid == DESK_UUID)
            .then_some((path, props))
    })
}

/// The device object of the paired desk with that address.
///
/// After any scan, BlueZ also lists desks in range that this machine never paired. In an
/// office that is a colleague's desk, so this skips them. A user at a hot desk pairs more
/// than one desk, so the address that `pair` stored picks among them.
fn find_desk(objects: &Objects, address: &str) -> Option<String> {
    desks(objects).find_map(|(path, props)| {
        let paired = bool::try_from(props.get("Paired")?.clone()).ok()?;
        (paired && text(props, "Address")? == address).then(|| path.to_string())
    })
}

/// The desk with the strongest signal in the scan that runs, with its address. The user
/// holds the handset button during pairing, so the closest desk is the user's desk.
/// BlueZ sets `RSSI` only on a device that the running scan hears, so a desk without one
/// is out of range, even when this machine paired it before.
/// See linak-ble-protocol.md, "Pairing".
fn loudest_desk(objects: &Objects) -> Option<(String, String)> {
    desks(objects)
        .filter_map(|(path, props)| {
            let rssi = i16::try_from(props.get("RSSI")?.clone()).ok()?;
            Some((rssi, path.to_string(), text(props, "Address")?))
        })
        .max_by_key(|(rssi, ..)| *rssi)
        .map(|(_, path, address)| (path, address))
}

/// The path of one characteristic of that device.
fn find_char(objects: &Objects, device: &str, uuid: &str) -> Option<String> {
    objects.iter().find_map(|(path, interfaces)| {
        let props = interfaces.get("org.bluez.GattCharacteristic1")?;
        (path.as_str().starts_with(device) && text(props, "UUID")? == uuid)
            .then(|| path.to_string())
    })
}

fn fail(message: &str) -> ExitCode {
    eprintln!("error: {message}");
    ExitCode::from(4)
}

/// Reads one boolean property of the desk's device object.
///
/// An `Err` means bluetoothd could not answer, or answered something this code does not
/// understand. A property that is not a bool is such a case, and it must not be reported
/// as a down link.
fn device_flag(conn: &Connection, device: &str, property: &str) -> zbus::Result<bool> {
    let reply = conn.call_method(
        Some("org.bluez"),
        device,
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &("org.bluez.Device1", property),
    )?;
    let body = reply.body();
    let value: Value = body.deserialize()?;
    Ok(bool::try_from(value)?)
}

/// Brings the link up. The call returns when the desk answers, which takes about a
/// second from a down link. See linak-ble-protocol.md, "Latency".
fn connect(conn: &Connection, device: &str) -> zbus::Result<()> {
    conn.call_method(
        Some("org.bluez"),
        device,
        Some("org.bluez.Device1"),
        "Connect",
        &(),
    )?;
    Ok(())
}

/// Drops the link, so that the next run starts from a down link and connects again.
fn disconnect(conn: &Connection, device: &str) -> zbus::Result<()> {
    conn.call_method(
        Some("org.bluez"),
        device,
        Some("org.bluez.Device1"),
        "Disconnect",
        &(),
    )?;
    Ok(())
}

/// How long to wait for BlueZ to create the characteristic paths. Service discovery
/// takes about a second on the reference desk, so this leaves room for a slower desk.
/// See linak-ble-protocol.md, "Latency".
const SERVICES_TIMEOUT: Duration = Duration::from_secs(5);

/// How often to read `ServicesResolved` while the wait runs.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Waits for `ServicesResolved` on the desk's device object. Returns false on a timeout.
/// Until that property reads true, every characteristic path fails with UnknownObject.
/// `Connect` returns well before that property turns true, so this wait is never free.
/// See linak-ble-protocol.md, "Debugging notes" and "Latency".
///
/// `POLL_INTERVAL` sets the granularity of the wait, and it is short against the wait
/// itself. A PropertiesChanged signal removes even that, but the iterator that
/// `zbus::blocking::Proxy::receive_property_changed` returns has no timeout, so it needs
/// a second thread to keep the timeout.
fn wait_for_services(conn: &Connection, device: &str) -> zbus::Result<bool> {
    let deadline = std::time::Instant::now() + SERVICES_TIMEOUT;
    loop {
        if device_flag(conn, device, "ServicesResolved")? {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn read_char(conn: &Connection, path: &str) -> zbus::Result<Vec<u8>> {
    let options: HashMap<&str, Value> = HashMap::new();
    let reply = conn.call_method(
        Some("org.bluez"),
        path,
        Some("org.bluez.GattCharacteristic1"),
        "ReadValue",
        &(options,),
    )?;
    let body = reply.body();
    body.deserialize()
}

fn write_char(conn: &Connection, path: &str, value: &[u8]) -> zbus::Result<()> {
    let options: HashMap<&str, Value> = HashMap::new();
    conn.call_method(
        Some("org.bluez"),
        path,
        Some("org.bluez.GattCharacteristic1"),
        "WriteValue",
        &(value, options),
    )?;
    Ok(())
}

/// The desk offset, DPG 0x81. See linak-ble-protocol.md, "Frame formats".
const DPG_OFFSET: u8 = 0x81;

/// Runs one DPG read: write `7f <cmd> 00`, then read the same characteristic.
/// See linak-ble-protocol.md, "Frame formats".
fn dpg_query(conn: &Connection, dpg: &str, cmd: u8) -> zbus::Result<Vec<u8>> {
    write_char(conn, dpg, &[0x7f, cmd, 0x00])?;
    read_char(conn, dpg)
}

/// The desk offset in tenths of a millimetre, from a DPG 0x81 reply.
///
/// The frame is `01 03 <flag> <offset little-endian u16>`. A first byte other than 0x01
/// means the command failed, and a payload length other than 3 means some other frame,
/// so neither must come out as offset 0. See linak-ble-protocol.md, "Frame formats".
fn dpg_offset(reply: &[u8]) -> Option<u32> {
    if *reply.first()? != 0x01 || *reply.get(1)? != 0x03 {
        return None;
    }
    Some(u32::from(u16::from_le_bytes([
        *reply.get(3)?,
        *reply.get(4)?,
    ])))
}

/// The client ID slot, DPG 0x86. See linak-ble-protocol.md, "The client-ID gate".
const DPG_USER_ID: u8 = 0x86;

/// Writes a client ID. Any ID works. See linak-ble-protocol.md, "The client-ID gate".
const REGISTER_FRAME: [u8; 20] = [
    0x7f, 0x86, 0x80, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
    0x0e, 0x0f, 0x10, 0x11,
];

/// The registration flag from a DPG 0x86 reply. The frame is `01 11 <flag> <16 bytes>`.
/// See linak-ble-protocol.md, "The client-ID gate".
fn dpg_registered(reply: &[u8]) -> Option<bool> {
    if *reply.first()? != 0x01 || *reply.get(1)? != 0x11 {
        return None;
    }
    Some(*reply.get(2)? == 0x01)
}

/// Registers a client ID when the desk carries none. The desk returns success on every
/// movement write and moves nothing until it holds one.
/// See linak-ble-protocol.md, "The client-ID gate".
fn register(desk: &Desk) -> zbus::Result<()> {
    if dpg_registered(&dpg_query(&desk.conn, &desk.dpg, DPG_USER_ID)?) == Some(true) {
        return Ok(());
    }
    write_char(&desk.conn, &desk.dpg, &REGISTER_FRAME)
}

/// The four handset memory slots, in slot order.
/// See linak-ble-protocol.md, "Presets".
const PRESET_CMDS: [u8; 4] = [0x89, 0x8a, 0x8b, 0x8c];

/// The DPG command for a slot number written as text. Returns `None` outside 1 to 4.
fn preset_cmd(slot: &str) -> Option<u8> {
    let slot: usize = slot.parse().ok()?;
    PRESET_CMDS.get(slot.checked_sub(1)?).copied()
}

/// The stored position from a DPG memory reply. The frame is
/// `01 07 01 <position little-endian u16> <4 bytes the desk owns>`, so a payload length
/// other than 7 is some other frame and must not come out as position 0.
/// See linak-ble-protocol.md, "Presets".
fn dpg_preset(reply: &[u8]) -> Option<u16> {
    if *reply.first()? != 0x01 || *reply.get(1)? != 0x07 {
        return None;
    }
    Some(u16::from_le_bytes([*reply.get(3)?, *reply.get(4)?]))
}

/// The frame that stores a position in one slot. The payload is 3 bytes, and not the 7 a
/// read returns, because the desk writes the trailing 4 itself.
/// See linak-ble-protocol.md, "Presets".
fn store_frame(cmd: u8, raw: u16) -> [u8; 6] {
    let [low, high] = raw.to_le_bytes();
    [0x7f, cmd, 0x80, 0x01, low, high]
}

/// Reads one slot, and turns every failure into the message the user reads.
fn read_preset(desk: &Desk, cmd: u8) -> Result<u16, ExitCode> {
    let reply = dpg_query(&desk.conn, &desk.dpg, cmd).map_err(|err| {
        fail(&format!(
            "preset read failed ({err}), run 'linakctl presets' again, which connects the desk when the link is down"
        ))
    })?;

    dpg_preset(&reply).ok_or_else(|| {
        fail(&format!(
            "the desk answered DPG {cmd:#04x} with {reply:02x?}, which carries no preset, run 'linakctl presets' again, and record those bytes in linak-ble-protocol.md if they repeat"
        ))
    })
}

/// The target `calibrate` writes. It lies above the top of the reference desk, which runs
/// up, reverses, and stops at a position that repeats. A target far above the travel
/// sends the desk to the bottom stop instead, so this is not a large number.
/// See linak-ble-protocol.md, "Frame formats" and "Reading height".
const PROBE_TARGET: u16 = 6600;

/// The desk stops when the movement writes arrive more than 200ms apart.
/// See linak-ble-protocol.md, "Frame formats".
const MOVE_INTERVAL: Duration = Duration::from_millis(200);

/// Caps a move that never reaches its target. A full sweep is well inside it.
const MOVE_TIMEOUT: Duration = Duration::from_secs(60);

/// How many still readings end a move that has already moved. One stray reading must not
/// end it, so this is more than one. It does not cover the start, because a desk that has
/// not started yet reads still too. `START_TIMEOUT` covers that.
const STILL_READINGS: u8 = 5;

/// How long the desk can stay still at the start before the move counts as dropped.
/// The reference desk starts moving 1.3s after the first write, so this leaves room for a
/// slower one. See linak-ble-protocol.md, "Latency".
const START_TIMEOUT: Duration = Duration::from_secs(4);

/// The desk ignores a target closer than this, in tenths of a millimetre.
/// See linak-ble-protocol.md, "Frame formats".
const MIN_MOVE: u16 = 15;

/// How a move ended. `NeverMoved` carries a desk that has arrived and a desk that drops
/// every write, so the caller must measure the distance left.
enum Move {
    Stopped(Vec<u8>),
    NeverMoved(Vec<u8>),
    Timeout,
}

/// The position to write for an absolute target. Returns `None` outside the travel.
fn raw_target(absolute: u32, offset: u32, limit: u16) -> Option<u16> {
    let raw = absolute.checked_sub(offset)?;
    (raw <= u32::from(limit)).then_some(raw as u16)
}

/// The travel limit from where the calibration move stopped. Returns `None` for a stop
/// that is not a top: a desk that reached the target has a top above it, and a desk at 0
/// went to the bottom stop. See linak-ble-protocol.md, "Reading height".
fn probe_limit(end: u16) -> Option<u16> {
    (end > 0 && end.abs_diff(PROBE_TARGET) >= MIN_MOVE).then_some(end)
}

/// What one height reading says about a move in flight.
#[derive(Debug, PartialEq)]
enum Step {
    Arrived,
    NeverMoved,
    Stopped,
    Continue,
}

/// One move across readings. The decision lives here and not in the loop, so it can be
/// checked without a desk.
///
/// A still reading means two different things, and one counter cannot carry both. Before
/// the desk moves it means the desk has not started, and the desk takes 1.3s to start. So
/// only the start window ends a move that never moved. After the desk moves, a run of
/// still readings means it stopped. See linak-ble-protocol.md, "Latency".
struct Progress {
    target: u16,
    start: Option<u16>,
    moved: bool,
    still: u8,
}

impl Progress {
    fn new(target: u16) -> Self {
        Progress {
            target,
            start: None,
            moved: false,
            still: 0,
        }
    }

    /// Takes one reading. `start_window_open` is false once the desk has had long enough
    /// to start, and it counts only while the desk has not moved.
    fn step(&mut self, position: Option<u16>, speed: Option<i16>, start_window_open: bool) -> Step {
        self.start = self.start.or(position);
        let running = speed != Some(0);
        self.moved = self.moved || running || position != self.start;
        self.still = if running { 0 } else { self.still + 1 };

        if position == Some(self.target) {
            return Step::Arrived;
        }
        if !self.moved {
            return if start_window_open {
                Step::Continue
            } else {
                Step::NeverMoved
            };
        }
        if self.still >= STILL_READINGS {
            Step::Stopped
        } else {
            Step::Continue
        }
    }
}

/// Writes the target every 200ms until the desk arrives or stops.
fn run_move(desk: &Desk, target: u16) -> zbus::Result<Move> {
    let deadline = std::time::Instant::now() + MOVE_TIMEOUT;
    let start_deadline = std::time::Instant::now() + START_TIMEOUT;
    let mut progress = Progress::new(target);
    loop {
        write_char(&desk.conn, &desk.move_to, &target.to_le_bytes())?;
        std::thread::sleep(MOVE_INTERVAL);
        let value = read_char(&desk.conn, &desk.height)?;
        let now = std::time::Instant::now();

        match progress.step(
            raw_position(&value),
            raw_speed(&value),
            now < start_deadline,
        ) {
            Step::Arrived | Step::Stopped => return Ok(Move::Stopped(value)),
            Step::NeverMoved => return Ok(Move::NeverMoved(value)),
            Step::Continue if now >= deadline => return Ok(Move::Timeout),
            Step::Continue => {}
        }
    }
}

// 99fa0021 returns position as a little-endian u16, then speed as a little-endian i16.
// A move down reads a negative speed.
// See linak-ble-protocol.md, "Reading height".
fn raw_position(value: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes([*value.first()?, *value.get(1)?]))
}

fn raw_speed(value: &[u8]) -> Option<i16> {
    Some(i16::from_le_bytes([*value.get(2)?, *value.get(3)?]))
}

/// The one form every command prints a position in.
fn format_position(raw: u16, offset: u32) -> String {
    format!("{raw} raw, {} tenths mm absolute", u32::from(raw) + offset)
}

/// The one line `height` prints. Returns `None` for a read too short to hold a position,
/// so a truncated read cannot come out as height 0.
fn format_height(value: &[u8], offset: u32) -> Option<String> {
    Some(format_position(raw_position(value)?, offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    // 1234 is 0x04d2, and the swapped bytes read 53764, so this pins little-endian.
    // The trailing two bytes are the speed, which the height line does not use.
    #[test]
    fn adds_the_offset_to_the_position() {
        assert_eq!(
            format_height(&[0xd2, 0x04, 0x00, 0x00], 5000).unwrap(),
            "1234 raw, 6234 tenths mm absolute"
        );
    }

    // The desk read 82 f9 as the speed of a move down on 2026-12-01. As a u16 that is
    // 63874, which looks like a fast move up. See linak-ble-protocol.md, "Reading height".
    #[test]
    fn decodes_a_downward_speed_as_negative() {
        assert_eq!(raw_speed(&[0x0e, 0x18, 0x82, 0xf9]), Some(-1662));
    }

    #[test]
    fn rejects_a_short_read_instead_of_reporting_zero() {
        assert_eq!(format_height(&[], 5000), None);
        assert_eq!(format_height(&[0xd2], 5000), None);
    }

    // An offset frame is 0x01, then payload length 3, then a flag byte, then the offset
    // as a little-endian u16. 4660 is 0x1234, so this pins the byte order too. The flag
    // byte holds no meaning this code knows, so the parser must accept any value in it.
    // See linak-ble-protocol.md, "Frame formats".
    #[test]
    fn decodes_an_offset_frame() {
        assert_eq!(dpg_offset(&[0x01, 0x03, 0x00, 0x34, 0x12]), Some(4660));
        assert_eq!(dpg_offset(&[0x01, 0x03, 0xff, 0x34, 0x12]), Some(4660));
    }

    #[test]
    fn rejects_a_failed_dpg_command() {
        assert_eq!(dpg_offset(&[0x00, 0x03, 0x00, 0x34, 0x12]), None);
    }

    // A DPG 0x86 reply carries 17 payload bytes, and its first two are a flag and one
    // byte of a client ID. Reading those as an offset gives a plausible wrong number.
    #[test]
    fn rejects_a_reply_that_is_not_an_offset_frame() {
        assert_eq!(dpg_offset(&[0x01, 0x11, 0x00, 0x34, 0x12]), None);
    }

    #[test]
    fn decodes_the_registration_flag() {
        let mut frame = vec![0x01, 0x11, 0x01];
        frame.extend_from_slice(&[0u8; 16]);
        assert_eq!(dpg_registered(&frame), Some(true));
        frame[2] = 0x00;
        assert_eq!(dpg_registered(&frame), Some(false));
    }

    // An offset frame carries 0x01 in the same byte as a set registration flag, so a
    // parser that skips the length byte reads an unregistered desk as registered.
    #[test]
    fn rejects_a_reply_that_is_not_a_user_id_frame() {
        assert_eq!(dpg_registered(&[0x01, 0x03, 0x01, 0x9c, 0x18]), None);
        assert_eq!(dpg_registered(&[0x01, 0x11]), None);
    }

    // The bottom stop is the offset itself, and the top limit is the offset plus the
    // stored limit. See linak-ble-protocol.md, "Reading height".
    #[test]
    fn refuses_a_target_outside_the_travel() {
        assert_eq!(raw_target(6300, 6300, 6142), Some(0));
        assert_eq!(raw_target(12442, 6300, 6142), Some(6142));
        assert_eq!(raw_target(6299, 6300, 6142), None);
        assert_eq!(raw_target(12443, 6300, 6142), None);
    }

    // The reference desk stopped at 6142 after the probe. A taller desk reaches the
    // probe target and stops there, and that is not its top. A desk that went to the
    // bottom stop reads 0. Storing either as a limit gives a wrong limit.
    // See linak-ble-protocol.md, "Reading height".
    #[test]
    fn stores_only_a_stop_below_the_probe_target() {
        assert_eq!(probe_limit(6142), Some(6142));
        assert_eq!(probe_limit(PROBE_TARGET), None);
        assert_eq!(probe_limit(PROBE_TARGET - 4), None);
        assert_eq!(probe_limit(0), None);
    }

    // A memory frame is 0x01, then payload length 7, then a byte of its own, then the
    // position as a little-endian u16, then 4 bytes the desk owns. 4660 is 0x1234, so
    // this pins the byte order. See linak-ble-protocol.md, "Presets".
    #[test]
    fn decodes_a_preset_frame() {
        let frame = [0x01, 0x07, 0x01, 0x34, 0x12, 0x9e, 0xd8, 0x75, 0x01];
        assert_eq!(dpg_preset(&frame), Some(4660));
    }

    // An offset frame and a user-ID frame both start with 0x01 and then carry a length
    // that is not 7. Reading either as a preset gives a plausible wrong position.
    #[test]
    fn rejects_a_reply_that_is_not_a_preset_frame() {
        assert_eq!(dpg_preset(&[0x01, 0x03, 0x01, 0x9c, 0x18]), None);
        assert_eq!(dpg_preset(&[0x01, 0x11, 0x01, 0x02, 0x03]), None);
        assert_eq!(dpg_preset(&[0x00, 0x07, 0x01, 0x34, 0x12]), None);
        assert_eq!(dpg_preset(&[0x01, 0x07, 0x01, 0x34]), None);
    }

    // Slots are 1 to 4, and the commands run 0x89 to 0x8c in that order.
    // See linak-ble-protocol.md, "Presets".
    #[test]
    fn maps_a_slot_number_to_its_dpg_command() {
        assert_eq!(preset_cmd("1"), Some(0x89));
        assert_eq!(preset_cmd("4"), Some(0x8c));
    }

    #[test]
    fn refuses_a_slot_outside_one_to_four() {
        assert_eq!(preset_cmd("0"), None);
        assert_eq!(preset_cmd("5"), None);
        assert_eq!(preset_cmd("-1"), None);
        assert_eq!(preset_cmd(""), None);
        assert_eq!(preset_cmd("two"), None);
    }

    // The store payload is 3 bytes. A frame that echoed the 7 bytes of a read would
    // carry the trailing 4 the desk overwrites anyway.
    // See linak-ble-protocol.md, "Presets".
    #[test]
    fn builds_a_store_frame() {
        assert_eq!(
            store_frame(0x8b, 4660),
            [0x7f, 0x8b, 0x80, 0x01, 0x34, 0x12]
        );
    }

    // The desk takes 1.3s to start, which is more readings than STILL_READINGS. So a
    // still desk inside the start window must not end the move. This is the case that
    // reported a working move as a dropped one.
    // See linak-ble-protocol.md, "Latency".
    #[test]
    fn waits_out_a_slow_start() {
        let mut progress = Progress::new(2979);
        for reading in 0..10 {
            assert_eq!(
                progress.step(Some(1145), Some(0), true),
                Step::Continue,
                "reading {reading}"
            );
        }
    }

    // A slow start followed by a real move must end as a stop, and never as a desk that
    // never moved.
    #[test]
    fn a_slow_start_then_a_move_ends_as_a_stop() {
        let mut progress = Progress::new(2979);
        for _ in 0..10 {
            progress.step(Some(1145), Some(0), true);
        }
        assert_eq!(progress.step(Some(1200), Some(6208), true), Step::Continue);
        // The desk stops 4 units short, so it never reads the target.
        for _ in 1..STILL_READINGS {
            assert_eq!(progress.step(Some(2975), Some(0), false), Step::Continue);
        }
        assert_eq!(progress.step(Some(2975), Some(0), false), Step::Stopped);
    }

    // Once the start window closes, a desk that has not moved has dropped the writes.
    #[test]
    fn calls_a_still_desk_never_moved_after_the_start_window() {
        let mut progress = Progress::new(2979);
        assert_eq!(progress.step(Some(1145), Some(0), true), Step::Continue);
        assert_eq!(progress.step(Some(1145), Some(0), false), Step::NeverMoved);
    }

    #[test]
    fn reports_a_desk_that_reaches_the_target() {
        let mut progress = Progress::new(2979);
        assert_eq!(progress.step(Some(1145), Some(0), true), Step::Continue);
        assert_eq!(progress.step(Some(2979), Some(0), true), Step::Arrived);
    }

    // A desk already on the target never moves, and that is not a dropped write.
    #[test]
    fn reports_a_desk_already_on_the_target() {
        let mut progress = Progress::new(2979);
        assert_eq!(progress.step(Some(2979), Some(0), true), Step::Arrived);
    }

    /// A BlueZ object list with one desk per `(address, paired, rssi)`.
    fn desk_objects(desks: &[(&str, bool, Option<i16>)]) -> Objects {
        let value = |v: Value| OwnedValue::try_from(v).unwrap();
        desks
            .iter()
            .map(|&(address, paired, rssi)| {
                let mut props = HashMap::from([
                    ("UUIDs".to_string(), value(vec![DESK_UUID].into())),
                    ("Address".to_string(), value(address.into())),
                    ("Paired".to_string(), value(paired.into())),
                ]);
                if let Some(rssi) = rssi {
                    props.insert("RSSI".to_string(), value(rssi.into()));
                }
                let path = format!("/org/bluez/hci0/dev_{}", address.replace(':', "_"));
                (
                    OwnedObjectPath::try_from(path).unwrap(),
                    HashMap::from([("org.bluez.Device1".to_string(), props)]),
                )
            })
            .collect()
    }

    // A desk that a scan found and this machine never paired is a colleague's desk, so
    // every command except `pair` must not choose it.
    #[test]
    fn skips_a_desk_that_is_not_paired() {
        let unpaired = desk_objects(&[("AA:BB:CC:DD:EE:01", false, Some(-40))]);
        assert_eq!(find_desk(&unpaired, "AA:BB:CC:DD:EE:01"), None);
    }

    // At a hot desk, more than one desk is paired. HashMap order is random, so a pick of
    // the first paired desk fails this test.
    #[test]
    fn takes_the_stored_desk_among_paired_ones() {
        let objects = desk_objects(&[
            ("AA:BB:CC:DD:EE:01", true, None),
            ("AA:BB:CC:DD:EE:02", true, None),
        ]);
        assert_eq!(
            find_desk(&objects, "AA:BB:CC:DD:EE:02").as_deref(),
            Some("/org/bluez/hci0/dev_AA_BB_CC_DD_EE_02")
        );
    }

    // In an office, `pair` hears more than one desk. It must take the closest one, and
    // never a desk paired before that the scan did not hear, because that one is out of
    // range. HashMap order is random, so a pick of the first desk fails this test.
    #[test]
    fn pairs_the_loudest_desk_in_range() {
        let objects = desk_objects(&[
            ("AA:BB:CC:DD:EE:01", false, Some(-80)),
            ("AA:BB:CC:DD:EE:02", false, Some(-55)),
            ("AA:BB:CC:DD:EE:03", true, None),
            ("AA:BB:CC:DD:EE:04", true, Some(-70)),
        ]);
        assert_eq!(
            loudest_desk(&objects).map(|(_, address)| address),
            Some("AA:BB:CC:DD:EE:02".to_string())
        );
    }

    #[test]
    fn rejects_a_dpg_reply_too_short_for_an_offset() {
        assert_eq!(dpg_offset(&[]), None);
        assert_eq!(dpg_offset(&[0x01]), None);
        assert_eq!(dpg_offset(&[0x01, 0x03, 0x00, 0x34]), None);
    }
}
