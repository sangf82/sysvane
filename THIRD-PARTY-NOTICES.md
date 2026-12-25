# Third-party notices

SysVane is licensed under AGPL-3.0 (`LICENSE`), Copyright (c) 2026 sangf82. Releases up to `v0.0.6` were published under the MIT License and stay available under it.

## Copied source code

None yet. Argus (https://github.com/Ray-lea/Argus, AGPL-3.0) and BatteryHub (GPL-3.0) may be copied from. Every copied piece keeps its copyright notice and gets a row here. GPL-3.0 code from BatteryHub is combined under section 13 of the AGPL-3.0: it stays GPL-3.0 and keeps its GPL-3.0 notice; do not relabel it AGPL-3.0.

| File in SysVane | Source repository | Source path | Commit | Copyright notice |
|---|---|---|---|---|

## Shipped with or downloaded by SysVane

| Component | Used for | Licence |
|---|---|---|
| [GPUI](https://github.com/zed-industries/zed), as [`gpui-fast`](https://github.com/longbridge/gpui-fast) | GPUI UI | Apache-2.0, text in `LICENSES-THIRD-PARTY.txt` |
| [GPUI Kit](https://github.com/longbridge/gpui-kit) | GPUI UI components | Apache-2.0, text in `LICENSES-THIRD-PARTY.txt` |
| [Lucide](https://lucide.dev) icons, through GPUI Kit | GPUI UI icons | ISC (some icons MIT), text in `LICENSES-THIRD-PARTY.txt` |
| PawnIO module `AMDFamily17.bin` (`core/assets/pawnio/`) | CPU temperature | LGPL-2.1, see `COPYING-PAWNIO` next to an installed SysVane, `core/assets/pawnio/COPYING` in the source |
| [PawnIO](https://github.com/namazso/PawnIO.Setup) setup, downloaded by the installer | CPU temperature | Driver: GPL-2.0-or-later with an exception for modules and programs that use only its IOCTL interface ([PawnIO](https://github.com/namazso/PawnIO)). Not redistributed by SysVane |
| [OpenRGB](https://codeberg.org/OpenRGB/OpenRGB), downloaded by the installer, run as a separate program | RGB | GPL-2.0 |

Other Rust crates and npm packages keep their own licences; `cargo metadata` and `desktop/package-lock.json` list them.
