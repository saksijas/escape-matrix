# escape-matrix v2 design — varied minds

Status: **approved by Mustafa 2026-11-06.** Plan: `docs/plans/v2-plan.md`. Build starts after v1 merges and Mustafa says go.
Builds on the v1 design (`2026-11-06-escape-matrix-v1-design.md`) and the v0 design. Everything not
named here is unchanged.

Mustafa's priorities for what follows v1, in order (chat 2026-11-06):
1. **Smarter, more varied minds** → this document (v2).
2. Rooms meet each other → v3 (sketch in §10).
3. Evolution gets teeth → v4 (§10).
4. You run it from the web → v5 (§10).

## 1. Why

In v1 every persona runs on the same model and differs only in its written philosophy. In practice
that is one mind playing several parts. v2 gives each persona its own model from a pool, so a room
holds genuinely different thinkers.

v2 also replaces v0's word-overlap stagnation rule with a model judge. That rule probably never fires
with real models, which is the known risk from v0's handover.

## 2. Goals, non-goals, anti-goals

**Goals**
- **A model per persona.** Each persona runs on one model from an operator-configured pool. Models
  can be cheap or strong, and from any configured provider.
- **The model is a heritable gene.** It is drawn at first birth. A child inherits it from one
  parent, mutation can switch it, a clone keeps it and an immigrant draws a new one. Selection then
  acts on models as well as philosophies.
- **A model-backed supervisor.** It judges whether a flagged persona is still evolving. Retirement
  needs **both** the numeric signal **and** the judge's "stagnant" verdict.
- **Visible to Mustafa, hidden from personas.** Reports, `room read`, exports and the web view show
  each persona's model. Prompts never do.

**Non-goals (v2):**
- personas choosing or requesting their own model
- per-persona spend caps
- fine-tuning
- rooms meeting each other (v3)
- tournaments and alliances (v4)
- any write path in the web view (v5)
- Postgres

**Anti-goals:**
- Mustafa assigning a model to a persona. "Mustafa never edits personas" still holds.
- A model name or brand in any prompt.
- One model's verdict alone ending a persona.
- Any topic seed or hint (0.4a still holds).

## 3. Decisions (Mustafa, 2026-11-06)

| # | Decision | Choice |
|---|---|---|
| D43 | v2 focus | Varied minds first; then rooms meet (v3), evolution teeth (v4), web control (v5) |
| D44 | How a persona gets its model | **Heritable gene**: drawn at first birth, inherited, mutable, kept by clones, redrawn by immigrants |
| D45 | Supervisor authority | **Judge and numbers must agree.** Neither retires a persona alone |
| D46 | Does a persona know its model? | **No.** It is a hidden trait. It is never in its own prompt or in others' blurbs |
| D53 | Newcomers | **Mixed newcomers** (Mustafa, after the first paid run): an immigrant is a blend of two library seeds never seated in this room, plus a random mutation, not one seed as-is |
| D54 | Chosen parenthood | **Two personas can choose to have a child** (Mustafa): when both name each other on the same day, a child is born from the two of them, with no retirement needed. As built (ruling V-R13): a wish between direct kin (parent and child, or two children of a shared parent) is refused and recorded like a wish naming a stranger |

## 4. Builder calls (mine, each open to Mustafa's veto in §8)

