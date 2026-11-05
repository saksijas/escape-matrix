---
name: room-event-log
description: Rules for recording state in Room's append-only SQLite event log and JSON exports. Use whenever you add or change a table, an event kind, a persona/memory/idea/rule mutation, a model or tool call path, or an export file in escape-matrix.
---

# Room event log

Room's promise is **record everything, overwrite nothing**. The event log is
the source of truth; tables are projections that can be rebuilt from it.
Spec: `docs/spec/room-spec.md` §15.2–15.4.

## Checklist for any new state

1. **Add an `EventKind` variant** with a serde-typed payload struct. Kind
   names are `area.verb` (`persona.versioned`, `memory.retrieved`).
2. **Emit the event before (or in the same transaction as) the projection
   write.** Never write a projection row without its event.
3. **Projection tables are append-only.** A change is a new row with
   `version = prev + 1` and `prev_id`. "Current" is a SQL view over the
   latest version. Add a migration trigger that `RAISE(ABORT)`s on
   `UPDATE`/`DELETE` for every history table.
4. **Link causality.** Every event has `caused_by` (the event that triggered
   it) and the `session_id`, `group_id`, `turn_id` it belongs to.
5. **Mutations carry provenance.** Persona, trait, rule and idea changes
   store `by` (actor kind + id + via), `reason`, `evidence` (memory/event
   ids), and `trial_id` when applicable.
6. **Add it to the export.** Decide which file in `exports/<session_id>/`
   carries it (§15.3) and extend the exporter.
7. **Extend the replay.** `room replay` must rebuild the new projection from
   events; the v0 acceptance E2E compares rebuilt vs live byte-for-byte.
8. **Update the E2E golden artifact** with `ROOM_UPDATE_ARTIFACTS=1` and
   review the diff — it is the readable record of what you changed.

## What must be recorded in full

| Path | Recorded |
|---|---|
| Model call | Exact request body (system prompt, injected memories, tool schemas, params), raw response, provider, model id, tokens (in/cached/out), USD, latency |
| Tool call | Args, raw result (search results verbatim, marked untrusted), outcome `ok`/`denied`/`queued`/`clamped` |
| Retrieval | Which memory ids were injected into which turn, with their scores |
| Session start | Full effective in-sandbox rule set + seating snapshot |
| Outer sandbox | Every approval, denial, clamp, budget exhaustion, kill |

## Never

- Secrets in any event, row, export, log line or fixture. Redact provider
  headers before recording a request.
- `UPDATE`/`DELETE` on history, "fixing" an old row, or storing only an
  aggregate (store each per-agent score; compute the median).
- Non-deterministic data in golden artifacts: normalise ids (`evt_0001`…)
  and timestamps in the E2E harness, not in the stored log.
