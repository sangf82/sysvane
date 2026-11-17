import { useEffect, useRef, useState } from "react";
import { lcdPickedImage, lcdPickImage, lcdPreview, lcdStageImage, sendCommand } from "../lib/host";
import { t } from "../lib/i18n";
import { type ControlId, type ControlValue, type Device } from "../wire";
import { BgEditor } from "./BgEditor";
import { Dropdown } from "./Dropdown";
import { Glyph } from "./glyphs";
import { Slider } from "./Slider";
import { Switch } from "./Switch";

// The panel is 1600x720; the core's preview is the same picture at 800x360, twice (with and without the cards). Card positions are in panel pixels.
const W = 1600;
const H = 720;
type Tab = "theme" | "playback" | "profiles";
type Part = "background" | "overlay";
type Over = { card: number; x: number; y: number; size: number };
const MIN_SIZE = 8;
const MAX_SIZE = 400;
const MAX_CAROUSEL = 16;

const ctl = (d: Device, id: ControlId) => d.controls.find((c) => c.id === id)?.value;
const on = (d: Device) => ctl(d, "enable") === true;

/** The core reports a refused handshake or a stopped renderer as a failed device; that is shown as it is, never as work in progress. */
export function LcdCard({ d, sel, pick }: { d: Device; sel: boolean; pick: () => void }) {
  const failed = d.status === "failed" || !!d.error;
  return (
    <button className={`mcard${sel ? " on" : ""}`} aria-pressed={sel} onClick={pick}>
      <span className="mscreen" aria-hidden>
        <span />
      </span>
      <span className="mtext">
        <b>{t("Cooler LCD")}</b>
        <span className="muted">{d.name}</span>
        <span className="status muted">
          <i className={`dot${on(d) && !failed ? " on" : ""}`} />
          {failed ? t("Not working") : on(d) ? t("On") : t("Off")}
        </span>
      </span>
    </button>
  );
}

function useVisible() {
  const [v, setV] = useState(document.visibilityState === "visible");
  useEffect(() => {
    const f = () => setV(document.visibilityState === "visible");
    document.addEventListener("visibilitychange", f);
    return () => document.removeEventListener("visibilitychange", f);
  }, []);
  return v;
}

// The last picture is kept between visits to the page, so it shows at once and the new one replaces it a moment later.
let lastPreview: string | null = null;

/** The core's preview JPEG, pulled five times a second while `live` (the core makes one that often at most). */
function usePreview(live: boolean) {
  const [src, setSrc] = useState<string | null>(lastPreview);
  useEffect(() => {
    if (!live) return;
    let dead = false;
    let timer = 0;
    let prev: Uint8Array | null = null;
    const pull = () =>
      lcdPreview()
        .then((buf) => {
          if (dead) return;
          const now = new Uint8Array(buf);
          // The same picture again (a still theme): no new blob, so nothing is decoded or redrawn.
          if (prev && prev.length === now.length && prev.every((b, i) => b === now[i])) return;
          prev = now;
          const next = URL.createObjectURL(new Blob([buf], { type: "image/jpeg" }));
          if (lastPreview) URL.revokeObjectURL(lastPreview);
          lastPreview = next;
          setSrc(next);
        })
        .catch(() => {})
        .finally(() => {
          if (!dead) timer = window.setTimeout(pull, 200);
        });
    pull();
    return () => {
      dead = true;
      clearTimeout(timer);
    };
  }, [live]);
  return src;
}

