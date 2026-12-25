import { AnimateIcon, IconPathStyle } from "@animate-ui/react/icons";
import { spring, transition } from "@animate-ui/react/utils/motion";
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Flyout } from "./components/Flyout";
import { Glyph } from "./components/glyphs";
import { Splitter, usePersisted } from "./components/Splitter";
import { type CoreStart, coreStartStatus, isFlyout, restartCoreElevated, startCore } from "./lib/host";
import { type Msg, resolved, t, useLang } from "./lib/i18n";
import { RES, cpuTemp } from "./lib/metrics";
import { Overview } from "./pages/Overview";
import { Performance } from "./pages/Performance";
import { Devices } from "./pages/Devices";
import { Processes } from "./pages/Processes";
import { Settings } from "./pages/Settings";
import { getState, subscribe } from "./lib/store";
import { useUpdate } from "./lib/update";
import { UpdateNotice } from "./components/UpdateNotice";
import { useTheme } from "./lib/theme";
import { PROTOCOL } from "./wire";
import { Icon, type IconName } from "./components/layout";
import "./styles.css";

type Page = "overview" | "performance" | "processes" | "devices" | "settings";
type ElevateError = { status: "cancelled" | "task_failed" | "start_failed" | "not_elevated"; detail: string | null };

const BANNER_DISMISS_KEY = "sysvane.adminBanner.dismissed";
const readBannerDismissed = () => {
  try {
    return sessionStorage.getItem(BANNER_DISMISS_KEY) === "1";
  } catch {
    return false;
  }
};
const writeBannerDismissed = (dismissed: boolean) => {
  try {
    if (dismissed) sessionStorage.setItem(BANNER_DISMISS_KEY, "1");
    else sessionStorage.removeItem(BANNER_DISMISS_KEY);
  } catch {}
};

const NAV: { page: Page; label: Msg; icon: IconName }[] = [
  { page: "overview", label: "Overview", icon: "overview" },
  { page: "performance", label: "Performance", icon: "performance" },
  { page: "processes", label: "Processes", icon: "processes" },
  { page: "devices", label: "Devices", icon: "devices" },
];

/** Brand symbol (branding/logo/kit/sysvane-symbol.svg); the CSS breathes its opacity. */
const Mark = () => (
  <svg className="mark" viewBox="0 0 256 256" width="40" height="40" fill="currentColor" fillRule="evenodd" aria-hidden>
    <path d="M123,237.11 L31.01,184 L31.01,77.77 L123,130.89Z M224.99,77.77 L224.99,184 L133,237.11 L133,130.89Z" />
    <path d="M128,16 L219.99,69.11 L128,122.23 L36.01,69.11Z" />
  </svg>
);

function Waiting({ connected, failed, onStart }: { connected: boolean; failed: boolean; onStart: (r: CoreStart) => void }) {
  const [tried, setTried] = useState(false);
  if (connected)
    return (
      <div className="empty waiting" role="status">
        <Mark />
        <p className="sr">{t("Reading the first sensor values…")}</p>
      </div>
    );
  return (
    <>
    <div className="empty waiting gone" aria-hidden>
      <Mark />
    </div>
    <div className="empty late">
      <h1>{t("sysvane-core is not running")}</h1>
      <p>{failed ? t("sysvane-core.exe could not be started. Reinstall SysVane, or check that the file is next to sysvane-ui.exe.") : t("SysVane reads sensors in a separate background program so this window stays light. It normally starts by itself and shows in the tray.")}</p>
      <button
        className="primary"
        onClick={() => {
          setTried(true);
          startCore().then(onStart);
        }}
      >
        {t("Start sysvane-core")}
      </button>
      {tried && <p className="muted">{t("Started. This window fills in within a few seconds. If nothing changes, sysvane-core.exe is missing from the folder next to sysvane-ui.exe.")}</p>}
    </div>
    </>
  );
}

