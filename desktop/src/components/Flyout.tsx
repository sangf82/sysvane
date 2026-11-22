import { openDashboard } from "../lib/host";
import { t } from "../lib/i18n";
import { cpuTemp, memPercent, netTotals } from "../lib/metrics";
import { type History, K } from "../lib/series";
import { bytes, pct, rate, temp } from "../lib/format";
import { Graph } from "./charts";
import { Flow } from "./layout";
import { Meter } from "./meters";
import type { Snapshot } from "../wire";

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

export function Flyout({ s, h }: { s: Snapshot; h: History }) {
  const tctl = cpuTemp(s);
  const { rx, tx } = netTotals(s);
  return (
    <div className="flyout">
      <Block title="CPU" right={`${pct(s.cpu.usage)}${tctl ? `, ${temp(tctl.celsius)}` : ""}`}>
        <div className="spark">
          <Graph data={h[K.cpu] ?? []} max={100} />
        </div>
      </Block>
      {s.gpus.map((g, i) => (
        <Block key={`${g.name}-${i}`} title={s.gpus.length > 1 ? `GPU ${i + 1}` : "GPU"} right={`${pct(g.util)}${g.temp_c != null ? `, ${temp(g.temp_c)}` : ""}`}>
          <div className="spark">
            <Graph data={h[K.gpu(i)] ?? []} max={100} />
          </div>
        </Block>
      ))}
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
      <button className="primary" onClick={() => openDashboard()}>
        {t("Open dashboard")}
      </button>
    </div>
  );
}
