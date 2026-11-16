import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

export type Theme = "auto" | "light" | "dark";

const KEY = "sysvane-theme";

/** "auto" follows Windows, so it sets no `data-theme` attribute. */
export function useTheme(): [Theme, (t: Theme) => void] {
  const [theme, setTheme] = useState<Theme>(() => {
    const saved = localStorage.getItem(KEY);
    return saved === "light" || saved === "dark" ? saved : "auto";
  });
  useEffect(() => {
    const root = document.documentElement;
    if (theme === "auto") root.removeAttribute("data-theme");
    else root.setAttribute("data-theme", theme);
    localStorage.setItem(KEY, theme);
    // The title bar and border are native: they follow the window theme, not the page. null = follow Windows.
    if (isTauri()) getCurrentWindow().setTheme(theme === "auto" ? null : theme).catch(() => {});
  }, [theme]);
  return [theme, setTheme];
}
