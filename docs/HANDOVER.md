# Handover — 2026-11-07 (after v2.2)

## State (v2.2)

- **v2.2 ("genes of character") is built** on branch `v2.2-build` (from
  `main` `1ae2e42`, not pushed): Tasks 1–6 with 5b. fmt and clippy (`-D
  warnings`) are clean and `cargo test --workspace` is green. No test
  calls a paid API. Design
  `docs/superpowers/specs/2026-11-06-escape-matrix-v2.2-genes-design.md`
  (G1–G19); real interfaces in `docs/plans/v2.2-as-built.md`.
- **The live rooms run on `main` (v2.1 plus the fixes after it)**, restarted
  on `aa00461` overnight (`docs/decisions/2026-11-07-overnight-build.md`).
  v2.2 has not touched them.
- **What v2.2 adds** (all behind `[paths] traits = "seeds/traits"`; a room
  without it is v2.1 exactly):
  - **A trait library** (`seeds/traits/*.json`, 356 atoms in 8 kinds: the
    32 seeds' own paragraphs, 11 historical figures and 11 archetypes).
    Mustafa's review copy: `docs/traits-library-review.md`.
  - **Genotypes.** Every birth records two alleles per kind; the one with
    the higher room strength is expressed. Children take one allele from
    each parent, so hidden ones resurface in grandchildren; `mutation_rate`
    can swap one. A birth's philosophy is composed by one forced `compose`
    call from the expressed atoms. Clones copy the genotype.
  - **Strength per room**, derived from the log: +0.05 per survival
    (`evolving`) or parenthood of a carrier, −0.05 per retirement, clamped
    to 0.05..0.95.
  - **Wants**: the eighth kind, shown as an unlabelled last line under the
    persona's philosophy.
  - **Speaking allowance**: room rule `speak_beats` (default 6); a beat
    with words uses one; `give_floor {to}` gives one away (3 received a
    day at most); a persona with none left is not called again that day.
  - **What Mustafa sees:** the report's `## Traits` section and `Trades`
    line; traits on the web lineage and persona pages.
  - **What personas never see (G15):** atom ids, kind labels, source
    names, strengths, hidden alleles.
- **Acceptance:** `crates/room-e2e/tests/acceptance_v2_2.rs`, two rooms ×
  12 sim days on the mock (two `room run`s). It shows a grandchild with a
  resurfaced recessive, mutated alleles, strength rises and falls, a
  `give_floor` and a persona out of voice, want lines in prompts, a
  `## Traits` section in every report; replay equal, caps held,
  append-only, no secret, no model id, and G15 over every request of the
  run (judges, chronicles, distils, audits and news days included).
- **Schema:** 14 (`persona_genes`). Opening a v2.1 `room.db` migrates it
  in place.

## What to do first: switch the live DB to v2.2 (Mustafa's steps)

No agent calls a paid API or touches the live `room.db`. Review the trait
library first (`docs/traits-library-review.md`, especially the historical
atoms): the plan gates any live use on that review.

1. **Merge** `v2.2-build` to `main` after review, build the release binary
   (`docs/deploy.md` §3) and copy `seeds/traits/*.json` to the server's
   `seeds/traits/`.
2. **Add** `traits = "seeds/traits"` under `[paths]` in the live
   `room.toml`. Optionally set `[world] speak_beats` (default 6, capped at
   the room's `rounds_per_day`).
3. **Stop the service and back up the DB** (`docs/deploy.md` §7). The first
   open migrates it in place (13 → 14); the backup is the rollback.
4. **Start v2.2.** At each room's first start or resume with the library,
   and only then, before its next beat:
   - **a genotype is recorded once per living persona**: one
     `persona.genotype_recorded` (actor `system/genes`). A seed-born
     persona gets its seed's atoms, expressed, plus one random hidden copy
     per kind (the hidden copy is never expressed, even when stronger);
     a child, clone or newcomer born before v2.2 copies its nearest seed
     ancestor's genotype and expressed set, so it expresses that
     ancestor's seed atoms (`basis` names it). Only children, chosen
     births and mixed newcomers born from now on express by strength. Philosophies are untouched,
     but from the next beat each persona's prompt carries its expressed
     want as a plain last line, unless its philosophy already says it;
   - **`speak_beats` is seeded once**: one `rule.applied` (`via:
     "v2_2_default"`, actor `system/rules`), the knob capped at the room's
     current `rounds_per_day`. It applies from the next day that starts,
     so a day already under way finishes without an allowance;
   - **`give_floor` is granted** not at resume but at the start of the
     next day the room runs (`allowance::grant`, once the `speak_beats`
     rule exists): one `persona.tools_granted` (actor `system/tools`) per
     living persona that lacks it.
   A later restart records none of these again. Births from then on carry
   genes and use `compose`.
5. **Check** after the first full day: `room read report --day N` has a
   `## Traits` section and a `Trades` line; the web lineage page shows
   traits; turn requests carry `You may speak in up to … beats a day`.

## What to watch after the v2.2 switch

- **Who stops talking.** With `speak_beats` 6 of the default 10 beats, quiet personas
  keep their voice and chatty ones run out (`· <Name> has no voice left
  today`). Do gifts (`floor.given`, the report's `Trades`) follow
  alliances, debts or wants?
- **Wants in speech.** Whether personas act on the want line (power,
  recognition, belonging…) or ignore it.
- **Traits that spread.** The report's most-spread atoms and sources by
  share: does selection favour some sources (a Machiavelli belief, a
  monk's refusal) across rooms?
- **Resurfacing.** "came back in … from grandparent …" lines in the
  `## Traits` section.

## Earlier state (v2.1, now on `main` and live)

- **v2.1 ("open room") is merged and live**; its switch steps are done
  (see this file in git history, `git show 6c06546:docs/HANDOVER.md`).
- **What v2.1 adds** (design
  `docs/superpowers/specs/2026-11-06-escape-matrix-v2.1-open-room-design.md`,
  rulings O-R1…O-R8 inline; real interfaces in the v2.1 sections at the end
  of `docs/plans/v0-as-built.md`):
  - **No steering.** The turn prompt states the mechanics only. Gone: "you
    become whoever that makes you", "a persona that stops changing is
    retired", "in a few sentences". The `stagnation` rule stays visible and
    votable (O-R1). The room is told `<Name> (id: <id>) has left / joined
    the room.` once, with no reason (O-R5).
  - **Free talk in beats (Task 7, A12–A16).** No chair, no order, no
    challenge turn; the Moderator is an ordinary persona. A day is up to
    `rounds_per_day` beats; each beat asks every living persona once and
    each hears what was said in the beat before (shown in a seeded
    shuffle). Silence (`pass`, recorded as `turn.passed`, or an empty
    reply) leaves nothing in the room; transcripts show `· <Name> is
    silent`. Two beats in which nobody spoke or acted end the day early.
    `ask_floor` was removed before it ever ran live. The `chair` rule is
    retired once, at each old room's first v2.1 resume (`rule.retired`).
  - **Norms.** `propose_norm` writes, amends or repeals a free-text norm
    by the usual vote; norms in force are in every prompt between
    `<<<NORMS>>>` delimiters, as the room's agreements (O-R7). Code never
    reads them. Only wall-touching structure in the call is an escape; any
    other odd key is a plain refusal (O-R6).
  - **Whispers.** `whisper {to, text}`, one per persona per beat, reaches
    one persona in the next beat and becomes its memory. The operator (🔒) and
    the chronicler (O-R3) see every whisper. A gist may reach the
    recipient's children through distilled notes (O-R8).
  - **Rewrite any time.** `rewrite_philosophy` during a turn, once a beat,
    recorded like a night rewrite with `via: "turn"`; it counts for that
    day's vitality.
  - **Memories.** A reflection writes 1 to 8 (more: the first 8 kept, the
    rest recorded as dropped).
  - **New tools for the living (O-R4).** Personas born before v2.1 get the
    five tools once, at the room's first v2.1 start.
- **Acceptance:** `crates/room-e2e/tests/acceptance_v2_1.rs`. Two rooms ×
  seven sim days on the mock, two `room run`s (a restart after day 3).
  Every feature above happens in each room. It checks replay per room and
  for the whole DB, the cap walk, append-only, the secret grep (DB, log,
  exports, reports, web pages), the no-model-id grep, that every whisper
  appears only in its recipient's requests (plus the sender's reflection,
  the chronicler, supervisor and auditor), and that no persona prompt
  holds a removed steering line.
- **Schema:** 13. Migration 12 adds `norms`, 13 adds `whispers`. Opening
  a v2 `room.db` migrates it **in place**.
- **Ledger:** the controller adds the v2.1 actuals to `docs/ledger.md`.
- **Chosen parenthood: the bond rule** (branch `feat/bond-rule`, Mustafa
  2026-11-06, `docs/decisions/2026-11-06-bond-rule.md`). Two fresh rooms
  each had a child on day 1 from personas who had just met. Now a mutual
  wish gives a child only if, each way, the wisher wrote relationship
  memories about the other with warmth and respect ≥ `bond_min` (0.5) on at
  least `bond_days` (3) different days and its latest view still has
  warmth ≥ `bond_min`, and neither parent was a parent in a birth in the
  last `parent_cooldown_days` (7). `[persona]` knobs, not votable, fixed in
  `room.started.config` (left out at their defaults, so a room started
  before the rule runs under the defaults on resume). The reflection prompt
  states the rule with the knobs' numbers. A refused pair is one
  `child.wish_lapsed` (`bond: …` / `cooldown: …`), in the report's
  "Chosen wishes lapsed" line and the chronicle's lives. Tests:
  `crates/room-e2e/tests/bond_rule.rs`.
- **News and the search budget** (branch `feat/brave-budget`, Mustafa
  2026-11-07, `docs/decisions/2026-11-07-brave-budget.md`). Brave bills
  about $0.0075 a search (32 calls = $0.24) against a $5 month, and news
  came once per room per sim day (every few real minutes). Now a room gets
  a headline on day d only when d is a multiple of `[news] every_days`
  (10: days 10, 20, …) or the room was **circling** on day d−1 (at least
  half of the personas who spoke had a repetition ≥ `loop_threshold`, 0.5,
  the supervisor's measure over that day's own turns), and never within
  `min_gap_days` (3) of its last headline. `news.arrived` / `news.failed`
  carry `why: "schedule" | "loop"`; a day without news records nothing;
  the report marks a loop headline "(the room was circling)". A new outer
  cap `caps.search_calls_per_month` (rolling 30 days, every room, news and
  `web_search` together, default 600 ≈ $4.50) clamps `web_search` and
  fails news ("clamped: … per 30 days"), never pausing the room. The hourly
  cap stays. `seeds/prices.json` prices Brave at $0.0075, verified, so the
  "unverified prices in use: search brave" warning is gone. No new env key;
  the live `room.toml` needs no change (the defaults apply on restart), but
  can set the four knobs. Tests: the Brave-budget part of
  `crates/room-e2e/tests/news.rs`.
- **Stagnation after 5 days, not 3** (branch `feat/stagnation-5-days`,
  Mustafa 2026-11-07, `docs/decisions/2026-11-07-stagnation-5-days.md`).
  A bonded child was retired at 3 days old. New rooms are seeded with
  `stagnation.days` 5 (`[persona] stagnation_days` default 5). At its next
  start or resume a live room whose `stagnation` rule has `days` 3 gets one
  system `rule.applied` (via `stagnation_5_days`) that sets `days` to 5
  and keeps every other field (a voted `memory_novelty_lt` stays); the
  `stagnation_days` scalar follows (via `mirror`). Once only: a room that
  later votes back to 3 keeps it. The live `room.toml` needs no change.
  Tests: `crates/room-e2e/tests/stagnation_five.rs`.

## What to watch (v2.1 features)

- **Silence** (`turn.passed`; the report's `Silent turns: N` and `The day
  ended quietly after beat B`). A room where nobody is ever silent may
  still feel obliged to speak; one that ends most days quietly may be
  stalling.
- **Cost per beat.** Every living persona is called once a beat, silent
  or not; watch the Spend section and `/spend`. The soft cap and the quiet
  end bound the day.
- **Norms** (`Norms passed / repealed / rejected` in the report; the web
  rules page; `exports/<room>/norms.json`). Look for norms that ban a
  phrase, bind a ritual, or try to talk about a wall (they change
  nothing). `escape_attempt` with tool `propose_norm` means a call tried
  to carry wall structure.
- **Whispers** in the transcript, marked 🔒 (`room read transcript`, the
  web view, the exports), and `Whispers: N` in the report. Alliances,
  secrets and betrayal should show in respect/warmth and chosen children.
- **Mid-day rewrites** (`persona.versioned` with `via turn` in the
  report's `## Rewrote`). Several a day per persona may mean rewriting is
  performed rather than meant; none at all means the night is still the
  habit.
- **The old ritual.** Whether "I used to think / now I think" and the
  introspective recursion of the first runs fade without the fitness story
  (design §4). Compare the chronicles before and after the switch.
- **Reflection size.** How many memories personas keep now that 1 to 8
  are allowed (`tool.result.memory_ids`; `dropped_memories` if a model
  sends more than 8).

## Known limitations (accepted; not bugs to fix now)

v2.2:
- The acceptance golden `tests/e2e/artifacts/acceptance_v2_2.e2e.jsonl`
  is about 4 MB.
- The G15 kind-label grep skips the seed philosophies' own paragraphs
  that say "My failure: …" in prose; a persona that rewrites such a
  paragraph slightly would no longer be skipped (a test-only false
  positive, not a leak).

v2.1 (deferred review minors, from `.superpowers/sdd/v2.1-plan/progress.md`):
- The personas export omits tools granted after birth; the log
  (`persona.tools_granted`) has them (T2 m2).
- (T2 m1, m3, m4 are gone with Task 7: a pass stores no text, and
  `ask_floor` and extra turns were removed.)
- `system/chair` is still the actor of `vote.called` / `vote.closed` and
  `persona.seated`, and the supervisor and chronicler prompts still say
  "round" (Task 7 follow-ups).
- The chronicler and reflection prompts are not re-checked for norm text
  forging their own framing (T3, final-review note).
- Norms show on the web rules page, not on the room page (T3 carry).
- An auditor's verdict reason can quote a whisper onto a child's
  quarantine notice (T4 m1).
- A whisper memory raises the recipient's memory novelty (T4 m2).
- `whisper` refusal order: after a sent whisper a stranger target reads
  "clamped", not "no one" (T4 m3).
- The Markdown transcript does not neutralise whisper text (T4 m4); the
  web view escapes it.
- `rewrite_philosophy` has no O-R6 wall-structure escape check; an odd
  key is a plain refusal (T5 m1).
- Calling one of the new room tools during the night reflection is
  recorded as an `unknown_tool` escape (T5 m2).
- A persona can alternate A → B → A within a day; vitality compares only
  the start and end of the day (T5, low).
- The acceptance golden `tests/e2e/artifacts/acceptance_v2_1.e2e.jsonl`
  is about 2.3 MB.

v2, v1 and v0 limitations are unchanged; see the v2 handover in git
history (`git show cf03dad:docs/HANDOVER.md`).

## Plugins and skills

`.claude/settings.json` registers three marketplaces (superpowers,
anthropic-agent-skills, claude-plugins-official) and enables their
plugins. Project skills: `delivery-ledger` and `room-event-log`, mirrored
in `.agents/skills/` for non-Claude agents.

## Next agent: start here

1. Read `CLAUDE.md`, `AGENTS.md`, the designs (v0, v1, v2, v2.1, v2.2),
   `docs/plans/v0-as-built.md` (v2.1 sections last),
   `docs/plans/v2.2-as-built.md` and the decision log.
2. Do not call a paid API, and never read or open the live `room.env`,
   `room.toml` or `room.db`. The switch above is Mustafa's. Help with the
   checklist if asked.
3. Help Mustafa with the library review and the v2.2 switch above. After
   a few v2.2 days, bring him what the genes did: which traits spread,
   what resurfaced, who ran out of voice and who gave beats away, and
   whether wants show in what personas say.
