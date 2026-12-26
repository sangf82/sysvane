import { useEffect, useState, type ReactNode } from "react";
import { Dropdown } from "../components/Dropdown";
import { appVersion, openLogFolder, sendCommand } from "../lib/host";
import { install, type Update } from "../lib/update";
import { Switch } from "../components/Switch";
import type { Snapshot } from "../wire";
import { t, useLang, type Msg } from "../lib/i18n";
import { useTheme } from "../lib/theme";

const REPO = "https://github.com/sangf82/sysvane";

/** One setting: label and muted description left, control right, its own error line under both. The label has id `${id}-l` for aria-labelledby. */
function Setting({ id, label, desc, live, error, children }: { id: string; label: string; desc?: ReactNode; live?: boolean; error?: string | null; children?: ReactNode }) {
  return (
    <div className="setting">
      <div className="s-text">
        <span id={`${id}-l`} className="s-label">{label}</span>
        {desc && <p className="s-desc muted" aria-live={live ? "polite" : undefined}>{desc}</p>}
      </div>
      {children && <div className="s-ctl">{children}</div>}
      {error && <p className="problem" role="alert">{t("Could not change this: {why}", { why: error })}</p>}
    </div>
  );
}

const jump = (id: string) => (e: React.MouseEvent) => {
  e.preventDefault();
  document.getElementById(id)?.scrollIntoView({ block: "start" });
};

