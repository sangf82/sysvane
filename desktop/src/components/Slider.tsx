import { type CSSProperties, useEffect, useRef, useState } from "react";
import { t } from "../lib/i18n";

/** Holds the dragged or typed value until the device reports it, and sends only after the drag pauses: a DDC write takes tens of ms. */
export function Slider({ label, value, send }: { label: string; value: number; send: (n: number) => void }) {
  const [pending, setPending] = useState<number | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const timer = useRef(0);
  useEffect(() => {
    if (pending === value) setPending(null);
  }, [value, pending]);
  const change = (n: number, wait = 250) => {
    setPending(n);
    clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      send(n);
      window.setTimeout(() => setPending((p) => (p === n ? null : p)), 3000);
    }, wait);
  };
  // A typed number goes out at once, rounded and held to 0–100; an empty or non-number entry is dropped.
  const commit = () => {
    if (draft == null) return;
    const n = Number(draft);
    setDraft(null);
    if (draft.trim() !== "" && Number.isFinite(n)) change(Math.min(100, Math.max(0, Math.round(n))), 0);
  };
  const shown = pending ?? value;
  return (
    <div className="mslider">
      <span>{label}</span>
      <input type="range" aria-label={label} min={0} max={100} value={shown} style={{ "--pct": `${shown}%` } as CSSProperties} onChange={(e) => change(Number(e.target.value))} />
      <input
        className="mnum"
        type="number"
        inputMode="numeric"
        aria-label={t("{name} value", { name: label })}
        min={0}
        max={100}
        value={draft ?? shown}
        onChange={(e) => setDraft(e.target.value)}
        onFocus={(e) => e.target.select()}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit();
          if (e.key === "Escape") setDraft(null);
        }}
      />
    </div>
  );
}