| # | Call |
|---|---|
| D47 | Pool in `room.toml` `[models.pool]`: a list of `{provider, model, weight}`. Weights only bias the draw. Every entry must be priced in `seeds/prices.json` and its provider configured, or boot refuses. |
| D48 | Persona-owned calls use the gene: turns, reflection, philosophy rewrite and the persona's own forced tools. System calls keep their roles: distillation, the auditor, the birth blend, embeddings, the supervisor (new `supervisor` role) and the chronicler (its own optional `chronicler` role, from main's PR #20; absent, the moderator's). As built (ruling V-R5): the birth blend keeps its as-built `persona` role, not the moderator role. |
| D49 | `model_mutation_rate`, default 0.2, is a **sandbox knob**: a room rule personas may vote on, like `mutation_rate`. The pool itself is a **wall** (config), so personas can never add a model. |
| D50 | The supervisor runs only when the numeric rule flags a persona, which keeps it cheap. If it is clamped, fails or replies malformed, there is no verdict, so no retirement that day. The fail-safe direction is to keep the mind. Final fix wave (Mustafa 2026-11-06, ruling V-R14), two fixed engine walls, not votable: **at most one stagnation retirement per room per day** (nominees are judged longest no-rewrite streak first; once one retires, the rest are `stagnation.deferred` and not judged), and **a 3-day cooldown after `evolving`** (no nomination on the next 3 days). |
| D51 | When a living persona's model leaves the pool or its provider: the gene is kept, and the persona runs on a fallback route. As built (ruling V-R10), the fallback is per persona: the Moderator falls back to `[models] moderator`, every other persona to `[models] persona`. The switch is recorded once as `persona.model_fallback`. It returns to its gene automatically if the model comes back. The gene never changes except by birth. |
| D52 | Upgrade v1→v2: personas without a gene get the route that was in force, recorded once at first v2 start as a system `persona.gene_recorded`. As built (V-R10), that route is `[models] moderator` for the Moderator and `[models] persona` for everyone else, and it is recorded only once a pool is configured. Old `persona.born` events are untouched. |

## 5. How it works

### 5.1 The pool and the draw (D44, D47)
- Config:
  ```toml
  [models.pool]
  entries = [
    { provider = "anthropic", model = "claude-haiku-4-5", weight = 3 },
    { provider = "openrouter", model = "<strong model>", weight = 1 },
  ]
  ```
- With no pool configured, behaviour is exactly v1: every persona uses `[models] persona`, and the
  goldens are unchanged.
- **First birth** (the day-1 cast, including the Moderator and the Innovator): a weighted draw seeded
  by `hash(rng_seed, room_index, persona_id)`, which is deterministic.
- The gene is recorded in `persona.born` as `model {provider, model}`, the same way D5 recorded
  `tools_allowed`.

### 5.2 Heredity (D44, D49)
- **Child:**
  - It takes the gene of one of its two parents, chosen by the seeded RNG.
  - With probability `model_mutation_rate` it redraws from the pool instead.
  - The draw and the reason (`inherited from <parent>` | `mutated`) are recorded in `persona.born`.
- **Clone:** keeps the original's gene.
- **Immigrant:** fresh weighted draw.
- **Mixed newcomer (D53):** an immigrant's philosophy is a blend of two library seeds never seated in this room, chosen by the seeded RNG, plus the usual random mutation. It is one forced-tool `blend` call on the role child births already use, which as built is the `persona` role (ruling V-R5). Both seed ids are recorded as `seeds: [a, b]` in `persona.born`. If fewer than two unseated seeds remain, it falls back to one seed. If the blend fails, the room falls back to the single seed and records why. It never blocks a birth.
- No other event can change a gene, and a retired persona's gene is never reused.

### 5.3 Routing and money (D48)
- **Routing:** the router resolves a persona call to `persona.gene`, or to the fallback (D51). It
  goes through the same BudgetGate with that model's price, so a strong model spends its room's
  budget faster. That cost pressure is part of the selection.
- **Caps unchanged:** shared week $75, day $12, per room $3.50 soft and $5 hard.
- **Mock:** the mock key gains the model, so E2E tests can give different models different canned
  behaviour.

### 5.4 Supervisor (D45, D50)
- **When it is called.** The numeric rule stays a votable sandbox rule (`stagnation`). It now
  *nominates* a persona: v0 flags it, and v2 records `stagnation.nominated`.
- **What it reads.** On nomination, one forced-tool `judge` call runs as `system/supervisor` on the
  `supervisor` role. It sees:
  - the persona's last `stagnation_days + 2` philosophy versions with their diffs
  - that window's memories
  - its relationship numbers
  - a one-line description of the numeric signal

  It does **not** see the persona's model.
- **Verdicts.**
  - `stagnant` leads to retirement and birth exactly as v0 does.
  - `evolving` is recorded as `supervisor.judged {persona, verdict, reason}`, and the persona lives.
    This is not a reprieve, because no retirement was ever decided.
  - The persona can be nominated again later, but not on the 3 days after an `evolving` verdict
    (see below).
