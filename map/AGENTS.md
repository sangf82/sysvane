# SysVane System Map

Walkable edit graph for `C:\Projects\sysvane` (commit base `2edc59b`, updated 2026-12-21). The source tree stays the source of truth; this map only cites it and tracks first-order edit impact.

## Route

| Question | Open |
|---|---|
| How to read this map, universes | [CONTEXT.md](CONTEXT.md) |
| Node types & card rules | [_meta/schema.md](_meta/schema.md) |
| Changing X — what hits / does not hit | [effects/CONTEXT.md](effects/CONTEXT.md) |
| Browse nouns (`wire`, `core`, `desktop`, `runtime`) | [objects/CONTEXT.md](objects/CONTEXT.md) |
| Browse verbs (cross-process flows) | [processes/_index.md](processes/_index.md) |

## Colliding names

| Product / UI word | Code / file name | Distinction |
|---|---|---|
| Devices (page) | `desktop/src/pages/Devices.tsx` | Lists monitors, cooler LCD, and RGB together (formerly "Displays"). |
| Display / Monitor | `DeviceId::Monitor(u8)`, `core/src/modules/monitor/` | DDC/CI + Windows display mode/gamma. `Display<T>` in `core/src/modules/lcd/display.rs` is the **cooler LCD**, not a monitor. |
| Core / Host | `sysvane-core.exe` vs `Host` | `Core` is the background daemon (`DeviceId::Core`); `Host` (`core/src/modules/mod.rs`) is one watchdog thread per device module. |
| Profile | `ControlId::Profile` | Means JSON monitor presets (`monitor/profiles/`), LCD theme folders, **or** OpenRGB `.orp` files (`%ProgramData%\SysVane\rgb\profiles\`). |
| Mode | `Device.modes` | On a monitor: Windows resolutions (`2560x1440@165`). On RGB: currently blocking service names. On `RgbDevice.modes`: OpenRGB lighting modes. |
