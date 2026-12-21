---
type: object
cluster: desktop
universe: live
status: verified
entity: desktop/src/pages/Devices.tsx
description: React Devices page hosting monitor tabs, cooler LCD settings, and 3-tab RGB UI
---

# devices-ui

The Devices control surface (`desktop/src/pages/Devices.tsx`) plus `components/Rgb.tsx`, `components/Lcd.tsx`, `components/BgEditor.tsx`, and `lib/i18n.ts`. Verified 2026-12-21 against `2edc59b`.

## Why this shape

The UI never touches hardware or assumes a command succeeded before the next snapshot confirms it. All controls go through `lib/host.ts` (`sendCommand`) and reflect `d.busy`, `d.error`, and typed `i18n.ts` messages (`en`/`vi`).

## Shape

- `desktop/src/pages/Devices.tsx` — categories (`Display`, `Cooling`, `Lighting`), device splitter, top `Scan` button (triggers `core` + `rgb` scan).
- `desktop/src/components/Rgb.tsx` — 3 scopes (`all` / `per_device` / `profile`), `Take control` Alert dialog, spinner + `Applied`/`Saved`/`Failed` badges; `COLORLESS_MODES` hides `ColorField` to match `core/src/modules/rgb/backend.rs`.
- `desktop/src/components/Lcd.tsx` & `BgEditor.tsx` — theme picker, card drag/resize, preview lease.
- `desktop/src/lib/i18n.ts` — compile-checked `Msg` union (`tsc` fails if any UI key is missing).

## Connected to

- **owns:** UI drafts, tab selection, Vietnamese/English labels
- **owned-by:** `desktop/src/App.tsx`
- **joins:** `desktop/src/lib/host.ts`, `desktop/src/wire.ts`, `desktop/src/styles.css`
- **looks-like-but-is-not:** direct hardware driver (never imports native APIs)

## If you change this

- **Hits:** `desktop/src/lib/i18n.ts` (for any new label), `desktop/src/styles.css`, `desktop/src/wire.ts` (if new `ControlId`/fields), `core/src/modules/rgb/backend.rs` (if changing `COLORLESS_MODES`).
- **Does not hit:** `core/src/modules/fan/`, `docs/releases/`.

## Surfaces

| Surface | Role |
|---|---|
| `sysvane-ui.exe` | Renders on demand, exits when closed |
| `agent-desktop` | Headless accessibility testing (`--app sysvane-ui.exe`) |

## See

- Source: `desktop/src/pages/Devices.tsx`, `desktop/src/components/Rgb.tsx`, `desktop/src/components/Lcd.tsx`
