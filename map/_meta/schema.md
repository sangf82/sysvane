# Map schema

Closed node types for `map/`:

- `object` — a durable module, contract, UI surface, or runtime asset (`_templates/object.md`). Required frontmatter: `type`, `cluster`, `universe` (`live` | `leftover` | `ghost`), `status` (`stub` | `verified` | `stale`), `entity`.
- `process` — a repeating cross-module movement (`_templates/process.md`). Required frontmatter: `type`, `status`, `consumes`, `produces`.

Rules:
- One card per noun or verb; cite `path:line` relative to repo root.
- `status: verified` requires a date and verified source citations.
- Keep `Hits` / `Does not hit` strictly first-order.
- Record every confirmed outside-the-tree consumer on the card it lands on.
- Never hand-edit `_index.md`; run `map/_tools/index.py`.
