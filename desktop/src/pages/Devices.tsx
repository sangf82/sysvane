import { useEffect, useState } from "react";
import { Alert } from "../components/Alert";
import { Dropdown } from "../components/Dropdown";
import { Glyph } from "../components/glyphs";
import { LcdSettings, lcdState } from "../components/Lcd";
import { RgbSettings } from "../components/Rgb";
import { Slider } from "../components/Slider";
import { Splitter, usePersisted } from "../components/Splitter";
import { identifyMonitor, sendCommand } from "../lib/host";
import { type Msg, t } from "../lib/i18n";
import { type ControlId, type ControlValue, type Device, TICK_S } from "../wire";

type Slide = { id: ControlId; label: Msg };
const PICTURE: Slide[] = [
  { id: "brightness", label: "Brightness" },
  { id: "contrast", label: "Contrast" },
];
const GAINS: Slide[] = [
  { id: "red_gain", label: "Red gain" },
  { id: "green_gain", label: "Green gain" },
  { id: "blue_gain", label: "Blue gain" },
];
// Colour through the GPU gamma ramp, which the core offers for every display.
const GPU: Slide[] = [
  { id: "gpu_brightness", label: "Brightness" },
  { id: "gpu_contrast", label: "Contrast" },
  { id: "gpu_gamma", label: "Gamma" },
  { id: "gpu_red", label: "Red" },
  { id: "gpu_green", label: "Green" },
  { id: "gpu_blue", label: "Blue" },
];
const GPU_NEUTRAL: Record<string, number> = { gpu_brightness: 50, gpu_contrast: 50, gpu_gamma: 50, gpu_red: 100, gpu_green: 100, gpu_blue: 100 };
// Quarter turns clockwise, as Windows numbers them.
const TURNS: Msg[] = ["Landscape", "Portrait", "Landscape (flipped)", "Portrait (flipped)"];
// Codes the core offers as `{ vcp }` controls only when the monitor lists them, as a percentage.
const vcp = (code: number, label: Msg): Slide => ({ id: { vcp: code }, label });
const MORE_PICTURE: Slide[] = [vcp(0x62, "Volume")];
const MORE_COLOUR: Slide[] = [
  vcp(0x6c, "Red black level"),
  vcp(0x6e, "Green black level"),
  vcp(0x70, "Blue black level"),
  vcp(0x59, "Red saturation"),
  vcp(0x5a, "Yellow saturation"),
  vcp(0x5b, "Green saturation"),
  vcp(0x5c, "Cyan saturation"),
  vcp(0x5d, "Blue saturation"),
  vcp(0x5e, "Magenta saturation"),
  vcp(0x9b, "Red hue"),
  vcp(0x9c, "Yellow hue"),
  vcp(0x9d, "Green hue"),
  vcp(0x9e, "Cyan hue"),
  vcp(0x9f, "Blue hue"),
  vcp(0xa0, "Magenta hue"),
];

// Core label keys (vcp.rs) for the generic extras; the ones above already have their own rows and are skipped.
const EXTRA_LABEL: Record<string, Msg> = { sharpness: "Sharpness", saturation: "Saturation", hue: "Hue", display_mode: "Picture mode", volume: "Volume" };
const EXTRA_MODE: Record<number, Msg> = { 0: "Standard", 1: "Productivity", 2: "Mixed", 3: "Movie", 4: "User defined", 5: "Games", 6: "Sports", 7: "Professional", 0xa: "Demonstration", 0xf0: "Dynamic contrast" };
const SHOWN_ABOVE = new Set([...MORE_PICTURE, ...MORE_COLOUR].map(({ id }) => (id as { vcp: number }).vcp));
const modeName = (n: number) => (EXTRA_MODE[n] ? t(EXTRA_MODE[n]) : t("Mode {n}", { n }));

// MCCS colour presets. A monitor ignores one it lacks, and the next read shows what it kept.
const presets = () => ["sRGB", t("Native"), "4000K", "5000K", "6500K", "7500K", "8200K", "9300K", "10000K", "11500K", t("User {n}", { n: 1 }), t("User {n}", { n: 2 }), t("User {n}", { n: 3 })];

/** "2560x1440@165", as the core names a display mode. */
const parseMode = (m: string) => {
  const [size, hz] = m.split("@");
  return { size, hz: Number(hz) };
};
const sizeLabel = (size: string) => size.replace("x", " × ");
const same = (a: ControlId, b: ControlId) => JSON.stringify(a) === JSON.stringify(b);
const text = (d: Device, id: ControlId) => {
  const v = d.controls.find((c) => same(c.id, id))?.value;
  return typeof v === "string" ? v : undefined;
};

