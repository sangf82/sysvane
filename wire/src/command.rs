use crate::id::{SettingKey, StableId};
use serde::{Deserialize, Serialize};

/// Every device the core can be told to change. A command names one of these, never a free string.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Debug)]
#[serde(rename_all = "snake_case")]
pub enum DeviceId {
    /// The core itself: settings that live in the core, such as starting with Windows.
    Core,
    /// Test device with no hardware behind it. Only debug builds register it.
    Fake,
    /// A DDC/CI monitor, numbered in the order Windows listed them at the last scan.
    Monitor(u8),
    /// The Levita Vision LCD. Off until `ControlId::Enable` turns it on.
    Lcd,
    /// OpenRGB lighting, run as an external `openrgb.exe`. Off until `ControlId::Enable` turns it on.
    Rgb,
    /// A motherboard/controller fan chip, numbered in scan order. Read-only in this protocol version:
    /// while read-only, the core refuses every command targeting `Fan(_)` before reaching any module and
    /// reports the refusal on `DeviceId::Core`'s `error`. UIs should display `FanHeader.write_denied_reason`.
    Fan(u8),
    /// Any dynamic device or paired logical child addressed by a validated `StableId`.
    /// JSON: `{"id": "hid:0b05:1ace"}` or `{"id": "hid:0b05:1ace#pid-1b05"}`.
    Id(StableId),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ControlId {
    Autostart,
    /// 0 to 100. The fake device refuses anything else.
    Level,
    /// Monitor settings. The value is checked against the maximum the monitor reports.
    /// LCD: brightness 0 to 100.
    Brightness,
    Contrast,
    ColorPreset,
    RedGain,
    GreenGain,
    BlueGain,
    /// Apply the profile named by a `Text` value. Only the setting's own codes are written.
    /// LCD: shows the theme named by the `Text`; `Device.profiles` lists them.
    /// RGB: applies the `.orp` profile named by the `Text` (saved as the choice, scope `profile`); `Device.profiles` lists them.
    Profile,
    /// Save the monitor's current settings as a profile named by a `Text` value.
    /// LCD: saves the shown theme (with moved cards and background) as a local theme of that name.
    SaveProfile,
    /// Core: detect monitors again (`Bool(true)`), for one plugged in or woken after the core started.
    /// LCD: reads the themes folder again (`Bool(true)`), after a theme folder was copied in.
    /// RGB: reads the profiles folder, the running RGB services and, when no conflict holds the lights, OpenRGB's
    /// controllers again (`Bool(true)`). Controllers are listed even while RGB is off.
    Scan,
    /// Resolution and refresh rate as `Text("2560x1440@165")`, one of `Device.modes`. Temporary until kept.
    DisplayMode,
    /// `Bool(true)` keeps a trial display mode, `Bool(false)` reverts it now. While a trial runs, the
    /// monitor reports this control as the whole seconds left before the core reverts it by itself.
    KeepDisplayMode,
    /// Quarter turns clockwise from landscape, `Int(0..=3)`. A trial like `DisplayMode`, kept the same way.
    Orientation,
    /// Colour through the GPU gamma ramp, for any monitor: each `Int(0..=100)`. Brightness, contrast and
    /// gamma are unchanged at 50, the channel gains at 100.
    GpuBrightness,
    GpuContrast,
    GpuGamma,
    GpuRed,
    GpuGreen,
    GpuBlue,
    /// Every GPU colour value back to neutral (`Bool(true)`).
    GpuReset,
    /// Dims the monitor three times through the GPU gamma ramp (`Bool(true)`), to tell monitors apart.
    Identify,
    /// A monitor image setting by VCP code, for a code the monitor lists beyond the named ones, such as
    /// volume or 6-axis saturation. A percentage of its maximum; the core takes only listed, allowlisted codes.
    Vcp(u8),
    /// LCD and RGB: `Bool` turns the module on or off and keeps the choice. Off is the default and nothing is applied.
    Enable,
    /// LCD: seconds between themes of the carousel, `Int` 0 (off) or 5 to 3600.
    Carousel,
    /// LCD: the carousel themes as `Text` names joined by commas; each must exist.
    CarouselThemes,
    /// LCD: a background image or GIF as `Text`, a path relative to the themes folder.
    Background,
    /// LCD: `Text` with the absolute path of an image the user picked. The core opens it itself, accepts only a local png, jpg or gif of
    /// up to 8 MB, copies it into its themes folder and makes it the background; it needs write access there (administrator).
    ImportBackground,
    /// LCD: `Text("card,x,y")` moves a card of the shown theme; `Text("card,x,y,size")` also sets its font size (8 to 400).
    MoveCard,
    /// LCD: a lease, not a switch. `Bool(true)` keeps the preview on for about 10 s; the UI repeats it about every 4 s,
    /// so a UI that died stops it. `Bool(false)` ends it now. The core then renders (the device stays closed unless `Enable` is on)
    /// and writes a small preview file, up to about five times a second.
    /// Fan: the same kind of lease, `Bool`, sent while the Fan page is on screen; about 6 s, repeated every 2 s. Fan
    /// speeds are read only while it lasts. Nothing is written to a fan.
    Preview,
    /// RGB: `Bool(true)` stops the RGB services SysVane may stop and turns Windows Dynamic Lighting off, for this
    /// session only; `Bool(false)` puts them back. A snapshot shows it as `Text`: the names SysVane stopped or
    /// disabled, comma-separated, which it can revert ("" when none).
    TakeControl,
    /// RGB: which lighting is applied, `Text("all" | "per_device" | "profile")`.
    RgbScope,
    /// RGB: one colour and brightness for every device, `Text("<mode>,<RRGGBB>,<brightness>")`, e.g. `"static,3ECF8E,100"`.
    /// Sets the scope to `all`.
    RgbAll,
    /// RGB: one detected controller, `Text("<index>,<mode>,<RRGGBB>,<brightness>")` or 6-part
    /// `Text("<index>,<mode>,<RRGGBB>,<brightness>,<speed>,<direction>")`.
    /// `speed` (`0..=100`) and `direction` may be empty; non-empty values are refused until the backend
    /// supports them. Sets the scope to `per_device`; the index must be one of `Device.rgb_devices`.
    RgbDevice,
    /// RGB: one zone of a detected controller,
    /// `Text("<device_index>,<zone_index>,<mode>,<RRGGBB>,<brightness>,<speed>,<direction>")`.
    /// `color` and `brightness` are always required and ignored when the mode does not support them;
    /// `speed` (`0..=100`) and `direction` may be empty. Once supported, sets the scope to `per_device`;
    /// currently refused before saving until the backend can apply per-zone settings.
    RgbZone,
    /// Core: low-battery warning threshold percentage, `Int(1..=50)`. Persisted in `battery.toml`.
    BatteryLowThreshold,
    /// Fan: `Text("bios" | "manual")`. Refused before reaching any module while fan support is read-only
    /// (error is reported on `DeviceId::Core`; show `FanHeader.write_denied_reason` per header).
    FanMode,
    /// Fan: multi-point curve payload (`Text`). Refused before reaching any module while fan support is
    /// read-only (error is reported on `DeviceId::Core`).
    FanCurve,
    /// Fan: manual duty (`Int(0..=100)`) for one header. Refused before reaching any module while fan
    /// support is read-only (error is reported on `DeviceId::Core`).
    FanSpeed(u8),
    /// Generic peripheral setting addressed by a validated `SettingKey` declared in `Device.extras`.
    /// Core rejects undeclared keys, read-only settings, and out-of-range values before reaching the driver.
    Setting(SettingKey),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(untagged)]
pub enum ControlValue {
    Bool(bool),
    Int(i64),
    /// A name, such as a profile's. Limited by `MAX_COMMAND_BYTES`; the module validates it.
    Text(String),
}

/// One line on the command pipe. Unknown fields are refused, and so is another protocol number.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub protocol: u32,
    pub device: DeviceId,
    pub control: ControlId,
    pub value: ControlValue,
}