/** What the user can set from the window. Startup, fans and other core-owned settings arrive with the command channel (M3). */
export function Settings({ host, update, recheck, devices, elevating, onElevate }: { host: Snapshot["host"]; update: Update | null; recheck: () => Promise<Update | null>; devices: Snapshot["devices"]; elevating: boolean; onElevate: () => void }) {
  const core = devices.find((d) => d.id === "core");
  const autostart = core?.controls.find((c) => c.id === "autostart")?.value === true;
  const fake = devices.find((d) => d.id === "fake");
  const level = Number(fake?.controls.find((c) => c.id === "level")?.value ?? 0);
  const [autostartError, setAutostartError] = useState<string | null>(null);
  const [levelError, setLevelError] = useState<string | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [logError, setLogError] = useState<string | null>(null);
  const [version, setVersion] = useState("");
  const [checked, setChecked] = useState<"idle" | "busy" | "none">("idle");
  const [installing, setInstalling] = useState(false);
  const [theme, setTheme] = useTheme();
  const [lang, setLang] = useLang();
  useEffect(() => {
    appVersion().then(setVersion);
  }, []);
  const sections: { id: string; title: Msg }[] = [
    { id: "general", title: "General" },
    { id: "updates", title: "Updates" },
    { id: "system", title: "System" },
    ...(fake ? [{ id: "advanced", title: "Advanced" as Msg }] : []),
    { id: "about", title: "About" },
  ];
  const status = update ? t("SysVane {v} is available.", { v: update.version }) : checked === "none" ? t("You have the latest version.") : checked === "busy" ? t("Checking…") : "";
  return (
    <div className="page">
      <header className="phead">
        <h1>{t("Settings")}</h1>
      </header>
      <div className="settings">
        <nav className="anchors" aria-label={t("Settings sections")}>
          {sections.map((s) => (
            <a key={s.id} href={`#${s.id}`} onClick={jump(s.id)}>{t(s.title)}</a>
          ))}
        </nav>
        <div className="scol">
          <section className="section" id="general" aria-labelledby="general-h">
            <header>
              <h2 id="general-h">{t("General")}</h2>
            </header>
            <Setting id="lang" label={t("Language")} desc={t("Auto follows the Windows language.")}>
              <Dropdown label={t("Language")} labelledBy="lang-l" value={lang} onChange={setLang} options={[{ value: "auto", label: t("auto") }, { value: "en", label: t("English") }, { value: "vi", label: t("Vietnamese") }]} />
            </Setting>
            <Setting id="theme" label={t("Theme")} desc={t("Auto follows the Windows theme.")}>
              <Dropdown label={t("Theme")} labelledBy="theme-l" value={theme} onChange={setTheme} options={[{ value: "auto", label: t("auto") }, { value: "light", label: t("light") }, { value: "dark", label: t("dark") }]} />
            </Setting>
            <Setting id="autostart" label={t("Start with Windows")} desc={core ? t("Starts SysVane in the tray when you sign in.") : t("Core not running")} error={autostartError ?? core?.error}>
              <Switch checked={autostart} label={t("Start with Windows")} labelledBy="autostart-l" disabled={!core} onChange={(on) => { setAutostartError(null); sendCommand("core", "autostart", on).catch((e) => setAutostartError(String(e))); }} />
            </Setting>
          </section>

          <section className="section" id="updates" aria-labelledby="updates-h">
            <header>
              <h2 id="updates-h">{t("Updates")}</h2>
            </header>
            <Setting id="update" label={t("Version")} live desc={<><span className="num">{version || "—"}</span>{status && ` · ${status}`}</>} error={updateError}>
              {update ? (
                <button
                  className="primary"
                  disabled={installing}
                  onClick={() => {
                    setUpdateError(null);
                    setInstalling(true);
                    install(update).catch((e) => { setInstalling(false); setUpdateError(String(e)); });
                  }}
                >
                  {installing ? t("Installing…") : t("Install and restart")}
                </button>
              ) : (
                <button
                  className="btn"
                  disabled={checked === "busy"}
                  onClick={() => {
                    setChecked("busy");
                    recheck().then((u) => setChecked(u ? "idle" : "none"));
                  }}
                >
                  {checked === "busy" ? t("Checking…") : t("Check for updates")}
                </button>
              )}
            </Setting>
          </section>

          <section className="section" id="system" aria-labelledby="system-h">
            <header>
              <h2 id="system-h">{t("System")}</h2>
            </header>
            <Setting
              id="admin"
              label={t("Administrator")}
              desc={host.data_dir_error ? t("Data folder is not trusted: {why}", { why: host.data_dir_error }) : host.admin ? (host.pawnio ? t("CPU temp: PawnIO ok") : t("CPU temp: PawnIO missing")) : t("Administrator rights are needed to read CPU temperature and control devices. Settings changed in normal mode are saved separately.")}
            >
              {host.admin ? (
                <span className="num">{t("Yes")}</span>
              ) : (
                <button className="btn" disabled={elevating} onClick={onElevate}>
                  {elevating ? t("Restarting…") : t("Restart as administrator")}
                </button>
              )}
            </Setting>
            <Setting
              id="core-logs"
              label={t("Core {v}", { v: host.core_version || "—" })}
              desc={<span className="num">{host.log_dir || t("Log folder")}</span>}
              error={logError}
            >
              <button
                className="btn"
                aria-label={t("Open log folder")}
                onClick={() => {
                  setLogError(null);
                  openLogFolder().catch((e) => setLogError(String(e)));
                }}
              >
                {t("Open")}
              </button>
            </Setting>
          </section>

          {fake && (
            <section className="section" id="advanced" aria-labelledby="advanced-h">
              <header>
                <h2 id="advanced-h">{t("Advanced")}</h2>
              </header>
              <details className="fold">
                <summary>{t("Test device")}</summary>
                <Setting id="level" label={t("Level")} desc={t("Moves a simulated device. For testing only.")} error={levelError ?? fake.error}>
                  <input type="range" min={0} max={100} value={level} aria-labelledby="level-l" onChange={(e) => { setLevelError(null); sendCommand("fake", "level", Number(e.target.value)).catch((err) => setLevelError(String(err))); }} />
                  <output className="num s-val">{level}</output>
                </Setting>
              </details>
            </section>
          )}

          <section className="section" id="about" aria-labelledby="about-h">
            <header>
              <h2 id="about-h">{t("About")}</h2>
            </header>
            <Setting id="about-app" label={t("SysVane")} desc={t("A very low-RAM, tray-first Windows app for monitoring your PC and controlling its devices.")} />
            <Setting id="github" label="GitHub">
              <a className="link" href={REPO} target="_blank" rel="noreferrer">sangf82/sysvane</a>
            </Setting>
            <p className="s-desc muted foot" title={t("CPU temperature uses PawnIO by namazso (driver GPL-2.0, modules LGPL-2.1), downloaded from its official release when SysVane is installed.")}>{t("CPU temperature: PawnIO by namazso (driver GPL-2.0, modules LGPL-2.1)")}</p>
          </section>
        </div>
      </div>
    </div>
  );
}