const isMonitor = (d: Device) => typeof d.id === "object" && "monitor" in d.id;
const key = (d: Device) => JSON.stringify(d.id);
const num = (d: Device, id: ControlId) => {
  const v = d.controls.find((c) => same(c.id, id))?.value;
  return typeof v === "number" ? v : undefined;
};

/** A white point as R/G/B gains (0–100) and a brightness push it, relative to the strongest channel. */
function white(gains: (number | undefined)[], brightness = 100): [number, number, number] | undefined {
  const [r, g, b] = gains;
  if (r == null || g == null || b == null) return undefined;
  const top = Math.max(r, g, b, 1);
  const light = 0.35 + 0.65 * (brightness / 100);
  return [r, g, b].map((v) => (v / top) * light) as [number, number, number];
}
const rgb = (w: [number, number, number] | undefined) => w && `rgb(${w.map((v) => Math.round(v * 255)).join(" ")})`;
/** The monitor's own white point (DDC gains and brightness), from values read back only. */
const monitorWhite = (d: Device) => white(GAINS.map(({ id }) => num(d, id)), num(d, "brightness"));
/** The graphics card's white point for this display (gamma-ramp gains and brightness, 50 = unchanged). */
const gpuWhite = (d: Device) => white(["gpu_red", "gpu_green", "gpu_blue"].map((id) => num(d, id as ControlId)), 50 + (num(d, "gpu_brightness") ?? 50));
/** What reaches the eye: the card's colour shown through the monitor's. */
function seen(d: Device) {
  const m = monitorWhite(d);
  const g = gpuWhite(d);
  return rgb(m && g ? (m.map((v, i) => v * g[i]) as [number, number, number]) : (m ?? g));
}

const isLcd = (d: Device) => d.id === "lcd";
const isRgb = (d: Device) => d.id === "rgb";

/** What a card and a list row show for one device. The LCD's name stays a fixed label: the wire only carries the handshake (PM/SUB), kept as a tooltip. */
function info(d: Device) {
  if (isLcd(d)) {
    const { failed, on } = lcdState(d);
    const model = d.model || t("Levita Vision");
    return { short: t("Cooler LCD"), sub: `${model} · 1600 × 720`, ok: on, status: failed ? t("Not working") : on ? t("On") : t("Off"), hint: d.name };
  }
  if (isRgb(d)) {
    const on = d.controls.find((c) => c.id === "enable")?.value === true;
    return { short: t("Lighting"), sub: t("OpenRGB"), ok: on && !d.error, status: d.error ? t("Not working") : on ? t("On") : t("Off"), hint: d.error ?? undefined };
  }
  const [model, display] = d.name.includes(" · ") ? d.name.split(" · ") : [d.name, ""];
  const b = num(d, "brightness");
  const c = num(d, "contrast");
  const mode = text(d, "display_mode");
  const m = mode && parseMode(mode);
  const ok = !d.error && d.controls.length > 0;
  return {
    short: display || model,
    sub: [display && model, m && `${sizeLabel(m.size)} · ${m.hz} Hz`].filter(Boolean).join(" · "),
    ok,
    status: d.error ? t("Not answering") : !ok ? t("Reading the monitor…") : [b != null && `${t("Brightness")} ${b}`, c != null && `${t("Contrast")} ${c}`].filter(Boolean).join(" · "),
    hint: undefined,
  };
}

/** Arrow keys move between the radios of a group; `follow` also picks the one reached (the device list), the landing only moves focus. */
const arrows = (follow: boolean) => (e: React.KeyboardEvent<HTMLElement>) => {
  const k = ({ ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 } as Record<string, number>)[e.key];
  if (!k) return;
  const radios = [...e.currentTarget.querySelectorAll<HTMLElement>('[role="radio"]')];
  const next = radios[(radios.indexOf(document.activeElement as HTMLElement) + k + radios.length) % radios.length];
  e.preventDefault();
  next?.focus();
  if (follow) next?.click();
};