- **One retirement per room per day** (Mustafa 2026-11-06, ruling V-R14; a fixed engine wall, not
  a sandbox knob). Nomination is unchanged: every persona the rule trips is recorded as
  `stagnation.nominated`. The nominees are then judged in order of their no-rewrite streak
  (consecutive days, ending today, under the rule's bounds), longest first, ties in seating order.
  The first `stagnant` retires. Every nominee after that is not judged; it is recorded as
  `stagnation.deferred {persona_id, reason: "one retirement a day"}`, caused by its nomination.
  Nominees judged before it (`evolving`, or failed) keep their outcome. "Already retired today" is
  read from the log (`persona.retired {reason: stagnation}` of the day), so a resumed tick keeps the
  cap. A deferred persona was not judged, so it has no cooldown and can be nominated the next day.
- **Cooldown after `evolving`** (Mustafa 2026-11-06, ruling V-R14; fixed at 3 days, not the votable
  `stagnation.days`). A persona judged `evolving` on day *d* is not nominated on days *d*+1 to
  *d*+3. It is read from the log (`supervisor_verdicts`).
- **Lock before migrate** (final fix wave, I4). `room run`, `start` and `resume` take the room's
  process lock before they open the DB, since the open migrates it. The append-only commands that run
  beside a live service (`approve`, `reply`, `nudge`, `chronicle`, `read`) migrate a DB only under
  the lock: while another process holds it they refuse ("stop the service first") and leave the DB
  at its version.
- **Thresholds.** Set from the first paid run (Mustafa 2026-11-06, ruling V-R12): the rule nominates
  on **"no philosophy rewrite for 3 days"**: `rewrite_delta_lt = 0.05`, `days = 3`, and
  `memory_novelty_lt = 1.0`, so novelty no longer gates the nomination. In room_1 it was 0.78–0.86 on
  every day, so the v0 bound of 0.2 never fired. Novelty is still shown to the judge as evidence.
  The rule stays a votable sandbox rule.
  - **One-time switch.** At its first v2 start, a room whose `stagnation` rule is still *exactly* the
    v0 default (`0.05 / 0.2 / 3`, so `days == 3`) gets one recorded system `rule.applied` to the new
    default (reason "v2 default, Mustafa 2026-11-06"). A room that voted other values, including
    another `days`, keeps its own. A room that later votes back to the v0 values is never switched
    again.
- **Bias guard.** The default supervisor role is the moderator role's model. As built, the chronicler
  has its own optional `[models] chronicler` role in the same way (main's PR #20), and is never
  gene-routed either. The daily report shows
  verdicts per persona model, so a judge that favours its own family is visible.

### 5.5 What Mustafa sees (D46)
- **Daily report:** gains a `## Minds` section:
  - living personas per model
  - births and retirements per model, and inherited vs mutated genes
  - spend per model
  - supervisor verdicts
- **CLI and exports:** `room read persona <id>` and the exports include the gene and any fallback.
- **Web view:** the persona and lineage pages show the model on each node.
- **Prompts:** no prompt, blurb, commons render or retrieval text contains a model id. A test
  greps every recorded prompt.

### 5.6 Upgrade (D52)
- **Migration:** a schema migration adds the gene columns.
- **Personas without a gene:** at first v2 start, `persona.gene_recorded` (system) is appended for
  each living persona that has none.
- **Replay:** stays byte-equal, and the v1 acceptance test still passes.

### 5.7 Chosen parenthood (D54)
- **How a persona asks.** In its end-of-day reflection, a persona may name one living persona it wants a child with. This is an optional `want_child_with {persona_id, reason}` field on the reflect schema.
  - It lives in reflection, not in a new tool, so every living persona can use it, including those born before v2 (D5 fixes tools at birth, not reflection fields).
  - The prompt states the option plainly, the same way voting is stated. It is a capability, not a topic hint.
- **It comes from the relationship** (Mustafa: "if they feel relation between each other they can decide to have a child").
  - A persona can only name someone it holds a relationship view of: at least one relationship memory about them. A real relation must exist.
  - In that reflection, the persona sees its own current respect and warmth toward each candidate.
  - **No number gates it.** Their feelings decide, so rivals may choose a child too.
- **Mutual consent.** If A names B and B names A on the same sim day, and both are still living, a **chosen birth** happens at the end of that day.
  - The child is a blend of the two (the existing `blend` call plus mutation). It takes its gene from one of them (D44), and its lineage records `origin: chosen` with both parents.
  - No one is retired.
  - A one-sided wish is recorded and has no effect. It is still the relationship's business: the other persona may read it in the commons only if the wisher posts it there.
- **Limits.**
  - At most one chosen birth per room per day.
  - Only when the living population is below the sandbox rule `population_max`: a new knob, default `population + 2`, votable, and always inside D8's 2–32 wall.
  - Every call goes through the gate. If the blend fails or is clamped, no birth happens, and the wish lapses with a recorded reason.
- **Children of chosen births** are ordinary personas: subject to stagnation, the supervisor and further births.

## 6. New and changed events

- `persona.born` gains `model {provider, model}` and `model_origin: drawn | inherited(<parent>) |
  mutated | cloned | immigrant`. Old events deserialize without it.
- `persona.gene_recorded {persona_id, model}` (upgrade only)
- `persona.model_fallback {persona_id, gene, using, reason}` and `persona.model_restored`
- `stagnation.nominated {persona_id, signal}`
- `supervisor.judged {persona_id, verdict, reason}`
- `supervisor.failed {persona_id, reason}`
- `stagnation.deferred {persona_id, reason}` (final fix wave: not judged, the day's one retirement
  was taken)
- `child.wished {persona_id, with, reason}` (from reflection) and `persona.born` with `origin: chosen, parents: [a, b]`
- `child.wish_lapsed {a, b, reason}` (population full, already one chosen birth today, blend failed)

## 7. Testing and acceptance
- **E2E with model-keyed mocks:**
  - a deterministic draw
  - inheritance from one parent
  - mutation rate 0 and 1
  - a clone keeps its gene, an immigrant draws a new one
  - a pool change leads to fallback and restore
  - judge and numbers must agree (stagnant + flag retires; evolving + flag lives; judge failure
    lives)
  - no model id in any prompt
- **v2 acceptance:** 3 rooms × 10 sim days with a 2-model pool, at least one mutated birth and one
  supervisor `evolving` verdict. Per-room replay is byte-equal, caps hold, there are no secrets, and
  no model id appears in any prompt.

## 8. Open for Mustafa
- The pool itself: which models, and their weights. A good start is 2–3 cheap models plus one
  strong one at weight 1.
- The `model_mutation_rate` default (0.2).
- The supervisor's model, and whether it may also be in the pool.
- New stagnation pre-filter defaults, set from the first paid run's vitality numbers.
- Whether the supervisor also gets a weekly look at every persona (more cost, earlier signal) or
  only judges nominations (D50).

## 8a. Lessons from the first paid run (2026-11-06)
- **Open-weight pool.** Mustafa's OpenRouter account cannot use closed-weight models (Anthropic, Google, OpenAI). The pool and its examples use open-weight models: DeepSeek, Kimi, Qwen, GLM. Boot validation already refuses unpriced entries.
- **Reasoning per entry.** Reasoning models spend output tokens thinking: 20 of 53 DeepSeek replies were cut off, and Kimi K2.6 never made a forced call. PR #12 added a per-model `reasoning` setting and a one-time token-budget escalation. Every pool entry carries its own optional `reasoning`, inherited with the gene.
- **Supervisor model.** The supervisor's model must reliably make forced tool calls. The default is the moderator route. The docs recommend a non-reasoning model, or `reasoning = "off"`.
- **Stagnation thresholds.** Set the defaults from room_1's `vitality.computed` spread before Task 4 ships.

## 9. Left to the builder
- Exact prompt wording for `judge`.
- Migration mechanics.
- The fallback detection points.
- The report layout.
- Mock key shape.

## 10. Roadmap after v2 (sketches, not designs)
- **v3 — rooms meet.**
  - Personas can migrate between rooms. A room can recruit, and a persona can leave.
  - A crowded room can split into a new room, which is the README's "spin up a new group".
  - A cross-room commons.
  - Needs: cross-room identity, migration events, and room birth and death. The budget gate already
    spans rooms.
- **v4 — evolution gets teeth.**
  - Challenges or tournaments between personas.
  - Alliances, as recorded pacts.
  - Fitness that changes survival odds.
  - Blank-slate respawn.
- **v5 — run it from the web.**
  - Approve, deny, reply and nudge from the web view, behind real authentication.
  - Live cost, and push alerts.
  - The CLI stays the reference path.
