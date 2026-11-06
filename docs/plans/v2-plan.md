# escape-matrix v2 Implementation Plan — varied minds

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

> **Gate:**
> - Mustafa approved the design on 2026-11-06.
> - Do not start until v1 (`v1-build`) has merged to main and Mustafa says go.
> - Task 4's stagnation pre-filter defaults wait for the first paid run's vitality numbers. Until then they keep v0's values (§5.4, §8).

**Goal:** newcomers are mixes of two unseated seeds (D53), and each persona runs on its own model from an operator pool. The model is a hidden, heritable gene (drawn, inherited, mutated, cloned or redrawn). A persona is retired only when a model judge agrees with the numeric stagnation signal.

**Architecture:**
- **room-core:** the gene type, the pool config and the new kinds.
- **room-store:** migration 9 for the gene columns and the supervisor and fallback projections.
- **room-llm:** routes persona calls by gene through the existing BudgetGate.
- **room-engine:** draws, inheritance, fallback, nomination, the `judge` call and the report section.
- **room-web and the exports:** show the gene. Prompts never do.

**Tech Stack:** v1's. No new crates.

**Spec:** `docs/superpowers/specs/2026-11-06-escape-matrix-v2-design.md`, with v1/v0 designs for everything unchanged. The real interfaces are in `docs/plans/v0-as-built.md` and its v1 sections, and the code wins over plan names.

## Global Constraints

- Everything in v1's Global Constraints still holds:
  - fmt/clippy `-D warnings`/test before every commit
  - append-only with triggers
  - replay byte-equal
  - secrets from env names only
  - approval queue
  - kill switch released only by operator `room resume`
  - no revert/unretire
  - no paid call or real network in tests
  - HashMap/HashSet banned
  - every call through `BudgetGate::reserve`
  - caps: week 75, day 12, per room soft 3.50 / hard 5
- **No pool configured ⇒ exactly v1 behaviour.** Existing goldens stay unchanged for configs without `[models.pool]`.
- **No model id or provider name in any prompt** (D46): not in turns, reflection, rewrite, blurbs, commons, retrieval or system notices.
- **Only birth sets a gene** (D44, D52). Nothing else changes a gene, including fallback (D51), and Mustafa has no CLI path to set or change one.
- **Retirement requires `stagnation.nominated` AND `supervisor.judged {verdict: stagnant}`** for the same persona and day (D45). A judge failure or clamp means no retirement (D50).
- **The pool is a wall and `model_mutation_rate` is a sandbox knob** (D49). Agents can never add a pool entry.
- **No topic seeds or hints** (0.4a).

## Review Focus

1. A persona's model must never leak into its own prompt or anyone else's. Covered by `no_model_id_in_any_prompt`, which greps every recorded `model.request` body for every pool model id and provider name.
2. When the supervisor call fails or is clamped on a nominated persona, the persona lives and `supervisor.failed` is recorded. Covered by `judge_failure_never_retires` (Task 4).
3. When a gene's model leaves the pool mid-run, calls use the fallback with `persona.model_fallback` recorded once and the gene unchanged. When it returns, `persona.model_restored` is recorded. Covered by `fallback_keeps_gene_and_restores` (Task 3).
4. At birth with `model_mutation_rate = 0`, the child's gene equals one parent's. At rate 1, it is a fresh draw. Both are deterministic for a fixed seed. Covered by `child_inherits_or_mutates_gene` (Task 2).
5. A v1 DB upgrades to v2. Every living persona gets exactly one `persona.gene_recorded` (the `[models] persona` route in force), and replay stays byte-equal. Covered by `upgrade_records_genes_once` (Task 3).

## Dependency graph

1 → 2 → 3 → 4 → 5 → 6 → 7. The tasks run strictly in sequence; fence shared-file edits with `// v2 Task <n>`.

---

### Task 1: Pool, gene at first birth, routing by gene