function Card({ d, on, pick }: { d: Device; on: boolean; pick: () => void }) {
  const i = info(d);
  const lcd = isLcd(d);
  const rgb = isRgb(d);
  const number = Number(/Display (\d+)/.exec(d.name)?.[1]) || undefined;
  return (
    <div className="dcard">
      <button className={`mcard${on ? " on" : ""}`} role="radio" aria-checked={on} title={i.hint} onClick={pick}>
        {lcd || rgb ? (
          <span className="mglyph" aria-hidden>
            <Glyph name={lcd ? "cooler" : "palette"} size={24} />
          </span>
        ) : (
          <span className="mscreen" aria-hidden>
            <span style={{ background: seen(d) }} />
          </span>
        )}
        <span className="mtext">
          <span className="mtitle">
            <b>{i.short}</b>
            {lcd && <span className="tag">USB</span>}
          </span>
          <span className="muted">{i.sub}</span>
          <span className="status muted">
            <i className={`dot${i.ok ? " on" : ""}`} />
            {i.status}
          </span>
        </span>
      </button>
      {!lcd && !rgb && (
        // Shows the Windows display number big on that monitor for 2 s (a shell window, not a monitor command).
        <button className="btn mid" aria-label={t("Identify {name}", { name: i.short })} title={t("Identify")} disabled={!number} onClick={() => identifyMonitor(number!).catch(() => {})}>
          <Glyph name="scan" />
        </button>
      )}
    </div>
  );
}

/** The second-level list: All devices on top, then one row per device. Its width is dragged by the splitter. */
function DeviceList({ all, current, pick, width, setWidth }: { all: Device[]; current: Device; pick: (k: string | null) => void; width: number; setWidth: (w: number) => void }) {
  return (
    <nav className="dlist" aria-label={t("Devices")}>
      <Splitter value={width} min={140} max={320} onChange={setWidth} label={t("Device list width")} />
      <button className="ditem" title={t("All devices")} onClick={() => pick(null)}>
        <Glyph name="grid" />
        <span className="dname">{t("All devices")}</span>
      </button>
      <div role="radiogroup" aria-label={t("Devices")} onKeyDown={arrows(true)}>
        {all.map((d) => {
          const i = info(d);
          const on = d === current;
          return (
            <button key={key(d)} className="ditem" role="radio" aria-checked={on} tabIndex={on ? 0 : -1} title={`${i.short}: ${i.status}`} onClick={() => pick(key(d))}>
              <Glyph name={isLcd(d) ? "cooler" : isRgb(d) ? "palette" : "monitor"} />
              <span className="dname">{i.short}</span>
              <i className={`dot${i.ok ? " on" : ""}`} />
            </button>
          );
        })}
      </div>
    </nav>
  );
}

type Tab = "general" | "advanced";

