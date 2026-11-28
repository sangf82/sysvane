# M7 Fan: mandatory safety review (before any Super I/O code)

Status: **proposal for owner sign-off**. No code exists. Phase 2A may start only after the owner accepts the invariants in §1 to §4 and the placeholder numbers in §2 and §3 are replaced by owner-confirmed values. Reason: a fan that stops under load, or a pump at 0%, can damage the CPU or the AIO. Super I/O writes have no undo: the last PWM value stays after a crash, BSOD or power loss.

Inputs: `docs/devices/fan/research.md` (this folder), `AGENTS.md` (hardware safety), `core/src/modules/mod.rs` (`Module` trait, watchdog), `core/src/modules/config.rs` (config load falls back to `Default`), `core/src/modules/fake.rs` (the test pattern).

## 1. Invariants that always hold (code, not config)

1. **Header types are closed.** `FanKind = Pump | CpuFan | ChassisFan`. A fan with no type is never controlled. Unknown types in a file are rejected, never mapped.
2. **Hard floors are constants in the core.** `PUMP_FLOOR` and `CPU_FAN_FLOOR` are `const` values in the fan module, not in TOML and not in the wire. A corrupt TOML, a bad UI value, a `Vcp`-style raw value or a test fixture can all fail to lower them. A value below the floor is **clamped up** to the floor, and a log line is written. Pump and CPU fan can never be commanded to 0% or to a value below their floor, by any path.
3. **The `Module::set` path enforces §1.2 itself**, not the UI. The UI never talks to hardware (`AGENTS.md`), so the core validates every command.
4. **No flag unlocks a write.** Like the monitor's guarded VCP write, every fan PWM write goes through one function. No `SYSVANE_ALLOW_UNSAFE`-style bypass is added.
5. **Never guess a value before reading it.** Before the first PWM write, read the current mode register and store it. No write to a register whose read failed.
6. **Startup starts safe.** If a previous run crashed in manual mode, the core puts every managed fan back to BIOS mode on start, before any reading or curve is applied (see §3).

## 2. Hard duty floors and emergency override (values to confirm)

| Kind | Floor (min duty) | Rule | Status |
|---|---|---|---|
| Pump | **placeholder 60%** | Never below the floor, even at idle. Never 0% | Owner must confirm the AIO's minimum from its spec sheet. Until then Phase 3 is blocked for pumps |
| CPU fan | **placeholder 20%** | Never below the floor. A stalled CPU fan is caught by the critical override (§2.2) | Owner to confirm |
| Chassis fan | 0% allowed | Stop allowed. Still bounded to 0..=100 | Owner to confirm |

**Critical thermal override.** The reading is the CPU package temperature (`TempKind::Cpu`, `cputemp.rs`), and also any sensor the module is told is critical.
- **≥ 85 °C** (placeholder): every managed fan, including the pump, is set to **100%**, and the module stays in manual mode until the temperature is below **75 °C** for 10 s (hysteresis). The threshold is a constant in the core.
- The override wins over the curve, the UI and any profile. It is not disabled by a setting.

**Stale or missing temperature.**
- At startup, if no temperature is available (PawnIO not installed, which is the state on this PC today, or a read fails), the module **never takes control**. Fans stay in BIOS mode, and `Device.error` says so.
- While controlling, if no new reading for **5 s** (placeholder, matches `DEADLINE`), the module sets every managed fan to **100%** and immediately calls `restore_bios_auto`, so BIOS Q-Fan regains control at once even if the core exits next. A missing sensor is treated as hot.
- Curve control is re-entered only after **10 s of continuous valid readings** (placeholder) from a settled state. Until then the module takes no control. Start-up is the same: no control before 10 s of valid readings.
- **Emergency steps bypass the rate limiter.** The critical override, the stale failsafe and the floor clamps take effect in the same tick. The 10%/s limit applies only to normal curve transitions, never delays a safety step-up.
- A failed PWM write marks the device failed and reverts to BIOS mode.

## 3. Dead-man switch and revert

`Drop`, panic hooks and clean shutdown cannot be relied on: `TerminateProcess`, a BSOD, power loss or a hung module thread (the `Host` watchdog only reports "not answering", `mod.rs`) never run them. So:

