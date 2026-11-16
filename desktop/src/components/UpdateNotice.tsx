import { Popover } from "@animate-ui/react/primitives/base-ui/popover";
import { useState, type ReactNode } from "react";
import { t } from "../lib/i18n";
import { install, type Update } from "../lib/update";
import { Glyph } from "./glyphs";
import { Icon } from "./layout";

/** Release notes are `## Heading` and `- item` lines; anything else is a plain line. */
function Notes({ body }: { body: string }) {
  const out: ReactNode[] = [];
  let items: string[] = [];
  const flush = () => {
    if (items.length) out.push(<ul key={out.length}>{items.map((i, n) => <li key={n}>{i}</li>)}</ul>);
    items = [];
  };
  for (const raw of body.split("\n")) {
    const line = raw.replace(/\*\*|`/g, "").trim();
    if (!line) continue;
    if (/^[-*] /.test(line)) items.push(line.slice(2));
    else {
      flush();
      const h = /^#+\s*(.*)$/.exec(line);
      out.push(h ? <h3 key={out.length}>{h[1]}</h3> : <p key={out.length}>{line}</p>);
    }
  }
  flush();
  return <div className="notes">{out.length ? out : <p>{t("No changelog.")}</p>}</div>;
}

/** Small "Update" pill at the top right. Click opens the notes and the install button; the hover x hides it until the next start. */
export function UpdateNotice({ update }: { update: Update }) {
  const [hidden, setHidden] = useState(false);
  const [installing, setInstalling] = useState(false);
  if (hidden) return null;
  return (
    <Popover.Root onOpenChange={(o) => !o && installing && setInstalling(false)}>
      <span className="update-wrap">
        <Popover.Trigger className="update-chip">
          <Icon name="up" size={12} />
          {t("Update")}
        </Popover.Trigger>
        <button className="update-x" aria-label={t("Dismiss")} onClick={() => setHidden(true)}>
          <Glyph name="x" size={10} />
        </button>
      </span>
      <Popover.Portal>
        <Popover.Positioner className="up-pos" side="bottom" align="end" sideOffset={6}>
          <Popover.Popup className="up-popup">
            <Popover.Title className="al-title">{t("SysVane {v} is available.", { v: update.version })}</Popover.Title>
            <Notes body={update.body ?? ""} />
            <div className="row al-actions">
              <button
                className="primary"
                disabled={installing}
                onClick={() => {
                  setInstalling(true);
                  install(update).catch(() => setInstalling(false));
                }}
              >
                {installing ? t("Installing…") : t("Install and restart")}
              </button>
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
