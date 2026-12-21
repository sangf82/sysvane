# UI review

## Displays

Method: live `sysvane-ui.exe` via agent-desktop (headless) plus code read. Seen: page header, three device cards, the
Display 1 panels down to Picture/Colour header. NOT seen: Display 2 and the Cooler LCD view (headless `DoDefaultAction`
on the device cards did not switch selection and `--headed` was out of scope), so every LCD tab finding below is from
`Lcd.tsx`/`styles.css` only. Screenshots: `%TEMP%\ui\mon.png`.

Live observation that drives most of this: Display 1 and Display 2 are both "AL258Q 2560x1440 320 Hz, Brightness 70
Contrast 50", and the Cooler LCD card uses the same monitor glyph, in the same row, with the same "dot + status" line.

### Ranked findings

**S1. The LCD looks like a third monitor (the owner's complaint).**
- `Displays.tsx:294,313-314`, `Lcd.tsx:25-41`, `styles.css:316-326`: `LcdCard` reuses `.mcard` and `.mscreen` (a monitor
  icon). Title "Cooler LCD" is the only cue; subtitle is the raw handshake "PM 64, SUB 3"; status "On" reads as
  "monitor is on".
- Page title, intro (`:305`) and empty text (`:316,320`) say "monitor"/"DDC/CI" for everything.
- Fix: split the row into two labelled groups, "Monitors" (DDC/Windows) and "Cooler LCD (USB)". LCD card gets its own
  glyph (cooler/fan-plate, not a screen), a "USB" tag, and subtitle "Levita Vision, 1600 x 720" instead of PM/SUB. Move
  PM/SUB to a tooltip or Settings > About.

**S1. Two identical monitors cannot be told apart, and Identify is buried.**
- `Displays.tsx:97-110`: label is `display || model`, so "Display 1/2" is the only difference. `:199-205` Identify sits in
  the "Display" panel and only shows `gpuColour`; it is not on the card.
- Fix: put an Identify icon button on each monitor card (always visible, aria-label "Identify Display 1"); show the
  Windows display number and a primary badge; keep the dim-3x behaviour.

**S2. Monitor settings are one long scroll of 5 panels with overlapping ownership.**
- Profiles (`:176`, "Monitor settings only") vs per-control values below: it never says what a profile contains (DDC
  picture + colour? Resolution? GPU colour?). Same word "Profiles" is the LCD tab name (`Lcd.tsx:197`) with a different
  meaning (saved theme). Same word "Profile name", "Apply", "Save" in two places.
- "Display" panel (`:193`) is Windows mode (resolution/Hz/rotation); "Picture" is DDC; "Colour" is DDC or GPU.
  The source "Set by Windows" / "over DDC/CI" is a grey 12 px caption, jargon for most users.
- Fix: group by who applies it, with a one-line plain caption: "Screen (Windows): resolution, refresh, rotation" /
  "Monitor (its own menu, DDC/CI): brightness, contrast, volume, colour" / "Graphics card (software): gamma, tint".
  Move Profiles to the page footer of the monitor view and list what it stores.

**S2. DDC colour vs GPU colour shown as a segmented toggle that hides one of two active layers.**
- `:240-248,172`: both stay in force; "Monitor (DDC)" / "Graphics card" only picks what is shown. A user who set RGB
  gains then flips to GPU sees "Red/Green/Blue" again with no sign the other is live. Only a text note at `:268`
  mentions it, and not in the GPU direction. Default selection (`:172`) silently changes with state.
- `GPU` list (`:22-29`) repeats Brightness and Contrast, which also exist in Picture (`:13-14`). Three brightnesses,
  two contrasts on one screen.
- Fix: do not toggle; show two stacked sub-sections under Colour, "Monitor colour" and "Graphics card colour
  (software)", the second collapsed by default with a "Changed" chip when not neutral. Rename GPU sliders to "Software
  brightness / contrast", or drop them from this page and keep gamma + RGB only.

**S2. LCD page: tabs and the "Edit layout" mode overlap.**
- `Lcd.tsx:194-198,339`: tabs are Theme / "Brightness and carousel" / Profiles; inside Theme another tab row
  Background / Overlay (`:365`), and "Edit layout" lives under the preview (`:301-335`) but forces Theme > Overlay
  (`:326-327`) and its controls render in the Overlay tab (`:414-462`). Three tablists on one view; two of them use
  `role=tablist` with `.seg` look, so levels are indistinguishable.
- "Profiles" tab (`:510`) saves a *theme*; Theme tab also has a "Theme" dropdown (`:352`) and Profiles has an "Apply"
  chip list (`:529`) that does the same `send("profile")` as the dropdown. Two controls, same action. "Apply" label
  collides with the layout "Apply" (`:306`).
- Fix: one tab level: Theme | Layout | Playback. Theme = picker + background upload. Layout = Edit layout (the current
  Overlay editing, entered by selecting the tab, no extra mode button). Playback = brightness + carousel. Fold
  "Save as" into Theme as "Save theme as..." and delete the chip list.
- Rename: "Brightness and carousel" -> "Playback" ; "Overlay" -> "Cards" ("Overlay" says nothing to users).

**S2. Enable switch and failure states.**
- `Lcd.tsx:215`: "Show on the LCD" is inside the panel header with the description; Off state leaves preview and every
  tab live, so edits seem to apply. `:217` only shows an error text, no disabled state on tabs, no "not found / plug in
  USB / run as admin" help. Background upload note says "needs administrator" (`:410`) but the button is not disabled
  when not elevated.
- Monitor failure: card says "Not answering" (`:113`) but Settings falls to an empty section with only `why`
  (`:161,278`); no Retry besides global Scan.
- Fix: when off or failed, dim the tabs (`aria-disabled`) with a one-line reason and the next step; add a per-device
  "Retry" button beside the status.

**S3. Naming and copy.**
- `Displays.tsx:305`: intro is a safety disclaimer, not a purpose statement. Move the disclaimer to a footnote.
  "Scan" (header `:307`) and "Scan" for themes folder (`Lcd.tsx:359`) are two different scans; rename the second
  "Rescan themes folder".
- "Reading the monitor..." (`:113`, `:175`) shown with a green-less dot; no timeout. "Set by Windows" (`:198`) reads
  like a lock; use "Windows display settings".
- "Brightness" is the label for four unrelated things (DDC, GPU, LCD, card status). Prefix in the card status only
  where ambiguous; LCD uses "LCD brightness".
- `i18n.ts:269` "Màn hình LCD tản nhiệt" is a long exact translation of "Cooler LCD" that clips in the card
  (`.mtext > span` ellipsis, `styles.css:324`); the bold title `.mtext b` has no truncation rule. Use "LCD tản nhiệt".
- Mixed spelling: "Colour" (UK) is user-facing and keys such as "Colour from"; ensure vi and en agree on one ("Màu").

**S3. Keyboard, labels, semantics.**
- Device cards are `button[aria-pressed]` and Windows UIA exposes them as `switch` (snapshot), so a screen reader
  says "switch" for a selector. Use `role=radio` in a `radiogroup` (arrow keys) with `aria-checked`.
- `Lcd.tsx:223` preview is `role=application` with a 150-char label; keep the label short and put the keys in
  `aria-describedby`. Tabs lack arrow-key handling (`:341,367`) and `aria-controls`.
- `Slider.tsx:31` range and number share a label stem but the number box is announced "Brightness value"; fine. Track
  uses `linear-gradient` (`styles.css:339`) as a hard-stop fill; DESIGN.md bans gradients, replace with a fill
  element or `accent-color`.
- `.lchips button` (`styles.css:380`) padding 2px sm: hit area under 24 px; raise to the 32 px used by `.btn`.

**S4. Polish.**
- Card thumbnail tint from `seen()` (`:90-94`) is a derived estimate, not a measurement; fine, but do not imply
  colour accuracy; the LCD card thumbnail should show the real preview frame instead of a grey box.
- Two cards on a 3-column grid leave unequal widths when one has long text; fix min widths.
- Status "dot" green for "On" on LCD and for "brightness readable" on monitors: same colour, different meaning.

### Proposed structure (agreed 2026-11-17: grid landing, then a second-level list)

```
Landing (2+ devices)                                  [Rescan devices]
MONITORS (this PC, DDC/CI)
+---------------------+ +---------------------+
| [mon] Display 1     | | [mon] Display 2     |
| AL258Q 2560x1440    | | AL258Q 2560x1440    |
| * Reading OK        | | * Reading OK        |
+---------------------+ +---------------------+
COOLER (USB)
+---------------------+
| [usb] Cooler LCD    |
| Levita Vision       |
| * On                |
+---------------------+
One device only: skip the landing, open it directly.

Device open: [main sidebar] [device list, narrow] [main screen]
 device list: "All devices" on top, then icon + short name + status dot.
 Collapsible with the same chevron as the main sidebar; auto-collapses on a narrow window.

Monitor main screen (most used first)
 Profiles   Apply [list]  Save as [____]   "Stores: picture + colour"
 Picture    Brightness | Contrast | Volume          (DDC)
 Colour     DDC: preset, RGB gain          (stacked, not a switch)
            Graphics card: gamma/RGB, collapsed + "Changed" chip
 Display    Resolution | Refresh | Rotation (Windows)

LCD main screen
 [ preview ]                          Show on LCD [switch]
 Theme | Layout | Playback           (one tab level; disabled + reason when off/failed)
```

Build order: (1) group + glyph + USB tag, model name instead of PM/SUB; (2) landing grid + device list; (3) LCD tabs; (4) monitor panels.

## Settings

Reviewed from code only: the owner's sysvane-ui.exe window is minimized (screenshot refused, a click on the Settings nav timed out). I did not restore or focus it. Not verified visually: rendered spacing, the sidebar collapsed state, light theme.

Findings, ranked:

1. Order is by author history, not by use. Settings.tsx:27-89 runs About, Appearance, Startup, Test device, Licences. Often-used (language, theme, start with Windows) sit below About; the update check leads the page.
2. Test device is a debug block shown to normal users whenever the core exposes a `fake` device (Settings.tsx:72-83). A bare 0-100 slider named "Level" with no hint. Gate it behind a dev flag or tuck it under an "Advanced" fold.
3. Every row is label-left, control-right across the full page width (styles.css:55, :100 `--page-max` 1360px). On a wide, centred page the label and its control end up 1000+ px apart and the eye loses the row. Cap the settings column (about 640-720px) or make rows a 2-column grid.
4. Rows have no helper text and no row separators: `.row` is only a flex line (styles.css:55) inside a `.section` with gap `--md` (:108). Nothing says what "Start with Windows" does, or that auto language and theme follow Windows. Add a muted 12px description line under the label (the `.muted` style exists, :51).
5. The update row mixes three states in one label (Settings.tsx:36): "Updates", "SysVane x is available.", "You have the latest version." The button reuses `.theme` (styles.css:74), a sidebar-chip style, so it is ghost-grey even when an update exists. Show Version, status and action as one row; when an update exists the action is the primary action (`.primary`, emerald), per DESIGN.md.
6. Version sits as its own row (:31-34) with "-" while loading and no copy action. Merge into the update row ("Version 0.0.5 . up to date").
7. Licences is a lone paragraph (:84-89), last, and names only PawnIO. The string is 140 chars of licence jargon (i18n.ts:18). Make it a labelled row "CPU temperature driver: PawnIO by namazso" with the licence as a muted second line, and add the SysVane licence/source link.
8. Privilege/administrator, diagnostics, and a "reset to defaults" are absent: no admin state, no log path, no version of the core. The CPU temperature notice lives elsewhere, so a user cannot tell from Settings why CPU temp is missing. A read-only "Status" block (admin yes/no, core version, PawnIO present) would answer it. Needs data: name a `core` status control, not a UI change; stop at the field name.
9. Errors: one shared `sendError` (:16) is shown under Startup only (:70), so a failed Test device command shows its error in the wrong section state. Keep one error line per row, `role="alert"` is already right.
10. States: Switch is `disabled` when no core (:68) with no reason shown. Add "Core not running" as the row description. Check-for-updates `busy` is good; add `aria-live="polite"` to the status text so "latest version" is announced.
11. a11y/keyboard: `<span>` labels are not tied to controls (:32, :54, :58, :67, :78); the switch and range get `aria-label` but the visible text does not label them. Use `<label>` or `aria-labelledby`. Sections use `<section>` with `<h2>` but no `aria-labelledby`. The range has no visible value (:79).
12. Strings: i18n "auto" renders lowercase ("tự động"/"auto") as an option label; "Level" is vague; "Test device" has no explanation. "Licences" (British) vs UI elsewhere: pick one spelling. vi strings exist for all current keys (i18n.ts:7-34); new keys need both.
13. Consistency with the shell: page already centres and has `padding: --xl` (styles.css:100). Settings has no `.phead` wrapper like other pages (Settings.tsx:26 uses a bare h1). Use the same header so the heading aligns when the sidebar collapses.

Decision: two levels do not fit. Settings has about 8 items, so tabs would hide most of them. Use one scrolling column of grouped sections with a left in-page anchor list (sticky, 140px, collapses away under 1000px like `.two`).

```
Settings                                  (.phead)
 General      | General
 Appearance   |  Start with Windows            [switch]
 Updates      |   Runs the tray at sign-in.
 System       |  Language                      [Auto v]
 Advanced     |  Theme                         [Auto v]
 About        | Updates
              |  SysVane 0.0.5 . up to date    [Check for updates]
              | System        (read-only)
              |  Administrator  No  . CPU temp: PawnIO ok
              |  Core 0.0.5 . log folder   [Open]
              | Advanced   (collapsed; Test device only in dev)
              | About
              |  SysVane licence . PawnIO by namazso (GPL-2.0 / LGPL-2.1)
```

Build order:
1. Reorder sections to General (startup, language, theme), Updates, About; move Version into the update row; no new data.
2. Add `.setting` row (label + muted description, control right) and cap the column at about 680px; replace the bare `.row`.
3. Make the update action `.primary` when `update` is set; add `aria-live` and `<label>` wiring; one error line per row.
4. Fold Test device into collapsed Advanced, shown only when `fake` exists (later: dev flag).
5. Add the sticky anchor list (plain `<a href="#id">`, no router) and the `.phead`; hide under 1000px.
6. Name the core fields for the System block (admin, core version, PawnIO present, log path) for rust-core; build the block after they land.
7. Licences row rewrite; add vi strings for every new key.