export default function App() {
  const st = useSyncExternalStore(subscribe, getState);
  useTheme();
  const [lang] = useLang();
  const [flyout, setFlyout] = useState(false);
  const [rail, setRail] = usePersisted("sysvane.sidebar.collapsed", false);
  const [sideW, setSideW] = usePersisted("sysvane.sidebar.width", 208);
  const [glide, setGlide] = useState(false); // width eases only for the toggle; drag and arrow keys stay 1:1
  const [page, setPage] = useState<Page>("overview");
  const [resource, setResource] = useState(RES.cpu);
  const [update, recheck] = useUpdate();
  const [coreProblem, setCoreProblem] = useState<CoreStart>("ok");
  const [bannerDismissed, setBannerDismissed] = useState(readBannerDismissed);
  const [elevating, setElevating] = useState(false);
  const [elevateError, setElevateError] = useState<ElevateError | null>(null);
  const dismissBanner = () => {
    setBannerDismissed(true);
    writeBannerDismissed(true);
  };
  const restarted = (r: CoreStart) => {
    setCoreProblem(r);
    setElevateError(null);
  };
  useEffect(() => {
    isFlyout().then(setFlyout);
  }, []);
  // The shell starts the core on its own thread, so its result may land before or after this window connects:
  // ask at every connection change, and keep asking while disconnected.
  useEffect(() => {
    const ask = () => coreStartStatus().then((r) => r !== "ok" && setCoreProblem(r));
    ask();
    if (st.connected) return;
    const id = setInterval(ask, 1000);
    return () => clearInterval(id);
  }, [st.connected]);
  // Notices wait until sidebar, content and corner chips have faded in (~700 ms after the first snapshot).
  const [revealed, setRevealed] = useState(false);
  const [noTemp, setNoTemp] = useState(false);
  const hasSnap = !!st.snap;
  const latest = useRef(st.snap);
  latest.current = st.snap;
  useEffect(() => {
    setNoTemp(false); // a restarted core reconnects: judge it again
    if (!hasSnap) return;
    const show = setTimeout(() => setRevealed(true), 900);
    // The temperature worker needs a few ticks to report, so judge the latest snapshot after 5 s, not the first.
    const judge = setTimeout(() => setNoTemp(!!latest.current && !cpuTemp(latest.current)), 5000);
    return () => (clearTimeout(show), clearTimeout(judge));
  }, [hasSnap]);
  useEffect(() => {
    document.documentElement.lang = resolved();
  }, [lang]);
  if (st.snap && st.snap.protocol !== PROTOCOL)
    return (
      <main className="empty">
        <h1>{t("SysVane needs an update")}</h1>
        <p>{t("The window and the background program are different versions, so the window cannot talk to it safely. Update SysVane, then open it again.")}</p>
      </main>
    );
  if (flyout) return <main className="flyout-main">{st.snap ? <Flyout s={st.snap} h={st.hist} /> : <Waiting connected={st.connected} failed={coreProblem === "failed"} onStart={restarted} />}</main>;
  const s = st.snap;
  const open = (id: string) => {
    setResource(id);
    setPage("performance");
  };
  // Restart, then wait for the reconnecting core to report host.admin = true.
  const hasAdmin = () => !!latest.current?.host.admin;
  const elevate = async () => {
    setElevating(true);
    setElevateError(null);
    setBannerDismissed(false);
    writeBannerDismissed(false);
    const r = await restartCoreElevated();
    if (r.status !== "ok") {
      setElevating(false);
      setElevateError({ status: r.status, detail: r.detail });
      return;
    }
    for (let i = 0; i < 20 && !hasAdmin(); i++) await new Promise((ok) => setTimeout(ok, 1000));
    setElevating(false);
    if (!hasAdmin()) setElevateError({ status: "not_elevated", detail: null });
  };
  const needsAdmin = st.snap ? !st.snap.host.admin : coreProblem === "unelevated";
  const coreError = st.snap?.devices.find((d) => d.id === "core")?.error ?? null;
  const trustError = st.snap?.host.admin && coreError?.includes("not owned by an administrator or SYSTEM") ? coreError : null;
  const missingPawnio = !!st.snap && st.snap.host.admin && !st.snap.host.pawnio;
  const noTempBanner = noTemp && !!st.snap && !cpuTemp(st.snap);
  const adminMessage = (() => {
    if (elevating) return t("Restarting with administrator rights…");
    if (elevateError?.status === "cancelled") return t("Administrator prompt was cancelled. Click Restart as administrator and choose Yes to continue.");
    if (elevateError?.status === "task_failed") {
      return elevateError.detail
        ? t("Could not register the SysVane Core task: {why}", { why: elevateError.detail })
        : t("Could not register the SysVane Core task. Try again or reinstall SysVane.");
    }
    if (elevateError?.status === "start_failed") {
      return elevateError.detail
        ? t("Could not start sysvane-core with administrator rights: {why}", { why: elevateError.detail })
        : t("Could not start sysvane-core with administrator rights. Check that sysvane-core.exe is present and try again.");
    }
    if (elevateError?.status === "not_elevated") return t("sysvane-core did not restart with administrator rights. Check the log folder or try again.");
    if (needsAdmin) return t("Administrator rights are needed to read CPU temperature and control devices.");
    if (trustError) return t("Data folder is not trusted: {why}", { why: trustError });
    if (missingPawnio) return t("PawnIO is not installed. Reinstall SysVane to restore CPU temperature.");
    if (noTempBanner) return t("CPU temperature unavailable");
    return null;
  })();
  const showBanner = revealed && !bannerDismissed && (elevating || adminMessage !== null);
  const bannerEl = showBanner && adminMessage && (
    <div className="banner admin-banner" role="status">
      <span className="admin-banner-text">{adminMessage}</span>
      <div className="admin-banner-actions">
        {(needsAdmin || elevating) && (
          <button className="primary" disabled={elevating} onClick={elevate}>
            {elevating ? t("Restarting…") : elevateError ? t("Try again") : t("Restart as administrator")}
          </button>
        )}
        <button className="iconbtn" aria-label={t("Dismiss")} title={t("Dismiss")} disabled={elevating} onClick={dismissBanner}>
          <Glyph name="x" size={14} />
        </button>
      </div>
    </div>
  );
  // Phases: no snapshot -> only the mark (or the calm disconnected message); first snapshot -> sidebar, content, then corner chips (CSS stagger).
  if (!s)
    return (
      <main className="boot">
        <Waiting connected={st.connected} failed={coreProblem === "failed"} onStart={restarted} />
      </main>
    );
  return (
    <div className={`shell${glide ? " glide" : ""}`} onTransitionEnd={(e) => e.target === e.currentTarget && setGlide(false)} style={{ gridTemplateColumns: `${rail ? 56 : sideW}px minmax(0, 1fr)` }}>
      <IconPathStyle />
      <aside className={`sidebar${rail ? " collapsed" : ""}`}>
        <button className="iconbtn dtoggle" aria-expanded={!rail} aria-label={rail ? t("Expand") : t("Collapse")} title={rail ? t("Expand") : t("Collapse")} onClick={() => (setGlide(true), setRail(!rail))}>
          <Glyph name={rail ? "panelOpen" : "panelClose"} size={18} />
        </button>
        {!rail && <Splitter value={sideW} min={160} max={320} onChange={setSideW} label={t("Sidebar width")} />}
        <nav aria-label={t("Pages")}>
          {NAV.map((n) => (
            <AnimateIcon key={n.page} animateOnHover asChild>
              <button className={`nav ${page === n.page ? "on" : ""}`} aria-current={page === n.page ? "page" : undefined} aria-label={t(n.label)} title={t(n.label)} onClick={() => setPage(n.page)}>
                {page === n.page && <motion.span layoutId="nav-glide" className="nav-glide" transition={spring.highlight} aria-hidden />}
                <Icon name={n.icon} size={18} />
                <span className="label">{t(n.label)}</span>
              </button>
            </AnimateIcon>
          ))}
        </nav>
        <AnimateIcon animateOnHover asChild>
          <button className={`nav nav-settings ${page === "settings" ? "on" : ""}`} aria-current={page === "settings" ? "page" : undefined} aria-label={t("Settings")} title={t("Settings")} onClick={() => setPage("settings")}>
            {page === "settings" && <motion.span layoutId="nav-glide" className="nav-glide" transition={spring.highlight} aria-hidden />}
            <Icon name="settings" size={18} />
            <span className="label">{t("Settings")}</span>
          </button>
        </AnimateIcon>
      </aside>
      <main className="content">
        {bannerEl}
        <div className="content-body">
          <div className="corner">
            {!st.connected && <span className="alert-chip" role="alert">{t("Core disconnected")}</span>}
            {update && <UpdateNotice update={update} />}
          </div>
          {
            <>
              <div className={st.connected ? "reveal" : "reveal stale"}>
                <AnimatePresence mode="wait" initial={false}>
                  <motion.div key={page} initial={{ opacity: 0 }} animate={{ opacity: 1, transition: transition.panelIn }} exit={{ opacity: 0, transition: transition.panelOut }}>
                    {page === "overview" ? <Overview s={s} h={st.hist} open={open} /> : page === "performance" ? <Performance s={s} h={st.hist} sel={resource} setSel={setResource} /> : page === "processes" ? <Processes list={s.processes} /> : page === "devices" ? <Devices devices={s.devices} admin={s.host.admin} /> : <Settings host={s.host} update={update} recheck={recheck} devices={s.devices} />}
                  </motion.div>
                </AnimatePresence>
              </div>
            </>
          }
        </div>
      </main>
    </div>
  );
}
