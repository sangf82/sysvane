import { useEffect, useState } from "react";
import { closeFlyout, openDashboard } from "../lib/host";
import { t } from "../lib/i18n";
import { cpuTemp, diskName, memPercent, netTotals, shortGpuName } from "../lib/metrics";
import { type History, K } from "../lib/series";
import { bytes, pct, rate, temp } from "../lib/format";
import { Graph } from "./charts";
import { lcdState } from "./Lcd";
import { Flow } from "./layout";
import { Meter } from "./meters";
import type { Device, Snapshot } from "../wire";

type Tab = "system" | "graphics" | "devices";

function Block({ title, right, children }: { title: string; right?: string; children: React.ReactNode }) {
  return (
    <section className="fblock">
      <header>
        <h2>{title}</h2>
        {right && <span className="num">{right}</span>}
      </header>
      {children}
    </section>
  );
}

function System({ s, h }: { s: Snapshot; h: History }) {
  const tctl = cpuTemp(s);
  const { rx, tx } = netTotals(s);
  return (
    <>
      <Block title="CPU" right={`${pct(s.cpu.usage)}${tctl ? `, ${temp(tctl.celsius)}` : ""}`}>
        <div className="spark">
          <Graph data={h[K.cpu] ?? []} max={100} />
        </div>
        {!tctl && s.host.admin && !s.host.pawnio && <p className="muted fnote">{t("PawnIO is not installed. Reinstall SysVane to restore CPU temperature.")}</p>}
        {!tctl && !s.host.admin && <p className="muted fnote">{t("Needs administrator rights.")}</p>}
      </Block>
      <Block title={t("Memory")}>
        <Meter label="RAM" value={memPercent(s)} right={t("{a} of {b}", { a: bytes(s.mem.used), b: bytes(s.mem.total) })} />
      </Block>
      <Block title={t("Network")}>
        <div className="row">
          <Flow dir="down">{t("Receive")}</Flow>
          <span className="num">{rate(rx)}</span>
        </div>
        <div className="row">
          <Flow dir="up">{t("Send")}</Flow>
          <span className="num">{rate(tx)}</span>
        </div>
      </Block>
      {s.disks.length > 0 && (
        <Block title={t("Disks")}>
          {s.disks.map((d) => (
            <div className="row" key={d.mount}>
              <span>{diskName(d)}</span>
              <span className="num muted">{d.active_pct != null ? `${t("Active time")} ${pct(d.active_pct)}` : t("{a} of {b}", { a: bytes(d.used), b: bytes(d.total) })}</span>
            </div>
          ))}
        </Block>
      )}
    </>
  );
}

function Graphics({ s, h }: { s: Snapshot; h: History }) {
  return (
    <>
      {s.gpus.map((g, i) => (
        <Block key={`${g.name}-${i}`} title={shortGpuName(g.name)} right={`${pct(g.util)}${g.temp_c != null ? `, ${temp(g.temp_c)}` : ""}`}>
          <div className="spark">
            <Graph data={h[K.gpu(i)] ?? []} max={100} />
          </div>
          {g.mem_total > 0 && (
            <div className="row">
              <span className="muted">{t("Dedicated memory")}</span>
              <span className="num">{t("{a} of {b}", { a: bytes(g.mem_used), b: bytes(g.mem_total) })}</span>
            </div>
          )}
        </Block>
      ))}
    </>
  );
}

/** The LCD is on or off by the owner's switch; a monitor has no such state, so only a fault is shown. */
const devState = (d: Device) => {
  const { failed, on } = lcdState(d);
  return failed ? t("Not working") : d.id === "lcd" ? (on ? t("On") : t("Off")) : "";
};

function Devices({ s }: { s: Snapshot }) {
  return (
    <>
      {s.devices
        .filter((d) => d.id !== "core" && d.id !== "fake")
        .map((d, i) => (
          <div className="row fdev" key={i}>
            <span>
              {d.name}
              {d.model && <span className="muted"> · {d.model}</span>}
            </span>
            <span className="num muted">{devState(d)}</span>
          </div>
        ))}
    </>
  );
}

export function Flyout({ s, h }: { s: Snapshot; h: History }) {
  const real = s.devices.some((d) => d.id !== "core" && d.id !== "fake");
  const tabs: Tab[] = ["system", ...(s.gpus.length ? (["graphics"] as const) : []), ...(real ? (["devices"] as const) : [])];
  const [tab, setTab] = useState<Tab>("system");
  const shown = tabs.includes(tab) ? tab : "system";
  const label: Record<Tab, string> = { system: t("System"), graphics: t("Graphics"), devices: t("Devices") };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && closeFlyout();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  // Arrow keys move and select, as in the device pages.
  const tabKeys = (e: React.KeyboardEvent<HTMLElement>) => {
    const k = ({ ArrowRight: 1, ArrowLeft: -1 } as Record<string, number>)[e.key];
    if (!k) return;
    e.preventDefault();
    const next = tabs[(tabs.indexOf(shown) + k + tabs.length) % tabs.length];
    setTab(next);
    e.currentTarget.querySelector<HTMLElement>(`#ftab-${next}`)?.focus();
  };
  return (
    <div className="flyout">
      {tabs.length > 1 && (
        <div className="ftabs" role="tablist" aria-label="SysVane" onKeyDown={tabKeys}>
          {tabs.map((id) => (
            <button key={id} id={`ftab-${id}`} role="tab" className={shown === id ? "on" : ""} aria-selected={shown === id} aria-controls="fpanel" tabIndex={shown === id ? 0 : -1} onClick={() => setTab(id)}>
              {label[id]}
            </button>
          ))}
        </div>
      )}
      <div id="fpanel" className="fscroll" role="tabpanel" aria-labelledby={`ftab-${shown}`}>
        {shown === "system" && <System s={s} h={h} />}
        {shown === "graphics" && <Graphics s={s} h={h} />}
        {shown === "devices" && <Devices s={s} />}
      </div>
      <button className="primary" onClick={() => openDashboard()}>
        {t("Open dashboard")}
      </button>
    </div>
  );
}
