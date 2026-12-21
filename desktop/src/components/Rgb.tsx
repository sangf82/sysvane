import { useEffect, useRef, useState } from "react";
import { sendCommand } from "../lib/host";
import { t, type Msg } from "../lib/i18n";
import { type ControlId, type ControlValue, type Device, type RgbDevice } from "../wire";
import { Alert } from "./Alert";
import { Dropdown } from "./Dropdown";
import { Glyph } from "./glyphs";
import { Slider } from "./Slider";
import { Switch } from "./Switch";

type Scope = "all" | "per_device" | "profile";
type Target = "all" | "scan" | number;
type Notice = { target: Target; kind: "done" | "saved" | "error" };
// One colour and mode as the user edits it; it goes to the core only on Apply. `hex` is RRGGBB without the #.
type Draft = { mode: string; hex: string; brightness: number };

const ctl = (d: Device, id: ControlId) => d.controls.find((c) => c.id === id)?.value;
const toHex = (s: string) => s.replace(/^#/, "").toUpperCase();
const clampPct = (n: number) => Math.min(100, Math.max(0, n));
const isOff = (mode: string) => mode.toLowerCase() === "off";
// Modes where OpenRGB ignores `--color` (keep in sync with `is_colorless_mode` in core/src/modules/rgb/backend.rs).
const COLORLESS_MODES = new Set([
  "off",
  "autonomous",
  "rainbow",
  "rainbow wave",
  "spectrum cycle",
  "spectrum cycle breathing",
  "spectrum cycle chase fade",
  "spectrum cycle chase",
  "spectrum cycle wave",
  "chase rainbow pulse",
  "random flicker",
  "gentle transition",
  "wave propagation",
  "color cycle",
]);
const isColorless = (mode: string) => COLORLESS_MODES.has(mode.toLowerCase());

const MODES: { value: string; label: Msg }[] = [
  { value: "static", label: "Static" },
  { value: "off", label: "Off" },
  { value: "breathing", label: "Breathing" },
  { value: "rainbow", label: "Rainbow" },
  { value: "direct", label: "Direct" },
  { value: "spectrum cycle", label: "Spectrum Cycle" },
];
const PRESETS = ["3ECF8E", "FFFFFF", "FFB347", "38BDF8", "EF4444", "A855F7"];
const FALLBACK_MODES = ["Static", "Off", "Breathing", "Direct"];

/** The core's "mode,RRGGBB,brightness"; a missing part falls back to static, the accent green, 100. */
const parseAll = (s: string): Draft => {
  const [mode, hex, bright] = s.split(",");
  const pct = bright != null && bright !== "" ? Number(bright) : 100;
  return { mode: mode || "static", hex: toHex(hex || "3ECF8E"), brightness: clampPct(Number.isFinite(pct) ? pct : 100) };
};
const baseOf = (dev: RgbDevice): Draft => ({ mode: dev.mode, hex: toHex(dev.color), brightness: dev.brightness });

function ColorField({ hex, onHex }: { hex: string; onHex: (hex: string) => void }) {
  return (
    <div className="rgb-color">
      <input type="color" aria-label={t("Color")} value={`#${hex}`} onChange={(e) => onHex(toHex(e.target.value))} />
      <span className="rgb-hex">#{hex}</span>
      <div className="rgb-swatches" role="group" aria-label={t("Preset colors")}>
        {PRESETS.map((p) => (
          <button key={p} type="button" title={`#${p}`} aria-label={`#${p}`} aria-pressed={hex === p} style={{ background: `#${p}` }} onClick={() => onHex(p)} />
        ))}
      </div>
    </div>
  );
}

/** The lighting profile through OpenRGB: on/off, the profile to apply, why it did not run, and the control of the services that hold the lights. The core checks every call. */
export function RgbSettings({ d, admin }: { d: Device; admin: boolean }) {
  const [error, setError] = useState<string | null>(null);
  const [confirmTake, setConfirmTake] = useState(false);
  const [pending, setPending] = useState<Target | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const sawBusy = useRef(false);
  const on = ctl(d, "enable") === true;

  const send = (control: ControlId, value: ControlValue, target?: Target) => {
    setError(null);
    if (target !== undefined) {
      setNotice(null);
      setPending(target);
      sawBusy.current = false;
    }
    sendCommand(d.id, control, value)
      .then(() => {
        // When Lighting is off, Apply saves immediately without launching OpenRGB.
        if (target !== undefined && target !== "scan" && !on) {
          setPending(null);
          setNotice({ target, kind: "saved" });
        }
      })
      .catch((e) => {
        setError(String(e));
        if (target !== undefined) {
          setPending(null);
          setNotice({ target, kind: "error" });
        }
      });
  };

  // Track OpenRGB's background run via `d.busy`: when it finishes, show an animated Done or Failed pill.
  useEffect(() => {
    if (pending === null) return;
    if (d.busy) {
      sawBusy.current = true;
      return;
    }
    if (sawBusy.current) {
      const target = pending;
      setPending(null);
      sawBusy.current = false;
      setNotice({ target, kind: d.error || error ? "error" : "done" });
      return;
    }
    // Fallback if OpenRGB finished between two 1 s snapshot ticks before `d.busy` was observed.
    const id = window.setTimeout(() => {
      const target = pending;
      setPending(null);
      setNotice({ target, kind: d.error || error ? "error" : "done" });
    }, 2200);
    return () => clearTimeout(id);
  }, [pending, d.busy, d.error, error]);

  // Auto-clear "Applied" / "Saved" pills after 3 s; keep error indicators until the next action.
  useEffect(() => {
    if (!notice || notice.kind === "error") return;
    const id = window.setTimeout(() => setNotice(null), 3000);
    return () => clearTimeout(id);
  }, [notice]);

  const working = d.busy || pending !== null;
  const saved = ctl(d, "profile");
  const profiles = d.profiles;
  // The saved choice when the folder still has it; otherwise the first profile, as the LCD's theme does.
  const profile = typeof saved === "string" && profiles.includes(saved) ? saved : (profiles[0] ?? "");
  // A refusal from the core names the software or setting that holds the lights.
  const refused = !!d.error && d.error.startsWith("refused");
  const why = error ?? d.error;
  // What holds the lights now, and what SysVane stopped or turned off for this session (to be put back).
  const active = d.modes;
  const held = String(ctl(d, "take_control") ?? "").split(",").filter(Boolean);

  // The tab follows the core's scope; a click sets it at once and sends it.
  const coreScope = (ctl(d, "rgb_scope") as Scope | undefined) ?? "all";
  const [scope, setScope] = useState<Scope>(coreScope);
  useEffect(() => setScope(coreScope), [coreScope]);
  const pick = (next: Scope) => {
    setScope(next);
    send("rgb_scope", next);
  };

  // The all-devices draft is re-read only when the core's value changes, so a snapshot tick never overwrites an edit.
  const allRaw = String(ctl(d, "rgb_all") ?? "");
  const [all, setAll] = useState<Draft>(() => parseAll(allRaw));
  useEffect(() => setAll(parseAll(allRaw)), [allRaw]);

  // Per-device edits stay until the core reports the same values (after Apply), as the LCD's card edits do.
  const [devDraft, setDevDraft] = useState<Record<number, Draft>>({});
  useEffect(() => {
    setDevDraft((p) => {
      const keep = Object.entries(p).filter(([i, v]) => {
        const dev = d.rgb_devices.find((x) => x.index === Number(i));
        return dev && !(dev.mode.toLowerCase() === v.mode.toLowerCase() && toHex(dev.color) === v.hex && dev.brightness === v.brightness);
      });
      return keep.length === Object.keys(p).length ? p : Object.fromEntries(keep);
    });
  }, [d.rgb_devices]);
  const editDev = (dev: RgbDevice, patch: Partial<Draft>) =>
    setDevDraft((p) => ({ ...p, [dev.index]: { ...(p[dev.index] ?? baseOf(dev)), ...patch } }));

  const tabs: { id: Scope; label: string }[] = [
    { id: "all", label: t("All devices") },
    { id: "per_device", label: t("Per device") },
    { id: "profile", label: t("Profile") },
  ];
  const onTabKey = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const dir = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (!dir) return;
    e.preventDefault();
    const next = tabs[(tabs.findIndex((x) => x.id === scope) + dir + tabs.length) % tabs.length].id;
    pick(next);
    document.getElementById(`rgb-tab-${next}`)?.focus();
  };

  const badge = (target: Target) => {
    if (!notice || notice.target !== target) return null;
    if (notice.kind === "done") {
      return (
        <span className="rgb-badge ok" role="status">
          <Glyph name="check" size={13} />
          {target === "scan" ? t("Done") : t("Applied")}
        </span>
      );
    }
    if (notice.kind === "saved") {
      return (
        <span className="rgb-badge" role="status">
          <Glyph name="check" size={13} />
          {t("Saved")}
        </span>
      );
    }
    return (
      <span className="rgb-badge err" role="status">
        <Glyph name="x" size={13} />
        {t("Failed")}
      </span>
    );
  };

  return (
    <section className="mgroups" aria-label={t("Lighting")}>
      <div className="mpanel">
        <div className="sechead">
          <Glyph name="palette" size={16} />
          <h2>{t("Lighting")}</h2>
          <span className="muted">{t("Runs the OpenRGB profile you copied in")}</span>
          <Switch checked={on} label={t("Turn on the lighting profile")} onChange={(v) => send("enable", v)} />
        </div>
        {refused && <p className="muted">{t("Other lighting software or Windows Dynamic Lighting holds the lights. Stop it or turn Dynamic Lighting off, then turn the profile off and on again.")}</p>}
        {active.length > 0 && (
          <div className="lrow">
            <span>{t("Holding the lights")}</span>
            <div className="mfield">
              <ul className="muted">
                {active.map((n) => (
                  <li key={n}>{n}</li>
                ))}
              </ul>
              <button className="btn" disabled={!admin || working} onClick={() => setConfirmTake(true)}>
                {t("Take control")}
              </button>
              {!admin && <span className="muted">{t("Needs administrator rights.")}</span>}
            </div>
          </div>
        )}
        {held.length > 0 && (
          <div className="lrow">
            <span>{t("Stopped by SysVane")}</span>
            <div className="mfield">
              <span className="muted">{held.join(", ")}</span>
              <button className="btn" disabled={!admin || working} onClick={() => send("take_control", false)}>
                {t("Restore")}
              </button>
              {!admin && <span className="muted">{t("Needs administrator rights.")}</span>}
            </div>
          </div>
        )}

        <div className="seg" role="tablist" aria-label={t("Lighting scope")} onKeyDown={onTabKey}>
          {tabs.map(({ id, label }) => (
            <button
              key={id}
              id={`rgb-tab-${id}`}
              role="tab"
              aria-selected={scope === id}
              aria-controls={`rgb-panel-${id}`}
              tabIndex={scope === id ? 0 : -1}
              className={scope === id ? "on" : ""}
              onClick={() => pick(id)}
            >
              {label}
            </button>
          ))}
        </div>

        {scope === "all" && (
          <div id="rgb-panel-all" role="tabpanel" aria-labelledby="rgb-tab-all" className="ltab">
            <div className="lrow">
              <span>{t("Mode")}</span>
              <Dropdown label={t("Mode")} value={all.mode} onChange={(mode) => setAll((a) => ({ ...a, mode }))} options={MODES.map((m) => ({ value: m.value, label: t(m.label) }))} />
            </div>
            {!isOff(all.mode) && (
              <>
                {!isColorless(all.mode) && (
                  <div className="lrow">
                    <span>{t("Color")}</span>
                    <ColorField hex={all.hex} onHex={(hex) => setAll((a) => ({ ...a, hex }))} />
                  </div>
                )}
                <Slider label={t("Brightness")} value={all.brightness} send={(brightness) => setAll((a) => ({ ...a, brightness }))} />
              </>
            )}
            <div className="rgb-actions">
              <button
                className="btn primary"
                disabled={working}
                aria-busy={pending === "all"}
                onClick={() => send("rgb_all", `${all.mode},${all.hex},${all.brightness}`, "all")}
              >
                {pending === "all" && <span className="spinner" aria-hidden />}
                {pending === "all" ? t("Applying…") : t("Apply")}
              </button>
              {badge("all")}
              {!on && <span className="muted lhint">{t("Changes are saved and apply once Lighting is turned on.")}</span>}
            </div>
          </div>
        )}

        {scope === "per_device" && (
          <div id="rgb-panel-per_device" role="tabpanel" aria-labelledby="rgb-tab-per_device" className="ltab">
            <div className="rgb-actions">
              <button className="btn" disabled={working} aria-busy={pending === "scan"} onClick={() => send("scan", true, "scan")}>
                {pending === "scan" ? <span className="spinner" aria-hidden /> : <Glyph name="scan" />}
                {pending === "scan" ? t("Scanning…") : t("Scan devices")}
              </button>
              {badge("scan")}
              {!on && <span className="muted lhint">{t("Changes are saved and apply once Lighting is turned on.")}</span>}
            </div>
            {active.length > 0 && <p className="muted lhint">{t("Take control above before scanning devices.")}</p>}
            {d.rgb_devices.length === 0 && <p className="muted lhint">{t("Install OpenRGB 1.0 or later to C:\\Program Files\\OpenRGB\\, then press Scan devices.")}</p>}
            {d.rgb_devices.map((dev) => {
              const v = devDraft[dev.index] ?? baseOf(dev);
              return (
                <div key={dev.index} className="rgb-dev">
                  <div className="rgb-dev-head">
                    <span className="rgb-idx">#{dev.index}</span>
                    <b>{dev.name}</b>
                  </div>
                  <div className="lrow">
                    <span>{t("Mode")}</span>
                    <Dropdown
                      label={t("Mode")}
                      value={v.mode}
                      onChange={(mode) => editDev(dev, { mode })}
                      options={(dev.modes.length > 0 ? dev.modes : FALLBACK_MODES).map((m) => ({ value: m, label: m }))}
                    />
                  </div>
                  {!isOff(v.mode) && (
                    <>
                      {!isColorless(v.mode) && (
                        <div className="lrow">
                          <span>{t("Color")}</span>
                          <ColorField hex={v.hex} onHex={(hex) => editDev(dev, { hex })} />
                        </div>
                      )}
                      <Slider label={t("Brightness")} value={v.brightness} send={(brightness) => editDev(dev, { brightness })} />
                    </>
                  )}
                  <div className="rgb-actions">
                    <button
                      className="btn primary"
                      disabled={working}
                      aria-busy={pending === dev.index}
                      onClick={() => send("rgb_device", `${dev.index},${v.mode},${v.hex},${v.brightness}`, dev.index)}
                    >
                      {pending === dev.index && <span className="spinner" aria-hidden />}
                      {pending === dev.index ? t("Applying…") : t("Apply")}
                    </button>
                    {badge(dev.index)}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {scope === "profile" && (
          <div id="rgb-panel-profile" role="tabpanel" aria-labelledby="rgb-tab-profile" className="ltab">
            {profiles.length > 0 ? (
              <div className="lrow">
                <span>{t("Profile")}</span>
                <Dropdown label={t("Profile")} value={profile} onChange={(v) => send("profile", v)} options={profiles.map((p) => ({ value: p, label: p }))} />
              </div>
            ) : (
              <p className="muted">{t("No lighting profiles yet. Copy an .orp file exported from OpenRGB into %ProgramData%\\SysVane\\rgb\\profiles\\, then press Scan.")}</p>
            )}
            <div className="rgb-actions">
              <span className="muted lhint">{t("After copying a profile in, scan to list it")}</span>
              <button className="btn" disabled={working} aria-busy={pending === "scan"} onClick={() => send("scan", true, "scan")}>
                {pending === "scan" ? <span className="spinner" aria-hidden /> : <Glyph name="scan" />}
                {pending === "scan" ? t("Scanning…") : t("Scan")}
              </button>
              {badge("scan")}
            </div>
          </div>
        )}

        {why && <p className="problem" role="alert">{error ? t("Could not change this: {why}", { why }) : t("Lighting did not run: {why}", { why })}</p>}
      </div>
      <Alert
        open={confirmTake}
        onClose={() => setConfirmTake(false)}
        title={t("Stop the other lighting software?")}
        confirm={{
          label: t("Take control"),
          busy: false,
          onClick: () => {
            setConfirmTake(false);
            send("take_control", true);
          },
        }}
      >
        <p>{t("Only these are stopped or turned off, and only for this session. Nothing is uninstalled, and Restore brings them back at any time.")}</p>
        <ul>
          {active.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      </Alert>
    </section>
  );
}