1. **Every value written must be safe to keep indefinitely.** A fan at 100% is safe. A fan at a curve value is not, if the curve stops updating. Therefore the module writes the **mode register** and a **curve/duty** only while the watchdog is live, and the core restores the saved mode register on:
   - a clean stop (`Host::stop` → `Drop`, already in the `Module` contract),
   - a panic hook (set in the core's main),
   - a shutdown or logoff message,
   - the next start (§1.6), which covers crashes and BSODs.
2. **Watchdog hang.** If `Host::device().busy` runs past `DEADLINE`, the fan module cannot revert itself. The core's supervisor must restore BIOS mode from **another thread**. That supervisor path is a Phase 3 requirement; it is not built in Phase 2A.
3. **Sleep and resume.** After S3 resume, re-read every mode register before applying anything (the `reapply` contract). Do not write a stored value from before sleep.
4. **Restore source.** The stored mode bytes are read from the chip at start-up (invariant §1.5), not from a config file. A config file cannot tell the core what the BIOS mode is.

## 4. Curve validation (TOML, rejected by default)

- File: `%ProgramData%\SysVane\config\fan.toml`, with `serde(deny_unknown_fields, default)` like `fake.rs`.
- `config::load` returns `Default` on any parse error. So **the default must be BIOS mode with no curve**. A corrupt file therefore means "no software control", never a curve.
- Points: 2 to 8 `(temp_c, duty)` pairs.
  - `temp_c` strictly increasing, finite, within 20..=100 °C.
  - `duty` within `floor..=100` for its kind, non-decreasing with temperature.
  - Reject NaN/infinite and any value outside the ranges above.
- Hysteresis: a change is applied only when the temperature moves **≥ 2 °C** past the last applied point (placeholder), and duty changes at most **10 points per second** (placeholder), so a noisy reading cannot cause a fan to hunt or step to 0.
- Any failing rule rejects the **whole** curve, logs one line, and keeps BIOS mode. Partial curves are never applied.
- A new `fan.toml` is written only through `config::write_atomic`, so a crash leaves the old or new file.

## 5. Phased rollout

**Phase 2A: pure logic, zero hardware, zero `wire/` edits.**
- A pure curve/safety engine (`core/src/modules/fan/` pure functions: floor clamp, override, stale check, curve validation, hysteresis, rate limit).
- A `FakeFanBackend` implementing the same trait as the real backend, following `Fake` (`fake.rs`) and the `Probe` tests in `mod.rs`.
- Tests: floor clamp on every path (corrupt TOML, out-of-range duty, UI-style value); override at 85 °C; stale-sensor timeout; startup with no temperature stays in BIOS mode; curve rejection cases; hysteresis and rate limit; revert on `Drop` and on a hung module.
- No `wire/` or `desktop/` edits. No `DeviceId`/`ControlId` additions.

**Phase 2B: read-only RPM and temperature probe.**
- Gate: ASUS fan services stopped by the owner (research §5 step 3), `PawnIOLib.dll` present, module verified (§5 step 4 of the research).
- Writes allowed: **only** the chip-ID enter/exit sequence, the logical-device select, and the HWM **index and bank-select** registers, as an explicit allowlist. Each write is checked against that list at one function, under the ISA-bus mutex `Global\Access_ISABUS.HTP.Method`. Never a PWM, mode or any other register.
- Reads only: tach and temperature registers. The register list comes from the chip datasheet, not from memory.
- Stop and report if the chip ID is unknown or the PawnIO module fails its signature check.
- Output: RPM only, shown in the UI. No control.

**Phase 3: guarded PWM writes, only after owner header confirmation.**
- Pre-conditions: owner has confirmed the header map (research §7 Q1), pump and CPU floors (§2), the supervisor revert from §3.2 is built and tested with a fake hang, and the ASUS stack is gone or proven inactive.
- Writes allowed: the PWM duty and mode registers for the confirmed headers only. The write function refuses any other register.
- Still no `SYSVANE_ALLOW_UNSAFE`. A failing check disables the backend and reverts to BIOS mode.

## 6. Proposed `wire/` contract (sketch, markdown only, not implemented)

Reuse the existing shapes (`DeviceId`, `ControlId`, `ControlValue`, `Control`, `Device`). Do not add fan-specific types to the snapshot.

```text
DeviceId::Fan(u8)            one module per Super I/O chip; u8 = index in scan order
                              (mirrors DeviceId::Monitor(u8); decide at Phase 2A)

ControlId::FanMode           Text("bios" | "curve")   default "bios"; Bool not used
ControlId::FanCurve          Text(curve as TOML/JSON, validated in core) ; saved to fan.toml
ControlId::FanSpeed(u8)      Int(0..=100)  manual duty; refused for Pump and CpuFan below floor
                              (Vcp-like indexed variant, as ControlId::Vcp(u8) does)

Device.controls              one Control per header: Int rpm is read-only (Phase 2B)
                              -> open question: a read-only control, or Device.extras (ExtraKind)
Device.status / error        "bios only: no temperature", "PawnIO missing", "override 100%"
```

Rules for the wire side: the core returns the clamped value it actually applied, the UI never assumes it, and `wire.ts` changes with `wire/` in the same commit (`AGENTS.md`). None of this is implemented.

## 7. Owner decisions needed before Phase 2A

1. Accept the invariants in §1 and the revert design in §3.
2. Pump and CPU floors (§2): replace the 60% and 20% placeholders with the AIO and CPU-fan spec values.
3. Critical override temperature and release (§2): 85 °C / 75 °C placeholders.
4. Pump header mapping (`research.md` §7 Q1). Phase 3 cannot start without it.
5. Whether `DeviceId::Fan(u8)` or per-kind device ids are wanted (§6).