function Settings({ d, tab, setTab }: { d: Device; tab: Tab; setTab: (t: Tab) => void }) {
  const [error, setError] = useState<string | null>(null);
  const [picked, setProfile] = useState("");
  // The list arrives after the first read, so the choice falls back to its first entry until one is picked.
  const profile = d.profiles.includes(picked) ? picked : (d.profiles[0] ?? "");
  const [name, setName] = useState("");
  const [source, setSource] = useState<"monitor" | "gpu" | null>(null);
  const send = (control: ControlId, value: ControlValue) => {
    setError(null);
    sendCommand(d.id, control, value).catch((e) => setError(String(e)));
  };
  // A profile write takes a second or more. The pipe only says the command left, so wait until a snapshot taken
  // after it reached the core shows the monitor idle again.
  const [pending, setPending] = useState<{ control: "profile" | "save_profile"; at: number } | null>(null);
  useEffect(() => {
    if (pending && (d.error || (!d.busy && Date.now() - pending.at > TICK_S * 1500))) setPending(null);
  }, [d, pending]);
  const run = (control: "profile" | "save_profile", value: string) => {
    setError(null);
    setPending({ control, at: Date.now() });
    sendCommand(d.id, control, value).catch((e) => {
      setError(String(e));
      setPending(null);
    });
  };
  const busyButton = (control: "profile" | "save_profile", idle: string, busy: string, disabled = false) => (
    <button className="btn" disabled={pending != null || disabled} aria-busy={pending?.control === control} onClick={() => run(control, control === "profile" ? profile : name.trim())}>
      {pending?.control === control && <span className="spinner" aria-hidden />}
      {pending?.control === control ? busy : idle}
    </button>
  );
  const sliders = (list: Slide[]) =>
    list.map(({ id, label }) => {
      const v = num(d, id);
      return v != null && <Slider key={JSON.stringify(id)} label={t(label)} value={v} send={(n) => send(id, n)} />;
    });
  const preset = num(d, "color_preset");
  const turn = num(d, "orientation");
  const presetOptions = presets()
    .map((label, i) => ({ value: String(i + 1), label }))
    .filter((o) => !d.presets.length || d.presets.includes(Number(o.value)) || Number(o.value) === preset);
  const why = error ?? d.error;
  const read = d.controls.length > 0;
  const mode = text(d, "display_mode");
  const left = num(d, "keep_display_mode");
  const now = mode ? parseMode(mode) : undefined;
  const sizes = [...new Set(d.modes.map((m) => parseMode(m).size))];
  const rates = d.modes.filter((m) => parseMode(m).size === now?.size);
  const ddcColour = preset != null || GAINS.some(({ id }) => num(d, id) != null);
  const gpuColour = num(d, "gpu_gamma") != null;
  const gpuChanged = gpuColour && GPU.some(({ id }) => num(d, id) !== GPU_NEUTRAL[id as string]);
  // Both stay in force; the switch only picks which one is shown. The card's own when nothing was picked.
  const shownSource = source ?? (!ddcColour || gpuChanged ? "gpu" : "monitor");
  const extras = (d.extras ?? []).filter((x) => !SHOWN_ABOVE.has(x.code) && num(d, { vcp: x.code }) != null);
  const hasAdvanced = ddcColour || gpuColour || MORE_PICTURE.some(({ id }) => num(d, id) != null) || extras.length > 0;
  const shown: Tab = hasAdvanced ? tab : "general";
  const tabs: Tab[] = ["general", "advanced"];
  // Arrow keys move and select, as in the device list.
  const tabKeys = (e: React.KeyboardEvent<HTMLElement>) => {
    const k = ({ ArrowRight: 1, ArrowLeft: -1 } as Record<string, number>)[e.key];
    if (!k) return;
    e.preventDefault();
    const next = tabs[(tabs.indexOf(shown) + k + tabs.length) % tabs.length];
    setTab(next);
    e.currentTarget.querySelector<HTMLElement>(`#mtab-${next}`)?.focus();
  };
  return (
    <section className="mgroups" aria-label={d.name}>
      {!read && !d.error && <p className="muted">{t("Reading the monitor…")}</p>}
      {read && d.profiles.length > 0 && (
        <div className="mpanel">
          <div className="sechead">
            <Glyph name="bookmark" size={16} />
            <h2>{t("Profiles")}</h2>
            <span className="muted">{t("Monitor settings only")}</span>
          </div>
          <div className="mfield">
            <Dropdown label={t("Profile")} value={profile} onChange={setProfile} options={d.profiles.map((p) => ({ value: p, label: p }))} />
            {busyButton("profile", t("Apply"), t("Applying…"))}
          </div>
          <div className="mfield">
            <input className="minput" aria-label={t("Profile name")} placeholder={t("Save current settings as")} maxLength={48} value={name} onChange={(e) => setName(e.target.value)} />
            {busyButton("save_profile", t("Save"), t("Saving…"), !name.trim())}
          </div>
        </div>
      )}
      {read && hasAdvanced && (
        <div className="seg" role="tablist" aria-label={t("Monitor settings")} onKeyDown={tabKeys}>
          {tabs.map((id) => (
            <button key={id} id={`mtab-${id}`} role="tab" className={shown === id ? "on" : ""} aria-selected={shown === id} aria-controls="mtabpanel" tabIndex={shown === id ? 0 : -1} onClick={() => setTab(id)}>
              {id === "general" ? t("General") : t("Advanced")}
            </button>
          ))}
        </div>
      )}
      <div id="mtabpanel" className="mgroups" role={hasAdvanced ? "tabpanel" : undefined} aria-labelledby={hasAdvanced ? `mtab-${shown}` : undefined}>
      {shown === "general" && read && now && d.modes.length > 0 && (
        <div className="mpanel">
          <div className="sechead">
            <Glyph name="monitor" size={16} />
            <h2>{t("Display")}</h2>
            <span className="muted">{t("Set by Windows")}</span>
          </div>
          <div className="mslider">
            <span>{t("Resolution")}</span>
            {/* The fastest rate the new size has, as Windows Settings picks. */}
            <Dropdown label={t("Resolution")} value={now.size} onChange={(size) => send("display_mode", d.modes.find((m) => parseMode(m).size === size) ?? mode!)} options={sizes.map((size) => ({ value: size, label: sizeLabel(size) }))} />
          </div>
          <div className="mslider">
            <span>{t("Refresh rate")}</span>
            <Dropdown label={t("Refresh rate")} value={mode!} onChange={(m) => send("display_mode", m)} options={rates.map((m) => ({ value: m, label: `${parseMode(m).hz} Hz` }))} />
          </div>
          {turn != null && (
            <div className="mslider">
              <span>{t("Orientation")}</span>
              <Dropdown label={t("Orientation")} value={String(turn)} onChange={(v) => send("orientation", Number(v))} options={TURNS.map((label, i) => ({ value: String(i), label: t(label) }))} />
            </div>
          )}
        </div>
      )}
      {shown === "general" && read && num(d, "brightness") != null && (
        <div className="mpanel">
          <div className="sechead">
            <Glyph name="sun" size={16} />
            <h2>{t("Picture")}</h2>
            <span className="muted">{t("Set in the monitor over DDC/CI")}</span>
          </div>
          {sliders(PICTURE)}
        </div>
      )}
      {shown === "advanced" && read && (ddcColour || gpuColour) && (
        <div className="mpanel">
          <div className="sechead">
            <Glyph name="palette" size={16} />
            <h2>{t("Colour")}</h2>
            {ddcColour && gpuColour && (
              <div className="seg" role="group" aria-label={t("Colour from")}>
                {(["monitor", "gpu"] as const).map((s) => (
                  <button key={s} className={shownSource === s ? "on" : ""} aria-pressed={shownSource === s} onClick={() => setSource(s)}>
                    {s === "monitor" ? t("Monitor (DDC)") : t("Graphics card")}
                  </button>
                ))}
              </div>
            )}
            {shownSource === "gpu" && (
              <button className="btn" disabled={!gpuChanged} onClick={() => send("gpu_reset", true)}>
                <Glyph name="undo" />
                {t("Reset")}
              </button>
            )}
          </div>
          {shownSource === "monitor" ? (
            <>
              <p className="muted">{t("Kept in the monitor over DDC/CI; profiles save these")}</p>
              {preset != null && (
                <div className="mslider">
                  <span>{t("Colour preset")}</span>
                  {/* One preset listed: nothing to pick, so it is shown, not offered. */}
                  {presetOptions.length > 1 ? <Dropdown label={t("Colour preset")} value={String(preset)} onChange={(v) => send("color_preset", Number(v))} options={presetOptions} /> : <span className="mfixed">{presetOptions[0]?.label ?? preset}</span>}
                </div>
              )}
              {sliders(GAINS)}
              {sliders(MORE_COLOUR)}
              {gpuChanged && <p className="muted">{t("Graphics card colour is also changed and shows on top of this")}</p>}
            </>
          ) : (
            <>
              <p className="muted">{t("Applied by the graphics card on top of the monitor's own colour; works on any monitor. Leave colour at default in the GPU control panel, or the two will undo each other.")}</p>
              {sliders(GPU)}
            </>
          )}
        </div>
      )}
      {shown === "advanced" && read && MORE_PICTURE.some(({ id }) => num(d, id) != null) && (
        <div className="mpanel">
          <div className="sechead">
            <Glyph name="sun" size={16} />
            <h2>{t("Picture")}</h2>
            <span className="muted">{t("Set in the monitor over DDC/CI")}</span>
          </div>
          {sliders(MORE_PICTURE)}
        </div>
      )}
      {shown === "advanced" && read && extras.length > 0 && (
        <div className="mpanel">
          <div className="sechead">
            <Glyph name="sun" size={16} />
            <h2>{t("More controls")}</h2>
            <span className="muted">{t("Set in the monitor over DDC/CI")}</span>
          </div>
          {extras.map((x) => {
            const id: ControlId = { vcp: x.code };
            const v = num(d, id)!;
            const label = EXTRA_LABEL[x.label] ? t(EXTRA_LABEL[x.label]) : x.label;
            if (x.kind === "range") return <Slider key={x.code} label={label} value={v} send={(n) => send(id, n)} />;
            const values = x.values.includes(v) ? x.values : [...x.values, v];
            const name = (n: number) => (x.label === "display_mode" ? modeName(n) : String(n));
            return (
              <div className="mslider" key={x.code}>
                <span>{label}</span>
                <Dropdown label={label} value={String(v)} onChange={(s) => send(id, Number(s))} options={values.map((n) => ({ value: String(n), label: name(n) }))} />
              </div>
            );
          })}
        </div>
      )}
      </div>
      {why &&<p className="problem" role="alert">{t("Could not change this: {why}", { why })}</p>}
      {/* The core reverts on its own when the countdown ends, even if this window is on the blank screen. */}
      <Alert open={left != null} onClose={() => send("keep_display_mode", false)} title={t("Keep these display settings?")} closeLabel={t("Revert")} confirm={{ label: t("Keep changes"), busy: false, onClick: () => send("keep_display_mode", true) }}>
        {t("The display goes back to the previous settings in {n} s.", { n: left ?? 0 })}
      </Alert>
    </section>
  );
}

