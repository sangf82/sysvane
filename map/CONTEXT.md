# How to walk this map

Read `map/AGENTS.md` first, then open either `effects/CONTEXT.md` (for a change) or one cluster `_index.md` + one card. Never slurp `objects/` wholesale; stay under ~8,000 tokens per task.

## Universes

| Universe | Meaning |
|---|---|
| `live` | In force. Implement and verify against these. |
| `leftover` | Still on disk (often in `docs/_archive/`), not the active path. Do not treat as spec. |
| `ghost` | Compiled or drafted, not wired end-to-end (e.g., `core/src/modules/fan/`). Do not wire to UI/hardware without owner sign-off. |

## Maintenance

- Templates live in `_templates/` (`object.md`, `process.md`).
- Rebuild generated indexes after adding/editing cards:
  `python -I map/_tools/index.py map/objects/wire map/objects/core map/objects/desktop map/objects/runtime map/processes`
- Verify links:
  `python -I map/_tools/links.py map`
