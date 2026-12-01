use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const USAGE: &str = "usage: linakctl <command>\n\ncommands:\n  height             print the desk height\n  pair               pair the desk in front of you and make it the desk linakctl uses\n";

// The UUIDs the desk advertises. BlueZ re-derives its object paths after an upgrade, so
// linakctl resolves the paths from these. See linak-ble-protocol.md, "GATT map".
const DESK_UUID: &str = "99fa0001-338a-1024-8a49-009c0215f78a";
const HEIGHT_UUID: &str = "99fa0021-338a-1024-8a49-009c0215f78a";
const DPG_UUID: &str = "99fa0011-338a-1024-8a49-009c0215f78a";

/// One desk, with every path resolved and the offset read.
struct Desk {
    conn: Connection,
    height: String,
    offset: u32,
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
        Some("pair") => pair(),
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

    let (Some(height), Some(dpg)) = (
        find_char(&objects, &device, HEIGHT_UUID),
        find_char(&objects, &device, DPG_UUID),
    ) else {
        return Err(fail(&format!(
            "desk {address} carries no height or DPG characteristic, rebuild the UUID map in linak-ble-protocol.md"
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
        offset,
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

// 99fa0021 returns position as a little-endian u16, then speed as a little-endian i16.
// A move down reads a negative speed.
// See linak-ble-protocol.md, "Reading height".
fn raw_position(value: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes([*value.first()?, *value.get(1)?]))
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
