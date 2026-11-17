import { useEffect, useRef, useState } from "react";

/** A value kept in localStorage; a missing or unreadable one falls back to `def`. */
export function usePersisted(key: string, def: number): [number, (v: number) => void];
export function usePersisted(key: string, def: boolean): [boolean, (v: boolean) => void];
export function usePersisted(key: string, def: number | boolean): never {
  const [v, set] = useState<number | boolean>(() => {
    try {
      const raw = localStorage.getItem(key);
      const p = raw == null ? def : JSON.parse(raw);
      return typeof p === typeof def ? p : def;
    } catch {
      return def;
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem(key, JSON.stringify(v));
    } catch {}
  }, [key, v]);
  return [v, set] as never; // the overloads above carry the real types
}

const clamp = (v: number, min: number, max: number) => Math.min(max, Math.max(min, v));

/** Drag handle on the right edge of its (positioned) parent; arrow keys resize by 16 px, Home and End jump to the limits. */
export function Splitter({ value, min, max, onChange, label, className = "" }: { value: number; min: number; max: number; onChange: (w: number) => void; label: string; className?: string }) {
  const start = useRef<{ x: number; w: number } | null>(null);
  const [drag, setDrag] = useState(false);
  const set = (w: number) => onChange(clamp(Math.round(w), min, max));
  return (
    <div
      className={`splitter${drag ? " drag" : ""} ${className}`}
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuenow={value}
      aria-valuemin={min}
      aria-valuemax={max}
      tabIndex={0}
      onPointerDown={(e) => {
        e.currentTarget.setPointerCapture(e.pointerId);
        start.current = { x: e.clientX, w: value };
        setDrag(true);
      }}
      onPointerMove={(e) => start.current && set(start.current.w + e.clientX - start.current.x)}
      onPointerUp={() => ((start.current = null), setDrag(false))}
      onPointerCancel={() => ((start.current = null), setDrag(false))}
      onKeyDown={(e) => {
        const to = e.key === "ArrowRight" ? value + 16 : e.key === "ArrowLeft" ? value - 16 : e.key === "Home" ? min : e.key === "End" ? max : null;
        if (to == null) return;
        e.preventDefault();
        set(to);
      }}
    />
  );
}
