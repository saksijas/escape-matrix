# Handover — 2026-11-06 (after v2)

## State

- **v0, v1 and v2 are built.** v2 Tasks 1–7 are on branch `v2-build`,
  rebased onto `main` after PR #20 (the optional `[models] chronicler`
  role). Every task was reviewed. fmt and clippy (`-D warnings`) are clean
  and `cargo test --workspace` is green. No test calls a paid API.
- **The first paid run happened on `main`** (room_1, open-weight models on
  OpenRouter). Its lessons are in design v2 §8a. That live `room.db` is
  still on schema 9 (main).
- **What v2 adds** (design
  `docs/superpowers/specs/2026-11-06-escape-matrix-v2-design.md`; real
  interfaces in the v2 sections at the end of `docs/plans/v0-as-built.md`):
  - **A model per persona.** `[models.pool]` holds weighted entries. Each
    persona draws one at its first birth and keeps it as a hidden gene. A
    child inherits one parent's gene or, at `model_mutation_rate` (default
    0.2, votable), redraws it. A clone keeps its gene, and a newcomer draws
    a fresh one.
  - **Mixed newcomers.** An immigrant is a blend of two library seeds never
    seated in the room, plus the random mutation.
  - **Fallback and restore.** While a gene's model is out of the pool,
    unpriced or unconfigured, the Moderator runs on `moderator` and
    everyone else on `persona`. This is recorded once
    (`persona.model_fallback`), and restored automatically.
  - **A model-backed supervisor.** It has an optional `[models] supervisor`
    role and defaults to `moderator`. The numeric `stagnation` rule
    nominates; one forced `judge` call rules; only both together retire. A
    failed or clamped judgement keeps the persona.
  - **New stagnation default** (V-R12): "no philosophy rewrite for 3 days".
    Novelty is shown to the judge only. A room on the exact v0 default is
    switched once at its first v2 start.
  - **Chosen parenthood.** Two personas who name each other in the same
    day's reflection get a child, below `population_max` (default
    `population + 2`). Kin cannot choose each other (V-R13).
  - **What Mustafa sees.** A `## Minds` report section, the gene in `room
    read persona`, the exports, the lineage and the web view. No prompt
    ever names a model or a provider.
  - **The chronicler** runs on its own optional `[models] chronicler`
    role (main's PR #20) and is never gene-routed.
- **Acceptance:** `crates/room-e2e/tests/acceptance_v2.rs`. Three rooms run
  for ten sim days on the mock, with a two-model pool, the supervisor and
  chronicler on their own roles, and embeddings on. Three `room run`s cover
  the pool, one model out (fallback) and the model back (restore). It
  checks replay per room and for the whole DB, the cap walk, the
  append-only check, that no secret appears in the DB, exports, reports or
  web pages, and that no model id or provider name appears in any recorded
  request body.
- **Schema:** 11. Migration 10 adds the gene columns and 11 adds
  `supervisor_verdicts`. Opening an older `room.db` (schema 2 or later)
  migrates it **in place**.
- **Ledger:** the controller adds the v2 actuals to `docs/ledger.md`.

## What to do first: switch Mustafa's live DB to v2 (Mustafa's steps)

No agent calls a paid API or touches the live `room.db`. Model ids below
are Mustafa's choice from 2026-11-06 and are **unverified** until checked
against OpenRouter's model list.

1. **Probe Qwen and GLM forced-tool calls first.** Use the curl in
   `docs/deploy.md` *Models per persona* step 4, once per model, with
   reasoning off. A `null` `tool_calls` fails: use the fallback
   (`qwen/qwen3.7-flash`, `z-ai/glm-4.7-flash`) and probe that.
2. **Prices.** Add a row to `seeds/prices.json` for every model below,
   copied from OpenRouter's own model pages, with `verified: true` only
   after checking. A paid run refuses any unpriced role or pool model.
3. **`room.toml`:**

   ```toml
   [models]
   moderator  = { ... }   # unchanged
   persona    = { ... }   # unchanged
   supervisor = { provider = "openrouter", model = "moonshotai/kimi-k2-0905" } # unverified
   chronicler = { provider = "openrouter", model = "moonshotai/kimi-k2-0905" } # unverified

   [models.pool]
   entries = [
     { provider = "openrouter", model = "deepseek/deepseek-v4-flash", weight = 3, reasoning = "off" }, # unverified
     { provider = "openrouter", model = "qwen/qwen3.8-flash", weight = 2, reasoning = "off" },         # unverified
     { provider = "openrouter", model = "z-ai/glm-5.3-flash", weight = 2, reasoning = "off" },         # unverified
     { provider = "openrouter", model = "moonshotai/kimi-k2-0905", weight = 1 },                       # unverified
   ]
   ```

   Set `reasoning = "off"` wherever the model supports it. Kimi K2-0905 is
   not a reasoning model. If the supervisor ever replies without its tool
   (`supervisor.failed`), move it to a non-reasoning model.
4. **Stop the room and back up the DB** (`docs/deploy.md` §6 and §7).
   Opening the DB with the v2 binary **migrates it in place** (9 → 11),
   and there is no way back on the same file. Keep the backup as the
   rollback.
5. **Start v2** (`room run`). Expect these recorded system events at the
   first start, once each:
   - `rule.applied` seeding `model_mutation_rate`;
   - a `persona.gene_recorded` per living persona: the route it ran on, so
     `moderator` for the Moderator and `persona` for the rest;
   - `rule.applied` switching `stagnation` to the new default, if room_1
     still has the exact v0 value.

   A recorded gene that is not in the pool runs on its role's route. When
   that route is the gene itself, nothing more is recorded. Births from
   then on draw from the pool.

## What to watch after the switch

- **`## Minds`** in each daily report: living personas, births and
  retirements per model, spend per model, and supervisor verdicts per
  model. If one model family is never judged `stagnant` while the others
  are, the judge may favour its own family (the bias guard).
- **`supervisor.failed`**: the judge's model did not make its forced
  call, or its provider failed. Nobody retires that day. Repeated
  failures mean the supervisor needs another model.
- **`persona.model_fallback`**: a pool model was removed, unpriced, or its
  provider dropped. The persona keeps its gene and returns when the model
  is back.
- **Nomination rate**: with "no rewrite for 3 days", personas that stop
  rewriting are nominated daily. Each nomination costs one judge call.
- **`child.wished` / `child.wish_lapsed`**: how often personas choose
  children, and why wishes lapse (`full`, one a day, blend failed, kin).
- **`reflection.failed`** per model: a pool model that cannot follow the
  reflect schema starves its personas' memory and identity, and selection
  will remove them.
- **Spend**: `room read costs`, the reports' Spend section, `/spend` in the
  web view. A stronger pool model spends its room's budget faster.

## Known limitations (accepted; not bugs to fix now)

v2 (deferred review minors):
- `--history` / `vN` exports carry no gene, and the lineage text tree
  shows no model (T6 m2, m3). `lineage.json` and `room read persona` do.
- The judge's input shows relationship numbers without filtering
  quarantined memories (T4 m4).
- A mock run with no fixture for a newcomer's blend stops the day instead
  of falling back to one seed (T3 m6, test-only).
- A gene-less clone gets a `persona.gene_recorded` at the next day start
  (T3 m2, documented).
- The acceptance golden `tests/e2e/artifacts/acceptance_v2.e2e.jsonl` is
  about 4 MB.

v1 and v0 limitations are unchanged; see the v1 handover in git history
(`git show 2a3aa9e:docs/HANDOVER.md`).

## Plugins and skills

`.claude/settings.json` registers three marketplaces (superpowers,
anthropic-agent-skills, claude-plugins-official) and enables their
plugins. Project skills: `delivery-ledger` and `room-event-log`, mirrored
in `.agents/skills/` for non-Claude agents.

## Next agent: start here

1. Read `CLAUDE.md`, `AGENTS.md`, the designs (v0, v1, v2),
   `docs/plans/v0-as-built.md` (v2 sections last) and the decision log.
2. Do not call a paid API, and never read or open the live `room.env`,
   `room.toml` or `room.db`. The switch above is Mustafa's. Help with the
   checklist if asked.
3. After a few v2 days, read the Minds sections and bring Mustafa what
   they show: verdicts per model, spend per model, and whether the
   nomination rate is sane. Get that before v3 (rooms meet, design v2
   §10).
