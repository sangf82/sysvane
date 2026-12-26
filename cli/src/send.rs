//! `sysvane set` and `sysvane scan`: one command to the core, then what the device reports after it.
//! The core never answers on the command pipe, and it alone decides what a device may be told.

use crate::render::wire;
use crate::{connect, next, parse};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::Write;
use std::time::{Duration, Instant};
use sysvane_wire::{
    Command, ControlId, ControlValue, Device, DeviceId, MAX_COMMAND_BYTES, PROTOCOL, Snapshot,
};

/// OpenRGB may run 30 s before the core calls it late.
const LIMIT: Duration = Duration::from_secs(40);
/// Snapshots in a row with the device idle. The first may be older than the command.
const SETTLED: usize = 2;
/// A monitor scan shows no `busy`: the monitors go away and come back.
const SCAN_SETTLED: usize = 5;

/// An id as `status` shows it: `lcd`, `monitor:0`, `vcp:98`, `id:hid:0b05:1ace`.
pub fn id<T: DeserializeOwned>(text: &str) -> Option<T> {
    let value = match text.split_once(':') {
        None => json!(text),
        Some((name, rest)) => {
            let rest = rest.parse::<u8>().map_or_else(|_| json!(rest), Value::from);
            json!({ name: rest })
        }
    };
    serde_json::from_value(value).ok()
}

/// `shown` is what the device reports now: a name made of digits stays a name.
fn value(text: &str, shown: Option<&ControlValue>) -> ControlValue {
    if let Some(ControlValue::Text(_)) = shown {
        return ControlValue::Text(text.into());
    }
    match (text, text.parse()) {
        ("true", _) => ControlValue::Bool(true),
        ("false", _) => ControlValue::Bool(false),
        (_, Ok(n)) => ControlValue::Int(n),
        _ => ControlValue::Text(text.into()),
    }
}

fn find<'a>(s: &'a Snapshot, id: &DeviceId) -> Option<&'a Device> {
    s.devices.iter().find(|d| d.id == *id)
}

fn shown<'a>(device: &'a Device, control: &ControlId) -> Option<&'a ControlValue> {
    device
        .controls
        .iter()
        .find(|c| c.id == *control)
        .map(|c| &c.value)
}

fn write(pipe: &str, command: &Command) -> Result<(), String> {
    let mut line = serde_json::to_vec(command).map_err(|e| e.to_string())?;
    line.push(b'\n');
    if line.len() > MAX_COMMAND_BYTES {
        return Err(format!("a command is at most {MAX_COMMAND_BYTES} bytes"));
    }
    OpenOptions::new()
        .write(true)
        .open(pipe)
        .and_then(|mut file| file.write_all(&line))
        .map_err(|e| format!("cannot send to the core: {e}"))
}

/// What to tell once the device is idle.
fn outcome(s: &Snapshot, command: &Command) -> Result<String, String> {
    let Command {
        device, control, ..
    } = command;
    // The core refuses fan commands itself and says so on its own entry.
    let teller = match device {
        DeviceId::Fan(_) => &DeviceId::Core,
        other => other,
    };
    let refused = find(s, teller).and_then(|d| d.error.as_ref());
    if let Some(why) = refused {
        return Err(format!("{}: {why}", wire(teller)));
    }
    let name = format!("{} {}", wire(device), wire(control));
    let Some(d) = find(s, device) else {
        return Err(format!("{} is gone", wire(device)));
    };
    let mut told = match (shown(d, control), &command.value) {
        (Some(ControlValue::Int(is)), ControlValue::Int(asked)) if is != asked => {
            return Err(format!(
                "{name} is {is}, not {asked}; the core gave no error"
            ));
        }
        (Some(ControlValue::Bool(is)), ControlValue::Bool(asked)) if is != asked => {
            return Err(format!(
                "{name} is {is}, not {asked}; the core gave no error"
            ));
        }
        (Some(is), _) => format!("{name} = {}", wire(is)),
        (None, _) => format!("{name}: sent, no error reported"),
    };
    if let Some(ControlValue::Int(left)) = shown(d, &ControlId::KeepDisplayMode) {
        told += &format!(
            "\ngoes back in {left} s unless you run: sysvane set {} keep_display_mode true",
            wire(device)
        );
    }
    Ok(told)
}

