import { useState } from "react";
import { sendCommand } from "../lib/host";
import { t } from "../lib/i18n";
import { type ControlId, type ControlValue, type Device } from "../wire";
import { Dropdown } from "./Dropdown";
import { Glyph } from "./glyphs";
import { Switch } from "./Switch";

const ctl = (d: Device, id: ControlId) => d.controls.find((c) => c.id === id)?.value;

/** The lighting profile through OpenRGB: on/off, the profile to apply, and why it did not run. The core checks every call. */
export function RgbSettings({ d }: { d: Device }) {
  const [error, setError] = useState<string | null>(null);
  const send = (control: ControlId, value: ControlValue) => {
    setError(null);
    sendCommand(d.id, control, value).catch((e) => setError(String(e)));
  };
  const on = ctl(d, "enable") === true;
  const saved = ctl(d, "profile");
  const profiles = d.profiles;
  // The saved choice when the folder still has it; otherwise the first profile, as the LCD's theme does.
  const profile = typeof saved === "string" && profiles.includes(saved) ? saved : (profiles[0] ?? "");
  // A refusal from the core names the software or setting that holds the lights.
  const held = !!d.error && d.error.startsWith("refused");
  const why = error ?? d.error;

  return (
    <section className="mgroups" aria-label={t("Lighting")}>
      <div className="mpanel">
        <div className="sechead">
          <Glyph name="palette" size={16} />
          <h2>{t("Lighting")}</h2>
          <span className="muted">{t("Runs the OpenRGB profile you copied in")}</span>
          <Switch checked={on} label={t("Turn on the lighting profile")} onChange={(v) => send("enable", v)} />
        </div>
        {held && <p className="muted">{t("Other lighting software or Windows Dynamic Lighting holds the lights. Stop it or turn Dynamic Lighting off, then turn the profile off and on again.")}</p>}
        {profiles.length > 0 ? (
          <div className="mslider">
            <span>{t("Profile")}</span>
            <Dropdown label={t("Profile")} value={profile} onChange={(v) => send("profile", v)} options={profiles.map((p) => ({ value: p, label: p }))} />
          </div>
        ) : (
          <p className="muted">{t("No lighting profiles yet. Copy an .orp file exported from OpenRGB into %ProgramData%\\SysVane\\rgb\\profiles\\, then press Scan.")}</p>
        )}
        <div className="mslider">
          <span className="muted">{t("After copying a profile in, scan to list it")}</span>
          <button className="btn" onClick={() => sendCommand(d.id, "scan", true).catch((e) => setError(String(e)))}>
            <Glyph name="scan" />
            {t("Scan")}
          </button>
        </div>
        {why && <p className="problem" role="alert">{error ? t("Could not change this: {why}", { why }) : t("Lighting did not run: {why}", { why })}</p>}
      </div>
    </section>
  );
}
