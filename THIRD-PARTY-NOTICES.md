# Third-party notices

SysVane itself is Copyright (c) 2026 sangf82 and licensed under `AGPL-3.0-or-later` (see [`LICENSE`](LICENSE)).

## Copied source code

Every copied or derived piece keeps its copyright notice and gets a row here. Upstream GPL-3.0 sources below remain under their stated GPL-3.0 terms; Section 13 of GNU GPL v3.0 permits linking or combining them with AGPL-3.0 into a single combined work, with AGPL-3.0 section 13 applying to the combination as such.

| File in SysVane | Source repository | Source path | Commit | Copyright notice |
|---|---|---|---|---|
| `core/src/modules/rog_omni/mod.rs` | `https://github.com/ferloom/Wireless-Device-Battery-Monitor` | `src/drivers/rog_omni.rs` | `de3c4573cb48dab4ce157c938f5db15e18f96f27` | GPL-3.0-or-later (per upstream `Cargo.toml` and `README.md`), Wireless-Device-Battery-Monitor contributors (ferloom) |
| `core/src/modules/rog_omni/mod.rs` | `https://github.com/seerge/g-helper` | `app/Peripherals/PeripheralsProvider.cs`, `app/Peripherals/Mouse/AsusMouse.cs`, `app/Peripherals/Mouse/Models/KerisIIAce.cs`, `app/Peripherals/Keyboard/AsusKeyboard.cs`, `app/Peripherals/Keyboard/Models/Azoth.cs` | `ddece35f5cb3b19b46ad88db1e06d3db036f511f` | GPL-3.0-only (no "or any later version" grant in upstream `LICENSE`, `GHelper.csproj`, or cited source files), G-Helper contributors (seerge) |
| `core/src/modules/rog_omni/protocol.rs` | `https://github.com/ferloom/Wireless-Device-Battery-Monitor` | `src/drivers/rog_omni.rs` | `de3c4573cb48dab4ce157c938f5db15e18f96f27` | GPL-3.0-or-later (per upstream `Cargo.toml` and `README.md`), Wireless-Device-Battery-Monitor contributors (ferloom) |
| `core/src/modules/rog_omni/protocol.rs` | `https://github.com/seerge/g-helper` | `app/Peripherals/PeripheralsProvider.cs`, `app/Peripherals/Mouse/AsusMouse.cs`, `app/Peripherals/Mouse/Models/KerisIIAce.cs`, `app/Peripherals/Keyboard/AsusKeyboard.cs`, `app/Peripherals/Keyboard/Models/Azoth.cs` | `ddece35f5cb3b19b46ad88db1e06d3db036f511f` | GPL-3.0-only (no "or any later version" grant in upstream `LICENSE`, `GHelper.csproj`, or cited source files), G-Helper contributors (seerge) |
| `core/src/modules/rog_omni/specs.rs` | `https://github.com/ferloom/Wireless-Device-Battery-Monitor` | `src/drivers/rog_omni.rs` | `de3c4573cb48dab4ce157c938f5db15e18f96f27` | GPL-3.0-or-later (per upstream `Cargo.toml` and `README.md`), Wireless-Device-Battery-Monitor contributors (ferloom) |
| `core/src/modules/rog_omni/specs.rs` | `https://github.com/seerge/g-helper` | `app/Peripherals/PeripheralsProvider.cs`, `app/Peripherals/Mouse/AsusMouse.cs`, `app/Peripherals/Mouse/Models/KerisIIAce.cs`, `app/Peripherals/Keyboard/AsusKeyboard.cs`, `app/Peripherals/Keyboard/Models/Azoth.cs` | `ddece35f5cb3b19b46ad88db1e06d3db036f511f` | GPL-3.0-only (no "or any later version" grant in upstream `LICENSE`, `GHelper.csproj`, or cited source files), G-Helper contributors (seerge) |
| `core/src/modules/steelseries/protocol.rs`, `specs.rs`, `mod.rs` | https://github.com/Sapd/HeadsetControl | `lib/device.hpp`, `lib/devices/protocols/steelseries_protocol.hpp`, `lib/devices/steelseries_arctis_nova_3p_wireless.hpp` (plus fixes `#556` `9ab50318` and `#589` `29fde414`) | `580e62d43a1f6bb9be0c2f90a589fc68a2ae6c25` | GPL-3.0-only (per upstream `headsetcontrol.spec` and `debian/copyright`; full text in [`core/src/modules/steelseries/COPYING`](core/src/modules/steelseries/COPYING)) |

## Shipped with or downloaded by SysVane

| Component | Used for | Licence |
|---|---|---|
| [GPUI](https://github.com/zed-industries/zed) (`gpui`, `gpui_platform` 0.3.0) | GPUI UI | Apache-2.0, text in `LICENSES-THIRD-PARTY.txt` |
| [GPUI Kit](https://github.com/longbridge/gpui-kit) | GPUI UI components | Apache-2.0, text in `LICENSES-THIRD-PARTY.txt` |
| [Lucide](https://lucide.dev) icons, through GPUI Kit | GPUI UI icons | ISC (some icons MIT), text in `LICENSES-THIRD-PARTY.txt` |
| PawnIO module `AMDFamily17.bin` (`core/assets/pawnio/`) | CPU temperature | LGPL-2.1, see `core/assets/pawnio/COPYING` in the source |
| [PawnIO](https://github.com/namazso/PawnIO.Setup) setup, downloaded by the installer | CPU temperature | Driver: GPL-2.0-or-later with an exception for modules and programs that use only its IOCTL interface ([PawnIO](https://github.com/namazso/PawnIO)). Not redistributed by SysVane |
| [OpenRGB](https://codeberg.org/OpenRGB/OpenRGB), downloaded by the installer, run as a separate program | RGB | GPL-2.0 |

Other Rust crates and npm packages keep their own licences; `cargo metadata` and `desktop/package-lock.json` list them.