export function LcdSettings({ d }: { d: Device }) {
  const [error, setError] = useState<string | null>(null);
  const send = (control: ControlId, value: ControlValue) => {
    setError(null);
    sendCommand("lcd", control, value).catch((e) => setError(String(e)));
  };
  const visible = useVisible();
  // Preview is a 10 s lease in the core: renewed every 4 s while this is on screen, ended at once on hide, unmount or `pagehide`.
  useEffect(() => {
    if (!visible) return;
    const set = (v: boolean) => sendCommand("lcd", "preview", v).catch(() => {});
    set(true);
    const id = window.setInterval(() => set(true), 4000);
    const off = () => set(false);
    window.addEventListener("pagehide", off);
    return () => {
      clearInterval(id);
      window.removeEventListener("pagehide", off);
      off();
    };
  }, [visible]);
  const src = usePreview(visible);

  const themes = d.profiles;
  const theme = typeof ctl(d, "profile") === "string" ? (ctl(d, "profile") as string) : (themes[0] ?? "");
  const brightness = ctl(d, "brightness");
  const secs = ctl(d, "carousel");
  const chosen = String(ctl(d, "carousel_themes") ?? "").split(",").filter(Boolean);
  const failed = d.status === "failed" || !!d.error;

  const [tab, setTab] = useState<Tab>("theme");
  const [part, setPart] = useState<Part>("overlay");
  const [editing, setEditing] = useState(false);
  const [card, setCard] = useState(0);
  const [draftSecs, setDraftSecs] = useState<string | null>(null);
  const [draftSize, setDraftSize] = useState<string | null>(null);
  const [name, setName] = useState("");
  // The bytes of a picked png or jpg while the user fits it to the panel.
  const [fitting, setFitting] = useState<ArrayBuffer | null>(null);
  // Card edits are held here until Apply. An entry drops once the core reports the same values (after Apply, or if it was put back).
  const [draft, setDraft] = useState<Record<number, Over>>({});
  useEffect(() => {
    setDraft((p) => {
      const keep = Object.entries(p).filter(([i, v]) => {
        const c = d.cards[Number(i)];
        return c && !(c.x === v.x && c.y === v.y && c.size === v.size);
      });
      return keep.length === Object.keys(p).length ? p : Object.fromEntries(keep);
    });
  }, [d.cards]);
  // A different theme has different cards: edits to the old one do not carry over.
  useEffect(() => setDraft({}), [theme]);
  const dirty = Object.keys(draft).length > 0;
  const cardAt = (i: number) => draft[i] ?? d.cards[i];
  const sel = Math.min(card, Math.max(0, d.cards.length - 1));
  const at = cardAt(sel);
  // Drawn size in panel pixels at `size`, scaled from the core's measure of the card; the font size stands in until it is known.
  const drawn = (c: Device["cards"][number], size: number) => {
    const k = size / c.size;
    return { w: (c.w || c.size * 3) * k, h: (c.h || c.size) * k };
  };

  // Keeps the whole card on the panel and its size in range. Nothing is sent until Apply.
  const move = (i: number, x: number, y: number, size: number) => {
    const { w, h } = drawn(d.cards[i], size);
    x = Math.round(Math.max(0, Math.min(W - w, x)));
    y = Math.round(Math.max(0, Math.min(H - h, y)));
    size = Math.round(Math.min(MAX_SIZE, Math.max(MIN_SIZE, size)));
    setDraft((p) => ({ ...p, [i]: { card: i, x, y, size } }));
  };
  // One MoveCard per edited card, in order: the core accepts each before the next goes out, so its small queue never fills.
  const apply = async () => {
    setError(null);
    try {
      for (const v of Object.values(draft)) await sendCommand("lcd", "move_card", `${v.card},${v.x},${v.y},${v.size}`);
    } catch (e) {
      setError(String(e));
    }
  };
  const box = useRef<HTMLDivElement>(null);
  const where = (e: React.PointerEvent) => {
    const r = box.current!.getBoundingClientRect();
    return [((e.clientX - r.left) / r.width) * W, ((e.clientY - r.top) / r.height) * H] as const;
  };
  // Where inside the card the drag took hold, so the card does not jump to the pointer.
  const grab = useRef<[number, number] | null>(null);
  // The corner grip: the card's left and top, its size at the start, and its drawn width then.
  const rz = useRef<{ i: number; x: number; y: number; size: number; w: number } | null>(null);

  const commitSecs = () => {
    if (draftSecs == null) return;
    const n = Math.round(Number(draftSecs));
    setDraftSecs(null);
    if (draftSecs.trim() === "" || !Number.isFinite(n)) return;
    send("carousel", n <= 0 ? 0 : Math.min(3600, Math.max(5, n)));
  };
  const commitSize = () => {
    if (draftSize == null || !at) return;
    const n = Number(draftSize);
    setDraftSize(null);
    if (draftSize.trim() !== "" && Number.isFinite(n) && n !== at.size) move(sel, at.x, at.y, n);
  };

  const tabs: { id: Tab; label: string }[] = [
    { id: "theme", label: t("Theme") },
    { id: "playback", label: t("Brightness and carousel") },
    { id: "profiles", label: t("Profiles") },
  ];
  const parts: { id: Part; label: string }[] = [
    { id: "background", label: t("Background") },
    { id: "overlay", label: t("Overlay") },
  ];
  // Handles only in the theme's overlay, so the picture stays clean while the other settings are changed.
  // Edit mode: the preview shows the picture without its cards and every card is a movable patch of its own pixels.
  const handles = tab === "theme" && part === "overlay" && editing;
  const picked = d.cards[sel];

  return (
    <section className="mgroups" aria-label={t("Cooler LCD")}>
      <div className="mpanel">
        <div className="sechead">
          <Glyph name="monitor" size={16} />
          <h2>{t("Cooler LCD")}</h2>
          <span className="muted">{t("Shows themes with live values on the cooler's screen")}</span>
          <Switch checked={on(d)} label={t("Show on the LCD")} onChange={(v) => send("enable", v)} />
        </div>
        {failed && d.error && <p className="problem" role="alert">{t("The LCD is not working: {why}", { why: d.error })}</p>}
        <div
          ref={box}
          className="lpreview"
          tabIndex={0}
          role="application"
          aria-label={t("Preview. Drag a card, or select one and press W A S D to nudge it by 1 pixel, with Shift by 10. Press - or = to resize it.")}
          onKeyDown={(e) => {
            if (!at || !handles) return;
            const dir = { w: [0, -1], a: [-1, 0], s: [0, 1], d: [1, 0] }[e.key.toLowerCase()];
            const step = e.shiftKey ? 10 : 1;
            if (dir) {
              e.preventDefault();
              move(sel, at.x + dir[0] * step, at.y + dir[1] * step, at.size);
            } else if (e.key === "-" || e.key === "=" || e.key === "+") {
              e.preventDefault();
              move(sel, at.x, at.y, at.size + (e.key === "-" ? -step : step));
            }
          }}
        >
          {/* The core's preview is two pictures stacked: the LCD as shown on top, the same without its cards below. */}
          {src ? <img className={`lshot${handles ? " bare" : ""}`} src={src} alt="" draggable={false} /> : <span className="lskel" role="status" aria-label={t("Waiting for the preview…")} />}
          {handles &&
            src &&
            d.cards.map((card, i) => {
              const c = cardAt(i)!;
              const { w, h } = drawn(card, c.size);
              // Each card carries its own pixels: the part of the preview's top picture where the core drew it, scaled to the
              // new size, so the text follows the box over the card-free picture. The preview is two pictures tall, hence 2 * H.
              const pixels: React.CSSProperties =
                card.w > 0 && card.h > 0
                  ? {
                      backgroundImage: `url(${src})`,
                      backgroundRepeat: "no-repeat",
                      backgroundSize: `${(W / card.w) * 100}% auto`,
                      backgroundPosition: `${(card.x / Math.max(1, W - card.w)) * 100}% ${(card.y / Math.max(1, 2 * H - card.h)) * 100}%`,
                    }
                  : {};
              return (
                <button
                  key={i}
                  className={`lhandle${i === sel ? " on" : ""}`}
                  aria-label={card.label || card.kind}
                  aria-pressed={i === sel}
                  style={{ left: `${(c.x / W) * 100}%`, top: `${(c.y / H) * 100}%`, width: `${(w / W) * 100}%`, height: `${(h / H) * 100}%`, ...pixels }}
                  onPointerDown={(e) => {
                    e.currentTarget.setPointerCapture(e.pointerId);
                    setCard(i);
                    const [px, py] = where(e);
                    grab.current = [px - c.x, py - c.y];
                  }}
                  onPointerMove={(e) => {
                    if (!grab.current) return;
                    const [px, py] = where(e);
                    move(i, px - grab.current[0], py - grab.current[1], c.size);
                  }}
                  onPointerUp={() => (grab.current = null)}
                  onPointerCancel={() => (grab.current = null)}
                >
                  {i === sel && (
                    <span
                      className="lgrip"
                      aria-hidden
                      onPointerDown={(e) => {
                        e.stopPropagation();
                        e.currentTarget.setPointerCapture(e.pointerId);
                        // The size follows the pointer's distance from the card's left edge, scaled from the size it started at.
                        rz.current = { i, x: c.x, y: c.y, size: c.size, w };
                      }}
                      onPointerMove={(e) => {
                        const r = rz.current;
                        if (!r) return;
                        const [px] = where(e);
                        move(r.i, r.x, r.y, (r.size * (px - r.x)) / r.w);
                      }}
                      onPointerUp={() => (rz.current = null)}
                      onPointerCancel={() => (rz.current = null)}
                    />
                  )}
                </button>
              );
            })}
        </div>
        {/* Under the preview on every tab, so editing starts where the picture is. */}
        {d.cards.length > 0 && (
          <div className="mfield ledit">
            {editing ? (
              <>
                <button className="btn" disabled={!dirty} onClick={apply}>
                  {t("Apply")}
                </button>
                <button className="btn" disabled={!dirty} onClick={() => setDraft({})}>
                  {t("Reset")}
                </button>
                <button
                  className="btn"
                  onClick={() => {
                    setDraft({});
                    setEditing(false);
                  }}
                >
                  {t("Done")}
                </button>
                <span className="muted lhint">{t("Edits show on the LCD after Apply. Done drops edits not applied.")}</span>
              </>
            ) : (
              <button
                className="btn"
                onClick={() => {
                  setTab("theme");
                  setPart("overlay");
                  setEditing(true);
                }}
              >
                {t("Edit layout")}
              </button>
            )}
          </div>
        )}
      </div>

      <div className="mpanel">
        <div className="seg" role="tablist" aria-label={t("LCD settings")}>
          {tabs.map(({ id, label }) => (
            <button key={id} role="tab" aria-selected={tab === id} className={tab === id ? "on" : ""} onClick={() => setTab(id)}>
              {label}
            </button>
          ))}
        </div>

        {tab === "theme" && (
          <div role="tabpanel" className="ltab">
            {themes.length > 0 && (
              <div className="lrow">
                <span>{t("Theme")}</span>
                <Dropdown label={t("Theme")} value={theme} onChange={(v) => send("profile", v)} options={themes.map((p) => ({ value: p, label: p }))} />
              </div>
            )}
            <div className="lrow">
              <span>{t("Themes folder")}</span>
              <div className="mfield">
                <span className="muted lhint">{t("After copying a theme folder in, scan to list it")}</span>
                <button className="btn" onClick={() => send("scan", true)}>
                  <Glyph name="scan" />
                  {t("Scan")}
                </button>
              </div>
            </div>
            <div className="seg lpart" role="tablist" aria-label={t("Theme part")}>
              {parts.map(({ id, label }) => (
                <button key={id} role="tab" aria-selected={part === id} className={part === id ? "on" : ""} onClick={() => setPart(id)}>
                  {label}
                </button>
              ))}
            </div>

            {part === "background" && (
              <>
                <div className="lrow">
                  <span>{t("Image or GIF")}</span>
                  <div className="mfield">
                    <button
                      className="btn"
                      disabled={!!fitting}
                      onClick={() =>
                        lcdPickImage()
                          .then(async (path) => {
                            if (!path) return;
                            // A GIF keeps its frames, so it goes to the core as it is; a png or jpg is fitted to the panel first.
                            if (/\.gif$/i.test(path)) send("import_background", path);
                            else setFitting(await lcdPickedImage());
                          })
                          .catch((e) => setError(String(e)))
                      }
                    >
                      {t("Upload image")}
                    </button>
                  </div>
                </div>
                {fitting && (
                  <BgEditor
                    bytes={fitting}
                    done={async (jpeg) => {
                      setFitting(null);
                      if (!jpeg) return;
                      try {
                        send("import_background", await lcdStageImage(new Uint8Array(await jpeg.arrayBuffer())));
                      } catch (e) {
                        setError(String(e));
                      }
                    }}
                  />
                )}
                <p className="muted lnote">{t("A png or jpg is fitted to the panel here before it is sent; a GIF should be 1600 × 720, up to 8 MB. The image is copied into the themes folder, which needs the app to run as administrator.")}</p>
              </>
            )}

            {part === "overlay" &&
              (d.cards.length === 0 ? (
                <p className="muted">{t("This theme has no cards to move.")}</p>
              ) : !editing ? (
                <p className="muted lnote">{t("The preview shows the LCD as it is. Edit layout, under the preview, hides the text so you can place the cards.")}</p>
              ) : (
                <>
                  <div className="lrow">
                    <span>{t("Card")}</span>
                    <div className="lchips" role="group" aria-label={t("Cards")}>
                      {d.cards.map((c, i) => (
                        <button key={i} className={i === sel ? "on" : ""} aria-pressed={i === sel} onClick={() => setCard(i)}>
                          {c.label || c.kind}
                        </button>
                      ))}
                    </div>
                  </div>
                  <div className="lrow">
                    <span>{t("Position")}</span>
                    <b className="lpos">{at ? `x ${at.x}   y ${at.y}` : ""}{picked ? <span className="muted"> · {picked.label || picked.kind}</span> : null}</b>
                  </div>
                  <div className="lrow">
                    <span>{t("Size")}</span>
                    <div className="mfield">
                      <input
                        className="mnum lsecs"
                        type="number"
                        inputMode="numeric"
                        aria-label={t("Size")}
                        min={MIN_SIZE}
                        max={MAX_SIZE}
                        value={draftSize ?? (at ? at.size : "")}
                        onChange={(e) => setDraftSize(e.target.value)}
                        onFocus={(e) => e.target.select()}
                        onBlur={commitSize}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") commitSize();
                          if (e.key === "Escape") setDraftSize(null);
                        }}
                      />
                      <span className="muted lhint">{t("Font size in pixels, 8 to 400. Drag the corner of the selected card, or press - and =.")}</span>
                    </div>
                  </div>
                  <div className="lrow">
                    <span>{t("Move")}</span>
                    <span className="muted">{t("Drag it on the preview, or click the preview and press W A S D. Shift moves 10 pixels.")}</span>
                  </div>
                </>
              ))}
          </div>
        )}

        {tab === "playback" && (
          <div role="tabpanel" className="ltab">
            {typeof brightness === "number" && <Slider label={t("Brightness")} value={brightness} send={(n) => send("brightness", n)} />}
            <div className="lrow">
              <span>{t("Carousel seconds")}</span>
              <div className="mfield">
                <input
                  className="mnum lsecs"
                  type="number"
                  inputMode="numeric"
                  aria-label={t("Carousel seconds")}
                  min={0}
                  max={3600}
                  value={draftSecs ?? (typeof secs === "number" ? secs : 0)}
                  onChange={(e) => setDraftSecs(e.target.value)}
                  onFocus={(e) => e.target.select()}
                  onBlur={commitSecs}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") commitSecs();
                    if (e.key === "Escape") setDraftSecs(null);
                  }}
                />
                <span className="muted lhint">{t("0 is off, otherwise 5 to 3600")}</span>
              </div>
            </div>
            <div className="lrow">
              <span>{t("Themes in the carousel")}</span>
              <div className="lchecks" role="group" aria-label={t("Themes in the carousel")}>
                {themes.map((p) => (
                  <label key={p}>
                    <input
                      type="checkbox"
                      checked={chosen.includes(p)}
                      disabled={!chosen.includes(p) && chosen.length >= MAX_CAROUSEL}
                      onChange={(e) => send("carousel_themes", themes.filter((q) => (q === p ? e.target.checked : chosen.includes(q))).join(","))}
                    />
                    {p}
                  </label>
                ))}
              </div>
            </div>
          </div>
        )}

        {tab === "profiles" && (
          <div role="tabpanel" className="ltab">
            <div className="lrow">
              <span>{t("Save as")}</span>
              <div className="mfield">
                <input className="minput" aria-label={t("Profile name")} placeholder={t("Name for the shown theme")} maxLength={48} value={name} onChange={(e) => setName(e.target.value)} />
                <button
                  className="btn"
                  disabled={!name.trim()}
                  onClick={() => {
                    send("save_profile", name.trim());
                    setName("");
                  }}
                >
                  {t("Save")}
                </button>
              </div>
            </div>
            <div className="lrow">
              <span>{t("Apply")}</span>
              <div className="lchips" role="group" aria-label={t("Profiles")}>
                {themes.map((p) => (
                  <button key={p} className={p === theme ? "on" : ""} aria-pressed={p === theme} onClick={() => p !== theme && send("profile", p)}>
                    {p}
                  </button>
                ))}
              </div>
            </div>
            <p className="muted lnote">{t("A profile is a saved theme: its background and the cards where you moved them. Brightness and the carousel are not part of it; they stay as set in their own tab.")}</p>
          </div>
        )}
      </div>
      {error && <p className="problem" role="alert">{t("Could not change this: {why}", { why: error })}</p>}
    </section>
  );
}
