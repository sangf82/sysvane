import { useEffect, useRef, useState } from "react";
import { t } from "../lib/i18n";

// The panel is 1600x720. The picture is placed on a canvas of that size; what is inside it is what the cooler shows.
const W = 1600;
const H = 720;

/** Fits a png or jpg to the panel: drag to move, slide to zoom, or snap to Fill or Fit. `done` gets a 1600x720 JPEG, or null on cancel. */
export function BgEditor({ bytes, done }: { bytes: ArrayBuffer; done: (jpeg: Blob | null) => void }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [bmp, setBmp] = useState<ImageBitmap | null>(null);
  const [view, setView] = useState({ s: 1, x: 0, y: 0 });
  const [error, setError] = useState<string | null>(null);
  const drag = useRef<[number, number] | null>(null);

  const cover = bmp ? Math.max(W / bmp.width, H / bmp.height) : 1;
  const contain = bmp ? Math.min(W / bmp.width, H / bmp.height) : 1;
  const centred = (b: ImageBitmap, s: number) => ({ s, x: (W - b.width * s) / 2, y: (H - b.height * s) / 2 });

  useEffect(() => {
    let dead = false;
    createImageBitmap(new Blob([bytes]))
      .then((b) => {
        if (dead) return;
        setBmp(b);
        setView(centred(b, Math.max(W / b.width, H / b.height)));
      })
      .catch((e) => !dead && setError(String(e)));
    return () => {
      dead = true;
    };
  }, [bytes]);

  useEffect(() => {
    const c = canvas.current?.getContext("2d");
    if (!c || !bmp) return;
    c.fillStyle = "#000";
    c.fillRect(0, 0, W, H);
    c.drawImage(bmp, view.x, view.y, bmp.width * view.s, bmp.height * view.s);
  }, [bmp, view]);

  // Zoom around the middle of the panel, so the part you were looking at stays put.
  const zoom = (s: number) =>
    setView((v) => ({ s, x: W / 2 - ((W / 2 - v.x) / v.s) * s, y: H / 2 - ((H / 2 - v.y) / v.s) * s }));
  const scale = () => W / canvas.current!.getBoundingClientRect().width;

  return (
    <div className="lbg">
      {error ? (
        <p className="problem" role="alert">{error}</p>
      ) : (
        <canvas
          ref={canvas}
          className="lbgcanvas"
          width={W}
          height={H}
          aria-label={t("Drag the picture to position it")}
          onPointerDown={(e) => {
            e.currentTarget.setPointerCapture(e.pointerId);
            drag.current = [e.clientX, e.clientY];
          }}
          onPointerMove={(e) => {
            if (!drag.current) return;
            const k = scale();
            const [dx, dy] = [(e.clientX - drag.current[0]) * k, (e.clientY - drag.current[1]) * k];
            drag.current = [e.clientX, e.clientY];
            setView((v) => ({ ...v, x: v.x + dx, y: v.y + dy }));
          }}
          onPointerUp={() => (drag.current = null)}
          onPointerCancel={() => (drag.current = null)}
        />
      )}
      <div className="lrow">
        <span>{t("Zoom")}</span>
        <div className="mfield">
          <input
            type="range"
            aria-label={t("Zoom")}
            min={contain / 2}
            max={cover * 4}
            step={(cover * 4 - contain / 2) / 200}
            value={view.s}
            disabled={!bmp}
            onChange={(e) => zoom(Number(e.target.value))}
          />
          <button className="btn" disabled={!bmp} onClick={() => bmp && setView(centred(bmp, cover))}>
            {t("Fill")}
          </button>
          <button className="btn" disabled={!bmp} onClick={() => bmp && setView(centred(bmp, contain))}>
            {t("Fit")}
          </button>
        </div>
      </div>
      <div className="mfield">
        <button className="btn" disabled={!bmp} onClick={() => canvas.current?.toBlob((b) => done(b), "image/jpeg", 0.92)}>
          {t("Use this image")}
        </button>
        <button className="btn" onClick={() => done(null)}>
          {t("Cancel")}
        </button>
        <span className="muted lhint">{t("Drag the picture to position it, slide to zoom. The panel shows what is inside the frame.")}</span>
      </div>
    </div>
  );
}
