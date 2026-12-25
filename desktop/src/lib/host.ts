// Everything the UI says to, or hears from, the Tauri shell (desktop/src-tauri/src/main.rs).
// Outside Tauri (plain `vite` in a browser) there is no bridge: commands answer a default and no events arrive.

import { getVersion } from "@tauri-apps/api/app";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ControlId, ControlValue, DeviceId, Snapshot } from "../wire";

const call = <T>(command: string, fallback: T): Promise<T> => (isTauri() ? invoke<T>(command) : Promise.resolve(fallback));

export const isFlyout = () => call("is_flyout", false);
export const openDashboard = () => call("open_dashboard", undefined);
export const closeFlyout = () => call("close_flyout", undefined);
export const openLogFolder = () => (isTauri() ? invoke<void>("open_log_folder") : Promise.resolve());
/** Shows `number` big on Windows display `number` for about 2 s (a shell window; no hardware, no core command). */
export const identifyMonitor = (number: number) => (isTauri() ? invoke<void>("identify_monitor", { number }) : Promise.resolve());
export type CoreStart = "ok" | "unelevated" | "failed";
export type ElevateResult = { status: "ok" | "cancelled" | "task_failed" | "start_failed" | "kill_failed"; code: number | null; detail: string | null };
export const coreStartStatus = () => call<CoreStart>("core_start_status", "ok");
export const restartCoreElevated = () => call<ElevateResult>("restart_core_elevated", { status: "ok", code: null, detail: null });
/** The core answers in its next snapshot (`devices`), so there is nothing to wait for. */
export const sendCommand = (device: DeviceId, control: ControlId, value: ControlValue) => (isTauri() ? invoke<void>("send_command", { device, control, value }) : Promise.resolve());
/** The core's LCD preview JPEG (800x720: the picture, then the same without its cards), or a rejection while there is none yet. */
export const lcdPreview = () => (isTauri() ? invoke<ArrayBuffer>("lcd_preview") : Promise.reject(new Error("no host")));
/** The system file dialog for a background image: the chosen path, or null when cancelled. */
export const lcdPickImage = () => (isTauri() ? invoke<string | null>("lcd_pick_image") : Promise.resolve(null));
/** The bytes of the image the dialog returned, for the editor. */
export const lcdPickedImage = () => invoke<ArrayBuffer>("lcd_picked_image");
/** Saves the fitted JPEG to a temp file and returns its path, for the core to import. */
export const lcdStageImage = (jpeg: Uint8Array) => invoke<string>("lcd_stage_image", jpeg);
export const startCore = () => call<CoreStart>("start_core", "ok");
export const appVersion = () => (isTauri() ? getVersion() : Promise.resolve(""));

export function onSnapshot(f: (s: Snapshot) => void) {
  if (isTauri()) listen<string>("snapshot", (e) => f(JSON.parse(e.payload) as Snapshot));
}

export function onCoreStatus(f: (connected: boolean) => void) {
  if (isTauri()) listen<boolean>("core-status", (e) => f(e.payload));
}