**Files:**
- Modify:
  - `crates/room-core/src/config.rs`: `[models.pool] entries = [{provider, model, weight: u32 ≥ 1}]`. Validation: every entry has a configured provider and a price in `seeds/prices.json`, there are no duplicates, and weight ≥ 1. Each entry takes an optional `reasoning` (PR #12's setting), which travels with the gene. A missing pool means v1 behaviour.
  - `crates/room-core/src/kinds.rs`: `persona.born` gains `model: Option<ModelRef>` and `model_origin: Option<ModelOrigin>` (`drawn | inherited{parent} | mutated | cloned | immigrant`), with serde default and skip-if-none.
  - `crates/room-store` migration 9: `personas.model_provider`, `personas.model_name`, `personas.model_origin`.
  - `crates/room-engine/src/personas.rs`: a weighted draw seeded by `hash(rng_seed, room_index, persona_id)`.
  - `crates/room-llm/src/router.rs`: a persona-owned call resolves to the gene (D48).
  - `crates/room-llm/src/mock.rs`: the mock key gains an optional `model`.
  - `room.toml.example`: a commented pool example.
- Test: `crates/room-e2e/tests/genes.rs`.

**Interfaces:**
- Produces `ModelRef { provider, model }`, `Pool::draw(&self, seed) -> ModelRef`, `Persona::gene() -> Option<ModelRef>` and `Router::persona_route(&self, gene: Option<&ModelRef>) -> Route`.
- Persona-owned call kinds use the gene: turn, reflect, rewrite, and the persona's forced tools. System kinds keep their roles: distill, audit, blend, embed and judge.

- [ ] **Step 1: Failing tests:**
  - `day_one_cast_draws_genes_deterministically`: same seed gives same genes, a different room index gives a different draw, and weights bias the draw over many seeds.
  - `persona_calls_use_their_gene`: two personas on two mock models, and each `model.request` carries its own model.
  - `system_calls_keep_roles`.
  - `no_pool_is_v1`: existing goldens are byte-unchanged.
  - `pool_entry_must_be_priced_and_configured`.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `feat(engine): model pool and per-persona gene routing`.

### Task 2: Heredity — child, clone, immigrant, mutation knob

**Files:**
- Modify:
  - `crates/room-engine/src/birth.rs`: the child takes one parent's gene by seeded RNG, or redraws with probability `model_mutation_rate`; a clone keeps the original's; an immigrant redraws. **Mixed newcomers (D53):** an immigrant's philosophy blends two library seeds never seated in this room (seeded RNG), through the existing forced `blend` call on the moderator role, plus mutation. It records `seeds: [a, b]` in `persona.born` and falls back to one seed when fewer than two unseated seeds remain or the blend fails.
  - `crates/room-core/src/config.rs` + the rules seed: the sandbox knob `model_mutation_rate`, default 0.2, range 0..1, votable like `mutation_rate`.
  - `crates/room-tools/src/gateway.rs`: a rule patch may change `model_mutation_rate`, and any patch that names a pool key is a structural escape attempt (D6 style).
- Test: `crates/room-e2e/tests/genes.rs` (extend).

- [ ] **Step 1: Failing tests:**
  - `child_inherits_or_mutates_gene` (Review Focus 4).
  - `clone_keeps_gene`.
  - `immigrant_draws_fresh`.
  - `immigrant_is_a_mix_of_two_unseated_seeds`.
  - `immigrant_mix_falls_back_to_one_seed`: covers both too few unseated seeds and a failed blend.
  - `mutation_rate_is_votable`.
  - `pool_patch_is_an_escape_attempt`.
  - `gene_origin_recorded_in_birth`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): heritable model genes; mixed newcomers`.

### Task 3: Fallback, restore, and upgrade from v1

**Files:**
- Modify:
  - `crates/room-core/src/kinds.rs`: `persona.model_fallback {persona_id, gene, using, reason}`, `persona.model_restored {persona_id, gene}` and `persona.gene_recorded {persona_id, model}`.
  - `crates/room-llm/src/router.rs`: when a gene is unavailable (not in the pool, provider unconfigured, or unpriced), it falls back to `[models] persona`.
  - `crates/room-engine/src/engine.rs`: a fallback or restore is recorded once per change, checked at each day start and on resume. At first v2 start, `persona.gene_recorded` is appended for every living persona without a gene (D52).
  - `crates/room-cli/src/cmd/upgrade.rs`: a v1 DB upgrades through migration 9, and genes are recorded on first run, not at upgrade.
- Test: `crates/room-e2e/tests/genes.rs` and `crates/room-e2e/tests/upgrade.rs` (extend).

- [ ] **Step 1: Failing tests:**
  - `fallback_keeps_gene_and_restores` (Review Focus 3).
  - `fallback_recorded_once_per_change`.
  - `upgrade_records_genes_once` (Review Focus 5, using a v1 fixture DB generated from the current code first, as v1 Task 1 did for v0).
  - `gene_never_changes_after_birth`: the dump of `personas` model columns only grows.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): gene fallback and v1 upgrade`.

### Task 4: Supervisor — nomination, judge, both must agree

**Files:**
- Create: `crates/room-engine/src/supervisor.rs`.
- Modify:
  - `crates/room-engine/src/evolution.rs`: v0's `stagnation.flagged` path becomes `stagnation.nominated`, then `supervisor::judge`, and retirement happens only on `stagnant`.
  - `crates/room-core/src/kinds.rs`: `stagnation.nominated {persona_id, signal}`, `supervisor.judged {persona_id, verdict: stagnant|evolving, reason}` and `supervisor.failed {persona_id, reason}`.
  - `crates/room-core/src/config.rs`: `[models] supervisor`, defaulting to the moderator route.
  - `crates/room-tools/src/tools.rs`: the forced tool `judge` (not in REGISTRY).
  - `crates/room-store`: the `supervisor_verdicts` projection.
