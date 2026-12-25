//! What `sysvane-core` and `sysvane-ui` agree on: the pipe, the process names and the snapshot
//! the pipe carries. `desktop/src/wire.ts` mirrors the snapshot types and `TICK`; the test below
//! fails when a field or the tick differs between the two.

mod command;
mod consts;
mod id;
mod snapshot;

pub use command::*;
pub use consts::*;
pub use id::*;
pub use snapshot::*;

/// A snapshot with every `Option` empty and `gpus` holding one sample entry; the wire test and core tests build on it.
#[cfg(any(test, feature = "sample"))]
pub fn sample() -> Snapshot {
    Snapshot {
        protocol: PROTOCOL,
        host: Host {
            name: String::new(),
            os_version: String::new(),
            kernel: String::new(),
            arch: String::new(),
            uptime_s: 0,
            processes: 0,
            threads: 0,
            handles: 0,
            admin: false,
            core_version: String::new(),
            pawnio: false,
            log_dir: String::new(),
            data_dir_error: None,
            quarantined_data_dir: None,
        },
        cpu: Cpu {
            name: String::new(),
            vendor: String::new(),
            logical: 0,
            physical: None,
            usage: 0.0,
            cores: vec![],
            mhz: None,
            base_mhz: None,
        },
        mem: Mem {
            total: 0,
            used: 0,
            available: 0,
            cached: 0,
            swap_total: 0,
            swap_used: 0,
            commit_used: 0,
            commit_limit: 0,
            paged_pool: 0,
            nonpaged_pool: 0,
        },
        disks: vec![Disk {
            mount: String::new(),
            name: String::new(),
            fs: String::new(),
            kind: String::new(),
            removable: false,
            used: 0,
            total: 0,
            read_bps: 0,
            write_bps: 0,
            active_pct: None,
            resp_ms: None,
        }],
        nets: vec![Net {
            name: String::new(),
            mac: String::new(),
            ips: vec![],
            mtu: 0,
            rx_bps: 0,
            tx_bps: 0,
            rx_total: 0,
            tx_total: 0,
        }],
        gpus: vec![Gpu {
            name: String::new(),
            vendor: String::new(),
            integrated: false,
            driver: None,
            util: 0,
            mem_used: 0,
            mem_total: 0,
            temp_c: None,
            power_w: None,
            power_limit_w: None,
            clock_gr_mhz: None,
            clock_mem_mhz: None,
            fan_pct: None,
            fan_rpm: None,
            enc_util: None,
            dec_util: None,
            pcie_gen: None,
            pcie_width: None,
        }],
        temps: vec![Temp {
            label: String::new(),
            celsius: 0.0,
            kind: TempKind::Cpu,
        }],
        processes: vec![Proc {
            pid: 0,
            ppid: None,
            name: String::new(),
            user: None,
            cpu: 0.0,
            mem: 0,
            virt: 0,
            read_bps: 0,
            write_bps: 0,
            start: None,
            run_s: None,
            exe: None,
            cmd: String::new(),
        }],
        devices: vec![Device {
            id: DeviceId::Core,
            name: String::new(),
            model: None,
            status: DeviceStatus::Ok,
            error: None,
            controls: vec![Control {
                id: ControlId::Autostart,
                value: ControlValue::Bool(false),
            }],
            profiles: vec![],
            modes: vec![],
            presets: vec![],
            extras: vec![Extra {
                code: 0,
                key: None,
                label: String::new(),
                kind: ExtraKind::Range,
                values: vec![],
                choices: vec![],
                min: None,
                max: None,
                step: None,
                unit: None,
                read_only: false,
            }],
            cards: vec![LcdCard {
                kind: String::new(),
                x: 0,
                y: 0,
                size: 0,
                w: 0,
                h: 0,
                label: String::new(),
            }],
            busy: false,
            rgb_devices: vec![RgbDevice {
                index: 0,
                name: String::new(),
                modes: vec![],
                mode: String::new(),
                color: String::new(),
                brightness: 0,
                speed: None,
                direction: None,
                mode_caps: vec![RgbModeCaps {
                    mode: String::new(),
                    color: false,
                    speed: false,
                    direction: false,
                    brightness: false,
                    per_zone: false,
                }],
                zones: vec![RgbZone {
                    index: 0,
                    name: String::new(),
                    led_count: 0,
                    mode: String::new(),
                    color: String::new(),
                    speed: None,
                    direction: None,
                    brightness: 0,
                }],
            }],
            fans: vec![FanHeader {
                id: 0,
                name: String::new(),
                kind: FanKind::ChassisFan,
                rpm: None,
                duty_pct: None,
                mode: None,
                temp_source: FanTempSource::Cpu,
                min_duty_pct: 0,
                profile: None,
                curve: vec![FanCurvePoint {
                    temp_c: 20.0,
                    duty_pct: 0,
                }],
                write_denied_reason: None,
            }],
            capabilities: vec![DeviceCapability::Display],
            connection: ConnectionState::Online,
            stable: true,
            parent: None,
        }],
        batteries: vec![BatteryDevice {
            id: String::new(),
            name: String::new(),
            kind: BatteryKind::Keyboard,
            connection: ConnectionKind::Wireless24,
            status: BatteryStatus::Unreadable,
            percent: None,
            charging: None,
            read_at_s: None,
            low_threshold_pct: 20,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};

    /// Fields of `export type <name> = { ... }` in wire.ts as name to type text, one field per line.
    fn ts_fields(ts: &str, name: &str) -> BTreeMap<String, String> {
        let head = format!("export type {name} = {{");
        let start = ts
            .find(&head)
            .unwrap_or_else(|| panic!("wire.ts has no type {name}"))
            + head.len();
        let body = &ts[start..start + ts[start..].find("};").expect("type block ends with };")];
        body.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with(['/', '*']))
            .filter_map(|l| l.split_once(':'))
            .map(|(field, ty)| {
                (
                    field.trim().to_owned(),
                    ty.trim().trim_end_matches(';').to_owned(),
                )
            })
            .collect()
    }

    fn check(ts: &str, name: &str, value: &Value) {
        let fields = ts_fields(ts, name);
        let object = value.as_object().expect("a struct");
        let ts_names: BTreeSet<&str> = fields.keys().map(String::as_str).collect();
        let rust_names: BTreeSet<&str> = object.keys().map(String::as_str).collect();
        assert_eq!(ts_names, rust_names, "{name} fields in wire.ts");
        for (field, v) in object {
            let ty = &fields[field];
            assert_eq!(
                ty.ends_with("| null"),
                v.is_null(),
                "{name}.{field}: `| null` exactly when the Rust field is an Option"
            );
            let kind_matches = match v {
                Value::Number(_) => ty.starts_with("number"),
                Value::String(_) => {
                    ty.starts_with("string")
                        || matches!(
                            ty.as_str(),
                            "TempKind"
                                | "DeviceId"
                                | "ControlId"
                                | "DeviceStatus"
                                | "ExtraKind"
                                | "DeviceCapability"
                                | "ConnectionState"
                                | "BatteryKind"
                                | "ConnectionKind"
                                | "BatteryStatus"
                                | "RgbDirection"
                                | "FanKind"
                                | "FanMode"
                                | "FanTempSource"
                                | "FanProfile"
                        )
                }
                Value::Bool(_) => ty.starts_with("boolean") || ty == "ControlValue",
                Value::Array(_) => ty.ends_with("[]"),
                Value::Object(_) => ty.starts_with(char::is_uppercase),
                Value::Null => true,
            };
            assert!(
                kind_matches,
                "{name}.{field}: wire.ts says `{ty}`, the snapshot sends {v}"
            );
        }
    }

    #[test]
    fn ui_types_match_the_snapshot() {
        let ts = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../desktop/src/wire.ts"
        ))
        .expect("desktop/src/wire.ts");
        let v = serde_json::to_value(sample()).unwrap();
        let mut without_gpu = sample();
        without_gpu.gpus.clear();
        check(&ts, "Snapshot", &serde_json::to_value(without_gpu).unwrap());
        for (name, value) in [
            ("Host", &v["host"]),
            ("Cpu", &v["cpu"]),
            ("Mem", &v["mem"]),
            ("Disk", &v["disks"][0]),
            ("Net", &v["nets"][0]),
            ("Gpu", &v["gpus"][0]),
            ("Temp", &v["temps"][0]),
            ("Proc", &v["processes"][0]),
            ("Device", &v["devices"][0]),
            ("Control", &v["devices"][0]["controls"][0]),
            ("Extra", &v["devices"][0]["extras"][0]),
            ("LcdCard", &v["devices"][0]["cards"][0]),
            ("RgbDevice", &v["devices"][0]["rgb_devices"][0]),
            (
                "RgbModeCaps",
                &v["devices"][0]["rgb_devices"][0]["mode_caps"][0],
            ),
            ("RgbZone", &v["devices"][0]["rgb_devices"][0]["zones"][0]),
            ("FanHeader", &v["devices"][0]["fans"][0]),
            ("FanCurvePoint", &v["devices"][0]["fans"][0]["curve"][0]),
            ("BatteryDevice", &v["batteries"][0]),
        ] {
            check(&ts, name, value);
        }
    }

    #[test]
    fn commands_are_validated_by_type() {
        let ok = r#"{"protocol":5,"device":"core","control":"autostart","value":true}"#;
        let c: Command = serde_json::from_str(ok).unwrap();
        assert_eq!(
            (c.device, c.control, c.value),
            (
                DeviceId::Core,
                ControlId::Autostart,
                ControlValue::Bool(true)
            )
        );
        let ok = r#"{"protocol":5,"device":{"monitor":1},"control":"profile","value":"Gaming"}"#;
        let c: Command = serde_json::from_str(ok).unwrap();
        assert_eq!(
            (c.device, c.value),
            (DeviceId::Monitor(1), ControlValue::Text("Gaming".into()))
        );
        let ok =
            r#"{"protocol":9,"device":"rgb","control":"rgb_device","value":"0,static,3ECF8E,80"}"#;
        let c: Command = serde_json::from_str(ok).unwrap();
        assert_eq!((c.device, c.control), (DeviceId::Rgb, ControlId::RgbDevice));
        let ok = r#"{"protocol":10,"device":"rgb","control":"rgb_zone","value":"0,1,rainbow,3ECF8E,80,50,right"}"#;
        let c: Command = serde_json::from_str(ok).unwrap();
        assert_eq!((c.device, c.control), (DeviceId::Rgb, ControlId::RgbZone));
        let ok = r#"{"protocol":10,"device":"core","control":"battery_low_threshold","value":20}"#;
        let c: Command = serde_json::from_str(ok).unwrap();
        assert_eq!(
            (c.device, c.control, c.value),
            (
                DeviceId::Core,
                ControlId::BatteryLowThreshold,
                ControlValue::Int(20)
            )
        );
        let ok = r#"{"protocol":10,"device":{"fan":0},"control":{"fan_speed":4},"value":60}"#;
        let c: Command = serde_json::from_str(ok).unwrap();
        assert_eq!(
            (c.device, c.control, c.value),
            (
                DeviceId::Fan(0),
                ControlId::FanSpeed(4),
                ControlValue::Int(60)
            )
        );
        let ok = r#"{"protocol":10,"device":{"fan":0},"control":"fan_mode","value":"manual"}"#;
        assert_eq!(
            serde_json::from_str::<Command>(ok).unwrap().control,
            ControlId::FanMode
        );
        let ok = r#"{"protocol":10,"device":{"fan":0},"control":"fan_curve","value":"[]"}"#;
        assert_eq!(
            serde_json::from_str::<Command>(ok).unwrap().control,
            ControlId::FanCurve
        );
        let ok = r#"{"protocol":5,"device":{"monitor":0},"control":{"vcp":98},"value":40}"#;
        assert_eq!(
            serde_json::from_str::<Command>(ok).unwrap().control,
            ControlId::Vcp(0x62)
        );
        let ok = r#"{"protocol":10,"device":{"id":"hid:0b05:1ace#pid-1b05"},"control":{"setting":"sidetone"},"value":50}"#;
        let c: Command = serde_json::from_str(ok).unwrap();
        assert_eq!(
            (c.device, c.control, c.value),
            (
                DeviceId::Id(StableId::new("hid:0b05:1ace#pid-1b05")),
                ControlId::Setting(SettingKey::new("sidetone")),
                ControlValue::Int(50)
            )
        );
        for bad in [
            r#"{"protocol":5,"device":"core","control":"autostart","value":true,"path":"x"}"#,
            r#"{"protocol":5,"device":"gpu","control":"autostart","value":true}"#,
            r#"{"protocol":5,"device":{"monitor":256},"control":"brightness","value":1}"#,
            r#"{"protocol":5,"device":{"monitor":-1},"control":"brightness","value":1}"#,
            r#"{"protocol":5,"device":"core","control":"format","value":true}"#,
            r#"{"protocol":5,"device":{"monitor":0},"control":{"vcp":256},"value":1}"#,
            r#"{"protocol":5,"device":"core","control":"autostart","value":[1]}"#,
            r#"{"device":"core","control":"autostart","value":true}"#,
            r#"{"protocol":10,"device":{"id":""},"control":{"setting":"sidetone"},"value":10}"#,
            r#"{"protocol":10,"device":{"id":"../bad"},"control":{"setting":"sidetone"},"value":10}"#,
            r#"{"protocol":10,"device":{"id":"bad id"},"control":{"setting":"sidetone"},"value":10}"#,
            r#"{"protocol":10,"device":{"id":"hid:0b05:1ace"},"control":{"setting":""},"value":10}"#,
            r#"{"protocol":10,"device":{"id":"hid:0b05:1ace"},"control":{"setting":"BAD KEY"},"value":10}"#,
        ] {
            assert!(serde_json::from_str::<Command>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ui_knows_the_temperature_kinds_and_the_tick() {
        let ts = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../desktop/src/wire.ts"
        ))
        .expect("desktop/src/wire.ts");
        let line = |start: &str| {
            ts.lines()
                .find(|l| l.starts_with(start))
                .unwrap_or_else(|| panic!("wire.ts has no `{start}`"))
                .to_owned()
        };
        let in_ts: BTreeSet<String> = line("export type TempKind =")
            .split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect();
        let in_rust: BTreeSet<String> = [TempKind::Cpu, TempKind::Ccd, TempKind::Sensor]
            .into_iter()
            .map(|k| {
                serde_json::to_value(k)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(in_ts, in_rust, "TempKind in wire.ts");
        let check_enum = |ts_name: &str, values: Vec<Value>| {
            let prefix = format!("export type {ts_name} =");
            let in_ts: BTreeSet<String> = line(&prefix)
                .split('"')
                .skip(1)
                .step_by(2)
                .map(str::to_owned)
                .collect();
            let in_rust: BTreeSet<String> = values
                .into_iter()
                .map(|v| v.as_str().unwrap().to_owned())
                .collect();
            assert_eq!(in_ts, in_rust, "{ts_name} in wire.ts");
        };
        check_enum(
            "ExtraKind",
            vec![
                serde_json::to_value(ExtraKind::Range).unwrap(),
                serde_json::to_value(ExtraKind::List).unwrap(),
                serde_json::to_value(ExtraKind::Toggle).unwrap(),
            ],
        );
        check_enum(
            "DeviceCapability",
            vec![
                serde_json::to_value(DeviceCapability::Lighting).unwrap(),
                serde_json::to_value(DeviceCapability::Fan).unwrap(),
                serde_json::to_value(DeviceCapability::Display).unwrap(),
                serde_json::to_value(DeviceCapability::Keyboard).unwrap(),
                serde_json::to_value(DeviceCapability::Mouse).unwrap(),
                serde_json::to_value(DeviceCapability::Headset).unwrap(),
                serde_json::to_value(DeviceCapability::Lcd).unwrap(),
                serde_json::to_value(DeviceCapability::Battery).unwrap(),
            ],
        );
        check_enum(
            "ConnectionState",
            vec![
                serde_json::to_value(ConnectionState::Online).unwrap(),
                serde_json::to_value(ConnectionState::Sleeping).unwrap(),
                serde_json::to_value(ConnectionState::Disconnected).unwrap(),
            ],
        );
        check_enum(
            "BatteryKind",
            vec![
                serde_json::to_value(BatteryKind::Keyboard).unwrap(),
                serde_json::to_value(BatteryKind::Mouse).unwrap(),
                serde_json::to_value(BatteryKind::Headset).unwrap(),
                serde_json::to_value(BatteryKind::Controller).unwrap(),
                serde_json::to_value(BatteryKind::Other).unwrap(),
            ],
        );
        check_enum(
            "ConnectionKind",
            vec![
                serde_json::to_value(ConnectionKind::Wireless24).unwrap(),
                serde_json::to_value(ConnectionKind::Bluetooth).unwrap(),
                serde_json::to_value(ConnectionKind::Wired).unwrap(),
                serde_json::to_value(ConnectionKind::Unknown).unwrap(),
            ],
        );
        check_enum(
            "BatteryStatus",
            vec![
                serde_json::to_value(BatteryStatus::Ok).unwrap(),
                serde_json::to_value(BatteryStatus::Sleeping).unwrap(),
                serde_json::to_value(BatteryStatus::Disconnected).unwrap(),
                serde_json::to_value(BatteryStatus::Unreadable).unwrap(),
            ],
        );
        check_enum(
            "RgbDirection",
            vec![
                serde_json::to_value(RgbDirection::Forward).unwrap(),
                serde_json::to_value(RgbDirection::Backward).unwrap(),
                serde_json::to_value(RgbDirection::Left).unwrap(),
                serde_json::to_value(RgbDirection::Right).unwrap(),
                serde_json::to_value(RgbDirection::Up).unwrap(),
                serde_json::to_value(RgbDirection::Down).unwrap(),
                serde_json::to_value(RgbDirection::Clockwise).unwrap(),
                serde_json::to_value(RgbDirection::CounterClockwise).unwrap(),
            ],
        );
        check_enum(
            "FanKind",
            vec![
                serde_json::to_value(FanKind::Pump).unwrap(),
                serde_json::to_value(FanKind::CpuFan).unwrap(),
                serde_json::to_value(FanKind::ChassisFan).unwrap(),
            ],
        );
        check_enum(
            "FanMode",
            vec![
                serde_json::to_value(FanMode::Bios).unwrap(),
                serde_json::to_value(FanMode::Manual).unwrap(),
            ],
        );
        check_enum(
            "FanTempSource",
            vec![
                serde_json::to_value(FanTempSource::Cpu).unwrap(),
                serde_json::to_value(FanTempSource::Gpu).unwrap(),
                serde_json::to_value(FanTempSource::Motherboard).unwrap(),
                serde_json::to_value(FanTempSource::Coolant).unwrap(),
                serde_json::to_value(FanTempSource::Unknown).unwrap(),
            ],
        );
        check_enum(
            "FanProfile",
            vec![
                serde_json::to_value(FanProfile::Silent).unwrap(),
                serde_json::to_value(FanProfile::Standard).unwrap(),
                serde_json::to_value(FanProfile::Turbo).unwrap(),
                serde_json::to_value(FanProfile::FullSpeed).unwrap(),
            ],
        );
        let protocol = line("export const PROTOCOL =");
        assert_eq!(
            protocol.trim_end_matches(';').rsplit(' ').next().unwrap(),
            PROTOCOL.to_string(),
            "PROTOCOL in wire.ts"
        );
        let tick = line("export const TICK_S =");
        assert_eq!(
            tick.trim_end_matches(';').rsplit(' ').next().unwrap(),
            TICK.as_secs().to_string(),
            "TICK_S in wire.ts"
        );
    }

    #[test]
    fn old_protocol_10_device_and_extra_json_still_deserializes() {
        // Exact shape produced by `feat/wire-contract` commit `3977ee7` before new fields were added.
        let old_extra = r#"{"code":98,"label":"volume","kind":"range","values":[]}"#;
        let ex: Extra = serde_json::from_str(old_extra).unwrap();
        assert_eq!((ex.code, ex.key, ex.read_only), (98, None, false));
        assert!(ex.choices.is_empty());

        let old_device = r#"{
            "id":{"monitor":0},
            "name":"AL258Q",
            "model":null,
            "status":"ok",
            "error":null,
            "controls":[],
            "profiles":[],
            "modes":[],
            "presets":[],
            "extras":[{"code":98,"label":"volume","kind":"range","values":[]}],
            "cards":[],
            "busy":false,
            "rgb_devices":[],
            "fans":[]
        }"#;
        let dev: Device = serde_json::from_str(old_device).unwrap();
        assert_eq!(dev.id, DeviceId::Monitor(0));
        assert!(!dev.stable);
        assert_eq!(dev.parent, None);
        assert!(dev.capabilities.is_empty());
        assert_eq!(dev.connection, ConnectionState::Online);
    }

    #[test]
    fn stable_id_handles_long_serials_and_preserves_child_suffix() {
        let long_serial = "A".repeat(120);
        let id1 = StableId::from_parts("hid:0b05:1ace", &long_serial);
        let id2 = StableId::from_parts("hid:0b05:1ace", &format!("{long_serial}B"));
        assert!(id1.as_str().len() <= MAX_STABLE_ID_LEN);
        assert!(id2.as_str().len() <= MAX_STABLE_ID_LEN);
        assert_ne!(id1, id2);
        assert!(StableId::parse(id1.as_str()).is_ok());

        let long_parent = StableId::parse("a".repeat(95)).unwrap();
        let c1 = long_parent.child("pid-1b05");
        let c2 = long_parent.child("pid-1b06");
        assert!(c1.as_str().len() <= MAX_STABLE_ID_LEN);
        assert!(c2.as_str().len() <= MAX_STABLE_ID_LEN);
        assert!(c1.as_str().ends_with("#pid-1b05"), "{c1}");
        assert!(c2.as_str().ends_with("#pid-1b06"), "{c2}");
        assert_ne!(c1, c2);
    }

    #[test]
    fn new_types_round_trip_serde() {
        let zero = BatteryDevice {
            id: "fake:mouse".into(),
            name: "ROG Keris II Ace".into(),
            kind: BatteryKind::Mouse,
            connection: ConnectionKind::Wireless24,
            status: BatteryStatus::Ok,
            percent: Some(0),
            charging: Some(false),
            read_at_s: Some(1_766_660_000),
            low_threshold_pct: 20,
        };
        let unreadable = BatteryDevice {
            status: BatteryStatus::Unreadable,
            percent: None,
            charging: None,
            read_at_s: None,
            ..zero.clone()
        };
        let zero_json = serde_json::to_string(&zero).unwrap();
        let unread_json = serde_json::to_string(&unreadable).unwrap();
        assert!(zero_json.contains(r#""percent":0"#), "{zero_json}");
        assert!(unread_json.contains(r#""percent":null"#), "{unread_json}");
        assert_eq!(
            serde_json::from_str::<BatteryDevice>(&zero_json).unwrap(),
            zero
        );
        assert_eq!(
            serde_json::from_str::<BatteryDevice>(&unread_json).unwrap(),
            unreadable
        );

        let rgb = RgbDevice {
            index: 0,
            name: "ASUS B850M".into(),
            modes: vec!["Static".into(), "Rainbow".into()],
            mode: "Rainbow".into(),
            color: "3ECF8E".into(),
            brightness: 80,
            speed: Some(50),
            direction: Some(RgbDirection::Clockwise),
            mode_caps: vec![RgbModeCaps {
                mode: "Rainbow".into(),
                color: false,
                speed: true,
                direction: true,
                brightness: true,
                per_zone: true,
            }],
            zones: vec![RgbZone {
                index: 1,
                name: "Gen2 ARGB 1".into(),
                led_count: 32,
                mode: "Static".into(),
                color: "FFFFFF".into(),
                speed: None,
                direction: None,
                brightness: 100,
            }],
        };
        let rgb_json = serde_json::to_string(&rgb).unwrap();
        assert_eq!(serde_json::from_str::<RgbDevice>(&rgb_json).unwrap(), rgb);

        let fan = FanHeader {
            id: 4,
            name: "AIO_PUMP".into(),
            kind: FanKind::Pump,
            rpm: Some(2450),
            duty_pct: Some(75),
            mode: Some(FanMode::Bios),
            temp_source: FanTempSource::Cpu,
            min_duty_pct: 60,
            profile: Some(FanProfile::Standard),
            curve: vec![
                FanCurvePoint {
                    temp_c: 30.0,
                    duty_pct: 60,
                },
                FanCurvePoint {
                    temp_c: 80.0,
                    duty_pct: 100,
                },
            ],
            write_denied_reason: Some("read-only: fan writes are disabled".into()),
        };
        let fan_json = serde_json::to_string(&fan).unwrap();
        assert_eq!(serde_json::from_str::<FanHeader>(&fan_json).unwrap(), fan);
        let unknown_fan = FanHeader {
            mode: None,
            profile: None,
            ..fan
        };
        let unknown_json = serde_json::to_string(&unknown_fan).unwrap();
        assert!(unknown_json.contains(r#""mode":null"#), "{unknown_json}");
        assert!(unknown_json.contains(r#""profile":null"#), "{unknown_json}");
        assert_eq!(
            serde_json::from_str::<FanHeader>(&unknown_json).unwrap(),
            unknown_fan
        );
    }

    #[test]
    fn snapshot_round_trips_serde() {
        let s = sample();
        let json = serde_json::to_string(&s).unwrap();
        let back: Snapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(
            serde_json::to_value(back).unwrap(),
            serde_json::to_value(s).unwrap()
        );
    }
}
