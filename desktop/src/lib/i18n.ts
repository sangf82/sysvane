import { useSyncExternalStore } from "react";
import VI from "../../../locales/vi.json";

export type Lang = "auto" | "en" | "vi";

/** English is the source text and the key. `t` only takes a string listed here, so a missing translation fails the build. */
export type Msg = keyof typeof VI;

const KEY = "sysvane-lang";
const subs = new Set<() => void>();

const load = (): Lang => {
  const v = localStorage.getItem(KEY);
  return v === "en" || v === "vi" ? v : "auto";
};

let pref: Lang = load();

/** "auto" follows the Windows display language. */
export const resolved = (): "en" | "vi" => (pref === "auto" ? (navigator.language.toLowerCase().startsWith("vi") ? "vi" : "en") : pref);

export function t(en: Msg, vars?: Record<string, string | number>): string {
  const text = resolved() === "vi" ? VI[en] : en;
  return vars ? text.replace(/\{(\w+)\}/g, (_, k: string) => String(vars[k] ?? `{${k}}`)) : text;
}

export function useLang(): [Lang, (l: Lang) => void] {
  const lang = useSyncExternalStore(
    (f) => {
      subs.add(f);
      return () => subs.delete(f);
    },
    () => pref,
  );
  const set = (l: Lang) => {
    pref = l;
    localStorage.setItem(KEY, pref);
    subs.forEach((f) => f());
  };
  return [lang, set];
}