/** A device category comes from its kind; a new kind (mouse, keyboard) is one more line here. */
const CATEGORIES: { title: Msg; has: (d: Device) => boolean }[] = [
  { title: "Display", has: isMonitor },
  { title: "Cooling", has: isLcd },
  { title: "Lighting", has: isRgb },
];

/** Monitors over DDC/CI: one card per monitor, settings for the selected one. The core checks every value; this page only sends what the user picked. */
export function Devices({ devices, admin }: { devices: Device[]; admin: boolean }) {
  const monitors = devices.filter(isMonitor);
  const [sel, setSel] = useState<string | null>(null);
  const [listW, setListW] = usePersisted("sysvane.devices.width", 200);
  const [scanning, setScanning] = useState(false);
  const [tab, setTab] = useState<Tab>("general");
  // The cooler's LCD and the RGB lighting are more devices, listed after the monitors.
  const lcd = devices.find(isLcd);
  const rgb = devices.find(isRgb);
  const all = [...monitors, ...[lcd, rgb].filter((d): d is Device => !!d)];
  // One device skips the landing; with more, nothing is open until a card is picked.
  const current = all.find((d) => key(d) === sel) ?? (all.length === 1 ? all[0] : undefined);
  const group = (title: string, list: Device[]) =>
    list.length > 0 && (
      <section className="dgroup">
        <h2 className="dhead">{title}</h2>
        <div className="mcards">
          {list.map((d) => (
            <Card key={key(d)} d={d} on={false} pick={() => setSel(key(d))} />
          ))}
        </div>
      </section>
    );
  const scan = () => {
    setScanning(true);
    const jobs = [sendCommand("core", "scan", true)];
    if (rgb) jobs.push(sendCommand("rgb", "scan", true).catch(() => {}));
    Promise.allSettled(jobs).finally(() => window.setTimeout(() => setScanning(false), 2000));
  };
  return (
    <div className="page" style={current && all.length > 1 ? { maxWidth: `calc(var(--page-max) + ${listW}px + var(--lg))` } : undefined}>
      <div className="row">
        <div className="phead">
          <h1>{t("Devices")}</h1>
          <p className="muted">{t("Changes go straight to the monitor and stay there. SysVane never switches the input, turns a monitor off or resets it.")}</p>
        </div>
        <button className="btn" disabled={scanning} onClick={scan}>
          {scanning ? t("Scanning…") : t("Scan")}
        </button>
      </div>
      {current ? (
        <div className="devs" style={all.length > 1 ? { gridTemplateColumns: `${listW}px minmax(0, 1fr)` } : undefined}>
          {all.length > 1 && <DeviceList all={all} current={current} pick={setSel} width={listW} setWidth={setListW} />}
          <div className="dmain">
            {monitors.length === 0 && <p className="muted">{t("No monitor answers over DDC/CI. Turn on DDC/CI in the monitor's own menu, then press Scan.")}</p>}
            {current === lcd ? <LcdSettings key={key(current)} d={current} admin={admin} /> : current === rgb ? <RgbSettings key={key(current)} d={current} admin={admin} /> : <Settings key={key(current)} d={current} tab={tab} setTab={setTab} />}
          </div>
        </div>
      ) : all.length > 1 ? (
        <div role="radiogroup" aria-label={t("Devices")} className="landing" onKeyDown={arrows(false)}>
          {CATEGORIES.map((c) => group(t(c.title), all.filter(c.has)))}
        </div>
      ) : (
        <p className="muted">{t("No monitor answers over DDC/CI. Turn on DDC/CI in the monitor's own menu, then press Scan.")}</p>
      )}
    </div>
  );
}