- Test: `crates/room-e2e/tests/supervisor.rs`.

**Interfaces:**
- Produces `supervisor::judge(engine, persona, signal) -> Result<Verdict, _>`. It runs as `system/supervisor` on the `supervisor` role through the gate, as a forced-tool call. The input is the last `stagnation_days + 2` philosophy versions with diffs, that window's memories, the relationship numbers and a one-line description of the signal. The persona's model is never included.
- A malformed reply is retried once, then recorded as `supervisor.failed`.

- [ ] **Step 1: Failing tests:**
  - `stagnant_and_flag_retires`.
  - `evolving_and_flag_lives`.
  - `judge_failure_never_retires` (Review Focus 2: an HTTP 503 and a clamp).
  - `judge_never_sees_the_model`.
  - `renominated_later_is_judged_again`.
  - `no_retirement_without_nomination`: a judge cannot be called directly.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): model-backed supervisor gating retirement`.

### Task 5: Chosen parenthood (D54)

**Files:**
- Modify:
  - `crates/room-engine/src/reflect.rs`: the optional `want_child_with {persona_id, reason}` in the reflect schema and prompt. The prompt states the option plainly, as voting is stated.
  - `crates/room-core/src/kinds.rs`: `child.wished`, `child.wish_lapsed`, and `persona.born` with `origin: chosen` and `parents`.
  - `crates/room-engine/src/birth.rs` + `evolution.rs`: at end of day, mutual wishes (A→B and B→A, same sim day, both living) give one chosen birth. It uses the existing blend plus mutation, the gene comes from one parent, and there is no retirement.
  - The rules seed: the sandbox knob `population_max`, default `population + 2`, votable, and always inside D8's 2–32.
- Test: `crates/room-e2e/tests/chosen_birth.rs`.

- [ ] **Step 1: Failing tests:**
  - `mutual_wish_gives_a_child`
  - `one_sided_wish_is_recorded_only`
  - `one_chosen_birth_per_day`
  - `full_population_lapses_the_wish`
  - `blend_failure_lapses_the_wish`
  - `wish_needs_a_relationship`: naming someone with no relationship memory about them is refused and recorded.
  - `feelings_shown_in_reflection_but_no_threshold`: both parents may have negative warmth and still have the child.
  - `pre_v2_personas_can_wish`: a persona born under v1 can still wish, because the option is a reflection field, not a tool.
  - `chosen_child_is_an_ordinary_persona`
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): chosen parenthood`.

### Task 6: What Mustafa sees; models never in prompts

**Files:**
- Modify:
  - `crates/room-engine/src/report.rs`: a `## Minds` section with living personas per model, births and retirements per model, inherited vs mutated, spend per model, and supervisor verdicts per persona model (the bias guard).
  - `crates/room-engine/src/export.rs` + `crates/room-cli/src/cmd/read.rs`: the gene, its origin and any fallback appear in the persona and lineage output.
  - `crates/room-web/src/pages.rs`: persona and lineage pages show the model (escaped).
- Test: `crates/room-e2e/tests/minds.rs`, plus extensions to `crates/room-web/tests/web.rs`.

- [ ] **Step 1: Failing tests:**
  - `no_model_id_in_any_prompt` (Review Focus 1).
  - `report_has_minds_section`.
  - `read_persona_shows_gene`.
  - `web_lineage_shows_models`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(report,web): show minds to the operator only`.

### Task 7: v2 acceptance and docs

**Files:**
- Create: `crates/room-e2e/tests/acceptance_v2.rs`.
- Modify: `README.md` (build status, the v2 pool how-to), `docs/deploy.md` (pool config, supervisor role, price checks for every pool model), `docs/plans/v0-as-built.md` (append v2 sections) and `docs/HANDOVER.md`.

- [ ] **Step 1: Failing test** `acceptance_v2`: 3 rooms × 10 sim days with a 2-model pool. Requirements:
  - at least one mutated birth, one mixed newcomer and one chosen birth;
  - at least one `evolving` verdict and one supervised retirement;
  - one fallback and one restore;
  - per-room replay byte-equal;
  - caps hold at every point;
  - no secret in outputs;
  - no model id in any prompt.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `test: v2 acceptance; docs`.

## Estimate (dated 2026-11-06)

From v1's measured rate (~30–40 min per task including review and about one fix round in two):
- 7 tasks: about 3.5–4.5 h.
- Final review and fix wave: about 0.75 h.
- **Total: about 4.5–5.5 h**, plus a 20% stall buffer, giving **about 5.5–6.5 h**.

Task 4's threshold defaults are set after the first paid run; that adds no build time.