pub fn set(
    pipe: &str,
    command_pipe: &str,
    device: &str,
    control: &str,
    text: &str,
) -> Result<String, String> {
    let control: ControlId =
        id(control).ok_or_else(|| format!("no control is named {control}; see: sysvane status"))?;
    let device: DeviceId =
        id(device).ok_or_else(|| format!("no device is named {device}; see: sysvane status"))?;
    let rx = connect(pipe)?;
    let before = parse(&next(&rx)?)?;
    let target = find(&before, &device)
        .ok_or_else(|| format!("the core has no {}; see: sysvane status", wire(&device)))?;
    if target.busy {
        return Err(format!("{} is busy; try again", wire(&device)));
    }
    let command = Command {
        protocol: PROTOCOL,
        value: value(text, shown(target, &control)),
        device,
        control,
    };
    write(command_pipe, &command)?;

    let monitor_scan = command.device == DeviceId::Core && command.control == ControlId::Scan;
    let enough = if monitor_scan { SCAN_SETTLED } else { SETTLED };
    let since = Instant::now();
    let (mut idle, mut count) = (0, before.devices.len());
    loop {
        let now = parse(&next(&rx)?)?;
        let ready = find(&now, &command.device).is_some_and(|d| !d.busy)
            && (!monitor_scan || now.devices.len() == count);
        count = now.devices.len();
        idle = if ready { idle + 1 } else { 0 };
        if idle >= enough {
            let told = outcome(&now, &command)?;
            return Ok(if monitor_scan { list(&now) } else { told });
        }
        if since.elapsed() > LIMIT {
            return Err(format!(
                "{} did not finish in {} s; see: sysvane status",
                wire(&command.device),
                LIMIT.as_secs()
            ));
        }
    }
}

fn list(s: &Snapshot) -> String {
    s.devices
        .iter()
        .map(|d| format!("{}  {}", wire(&d.id), d.name))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysvane_wire::{Control, StableId, sample};

    #[test]
    fn an_id_is_read_back_as_status_shows_it() {
        for d in [
            DeviceId::Core,
            DeviceId::Monitor(1),
            DeviceId::Id(StableId::new("hid:0b05:1ace#pid-1b18")),
        ] {
            assert_eq!(id(&wire(&d)), Some(d));
        }
        for c in [ControlId::Brightness, ControlId::Vcp(98)] {
            assert_eq!(id(&wire(&c)), Some(c));
        }
        assert_eq!(
            id::<ControlId>("setting:dpi").map(|c| wire(&c)),
            Some("setting:dpi".into())
        );
        for bad in ["", "monitor", "monitor:x", "monitor:300", "id:a b", "nope"] {
            assert_eq!(id::<DeviceId>(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_value_takes_its_type_from_the_text_unless_the_control_holds_a_name() {
        assert_eq!(value("true", None), ControlValue::Bool(true));
        assert_eq!(value("60", None), ControlValue::Int(60));
        assert_eq!(value("Night", None), ControlValue::Text("Night".into()));
        let name = ControlValue::Text("Night".into());
        assert_eq!(value("60", Some(&name)), ControlValue::Text("60".into()));
    }

    #[test]
    fn an_error_or_another_value_is_a_failure() {
        let mut s = sample();
        s.devices[0].id = DeviceId::Monitor(0);
        s.devices[0].error = None;
        s.devices[0].controls = vec![Control {
            id: ControlId::Brightness,
            value: ControlValue::Int(60),
        }];
        s.devices.truncate(1);
        let ask = |n| Command {
            protocol: PROTOCOL,
            device: DeviceId::Monitor(0),
            control: ControlId::Brightness,
            value: ControlValue::Int(n),
        };
        assert_eq!(outcome(&s, &ask(60)).unwrap(), "monitor:0 brightness = 60");
        assert!(outcome(&s, &ask(61)).is_err());
        s.devices[0].error = Some("no answer".into());
        assert_eq!(outcome(&s, &ask(60)).unwrap_err(), "monitor:0: no answer");
    }
}
