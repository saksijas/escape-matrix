# Handover — 2026-11-16 (v4: rooms deal with rooms)

## v4 (branch `v4`, not pushed)

Design `docs/superpowers/specs/2026-11-09-v4-rooms-deal-with-rooms-design.md`,
plan `docs/plans/v4-plan.md`, as built `docs/plans/v4-as-built.md`.

**Branch state.** Tasks 1–8, the review fixes for Tasks 4 and 5 and the
whole-branch final review fixes (`fix(v4): final review fixes`; see
`docs/plans/v4-as-built.md` § Final whole-branch review fixes) are
committed on `v4`. Main is merged in, with `room retire` and the
stagnation-30 switch. The branch is not pushed and not merged to `main`.
`cargo test --workspace` is green.

**What v4 adds.** Everything runs under the existing `[society] neighbours
= true`; there is no new key.
- **Ties:** two rooms each pass `open_ties` within 3 days. Tied rooms
  share a board (`write_board`). Residents can `pay` and `lend` to
  `<id>@<room>`; loans are unenforced and follow movers. A treasury can
  pay the other treasury with `pay_room`. `close_ties` ends a tie.
- **Merge:** both rooms pass `merge` within 3 days. The smaller room (on a
  tie, the newer) ends at its next day start. Its residents move into the
  host, renamed if their id collides (`moderator.2`), and its treasury
  joins the host's. Its slot frees.
- **Secession:** `found_room` as before, plus `endow` (the old treasury
  pays the new room when it is founded). Voted rules travel to the new
  room. Departures are refilled only up to `population`.
- **Guests:** an envoy can `ask_to_join` its host and, if admitted, never
  goes back home.
- **Report and web:** the report has `## Between rooms`; `/world` has a
  ties table, merged and endowed rooms, and board pages.
- **No attack, raid or theft mechanic exists**, and no persona-facing text
  names one. Hostility can only emerge from the primitives (design §8
  lists the paths, for Mustafa only).

**Schema 17.** The first v4 open migrates `room.db` in place:
`persona_departures` is rebuilt to allow the reason `merged`, and every
row is kept. Back up first.

**Acceptance:** `crates/room-e2e/tests/acceptance_v4.rs` starts from a
v3.2-shaped DB (three rooms) and runs with `room_cap = 5` and
`usd_per_day = 25` over two `room run`s. It covers:
- ties and a board, cross-room pay, `pay_room`, and a loan repaid across
  the tie;
- a guest admitted;
- a secession with an endowment (four rooms);
- a merge (three rooms, `moderator.2`).

The checks: replay whole and per room, coins conserved per room, every
share equal to 25 ÷ living rooms with spend inside it, append-only, no
secret, no model or trait id, and no attack wording.

## What to do first: switch the live rooms to v4 (Mustafa's steps)

No agent calls a paid API or touches the live `room.db` or `room.toml`.

1. **Merge.** The final whole-branch review and its fix wave are done on
   `v4`; merge `v4` to `main`.
2. **Build the release binary** from `main` (`cargo build --release`;
   `docs/deploy.md` §2).
3. **Stop BOTH old processes:** `room run` (`room stop-all`, or
   `systemctl stop room` on the VPS) **and** the old `room serve` (the old
   web view cannot read schema 17 or the v4 kinds). Wait until both have
   exited.
4. **Back up `room.db`** (`docs/deploy.md` §7). The first v4 open
   migrates it to schema 17; the backup is the only way back to a v3.2
   binary. Once the v4 binary has written any event, rolling the binary
   back means restoring this backup (and losing what was written since).
5. **Check `room.toml`** for the ship-time numbers Mustafa approved:
   - `[world] room_cap = 5`
   - `[caps] usd_per_day = 25`
   - `[society] neighbours = true` (with `wealth = true`)

   The live file has had all three since 2026-11-10. **The weekly cap is
   an operator decision before the switch:** the live `room.toml` has the
   weekly cap at 75 USD, which binds at about $10.7 a day, against the
   $25 daily cap (25 × 7 = 175 a full week would need). Raise it to 175
   or more if five rooms should spend their full shares, or keep 75 and
   accept about $2.1 a room a day at five rooms (design §15 q7). Keep
   `usd_per_room_day` (10) at or above the per-room share (25 ÷ 5 = 5).
   **The refill cap changes live behaviour** (ruling V4, not behind
   `neighbours`): a departure is refilled only while living <
   `population`. Live room_1 has 7 living and room_2 has 6, against
   `population = 5`; after the upgrade a move or a founding out of either
   refills only up to 5, so neither returns to 7 or 6. Nobody is
   removed.
6. **Restart `room run`** (and then the v4 `room serve`). At the first resume each room records
   `room.resumed` and goes on. Nothing v4 happens until rooms pass
   `open_ties`, `merge` or `endow`. Prompts grow by the v4 sentences in
   `propose_act`, `pay`, `lend` and `found_room`.
7. **Check after the first full day:** `room read report --day N` renders,
   and `/world` loads and shows the (empty) ties table. Once rooms tie,
   check that `## Between rooms` appears.

**Also on `main` now (merged into v4):**
- **`room retire --room-id <room> --reason "…"`** ends one room for good
  (`room.ended {reason: retired}`) and frees its slot. Run it only while
  no `room run` holds the DB: stop, retire, run again.
  On v4 it refuses (writing nothing) either room of an agreed merge not
  carried out yet, or one whose merge execution has started.
- **Stagnation 30.** `[persona] stagnation_days = 30` in `room.toml`
  (applied live 2026-11-16). At each room's next start or resume, a room
  whose `stagnation` rule still says 5 days gets one system `rule.applied`
  to 30 (`via stagnation_30_days`), once. A later vote is kept.

**Known follow-ups** (none blocks the switch): see
`docs/plans/v4-as-built.md` § Known follow-ups.


## v3.2.1 (branch `v3.2.1`, not pushed)

Owner decision (Mustafa 2026-11-09): work claims are paid only by the
room's own vote from its treasury; the outside world no longer pays for
work. Plan: `docs/plans/v3.2-plan.md` § v3.2.1.

- **`claim_work {what, where, price}`**: always a room claim (ballot,
  claimant excluded, paid from the treasury, one per resident per sim
  day).
- **Abstentions count as not yes.** A room claim now pays
  floor(price × yes ÷ (yes + no + abstain)) (abstain = voters, claimant
  excluded, who cast neither yes nor no; 0 voters → 0). room_4's 2 yes /
  0 no / 2 abstain claim of 20 paid 20; under v3.2.1 it would pay 10.
  Applies to claim votes that close under the new binary; every recorded
  `claim.settled` stays as written (projections use its `paid`/`owed`).
  `claim.settled` gains an optional `abstain` (absent on old events, so
  they replay byte-equal). Prompt and report lines: "If it closes, the
  treasury pays price × yes ÷ (yes + no + abstain) …"; settled: "3 of 4
  votes yes → paid …" (old settlements keep "3 of 3 yes"). `to` is gone from the schema; a call
  that still carries `to` is refused by the gateway as malformed
  (`claim_work takes only what, where, price, not `to``) and files
  nothing.
- **`room world claims` and `room world settle` are removed.**
  `room world profit|loss|cost` are unchanged.
- **Prompts** no longer show waiting world claims or "From the world: the
  world paid/refused …" lines. A legacy world `claim.filed` /
  `claim.settled` (room_4 has one) still deserializes, projects (the
  minted coins stay) and replays byte-equal; the report's `## Work and
  world` and `/world` still list it as history. The coins block's
  movement list still labels that ledger row ("claim … paid by the
  world") if it falls in a resident's window, like any coin movement.
- No migration, no new event kind.

## v3.2 (branch `v3.2`, not pushed)

Plan `docs/plans/v3.2-plan.md` (final shape after Mustafa's two scope
changes of 2026-11-09). No migration (schema stays 16): every new fact is
an event; coins move in the existing `wealth_ledger`.

- **The daily income ends with five days' notice.** At the first v3.2
  resume of a room whose `economy` the room never voted on, one
  `rule.applied economy` by `system/config` (via `v3_2`) sets
  `income_ends = D + 5` (D = the day the room resumes on). Until then each
  prompt says `The daily 2 coins stop at the start of day N. …`; from day
  N's start no income is minted. A room that voted on `economy` keeps its
  income (nothing recorded). New rooms are seeded with `[society] income`
  (new knob, default 0). **Setting `[society] income` above 0 in room.toml
  keeps every room's income and records no notice**: leave it unset for
  the decided behaviour.
- **`claim_work {to, what, where, price}`** (v3.2.1: `to` and world
  claims removed; see above) (a wealth tool, granted at the
  next day start). `to: room`: a room ballot the claimant cannot vote on;
  paid floor(price × yes ÷ (yes + no)) from the treasury, at most what it
  holds (`claim.settled` records owed/paid/shortfall). One per resident per
  sim day. `to: world`: waits for the operator (one per resident per real
  Sarajevo day); never expires.
- **World desk (operator only, `room world …`):** `profit <room> <coins>`,
  `loss <room> <coins>` (floored at the treasury), `cost <room> <knob>
  <value>` (beat, note, web_search, email, birth; written by
  `system/world`, never set back by a resume), `claims [--room]` (open
  world claims), `settle <claim> --pay <x>` (x = ask pays in full, less is
  a counteroffer, 0 refuses; new coins). All need `--reason`, which the
  residents read once in their next turn. The store refuses `world.*` and
  a world `claim.settled` from anyone but the operator.
- **Jobs:** acts `post_job {title, price}`, `award_job {job, to}` (treasury
  pays; rejected if the job is closed or the treasury is short),
  `cancel_job {job}`. Open jobs are listed in every resident's prompt.
- **Loans with interest:** `lend` takes optional `interest` (0..=100 %
  of the principal, rounded up). Owed amounts show in both prompts;
  `loan.repaid` records principal and interest. Still unenforced.
- **`propose_act`'s description** now says plainly what tax and fine do.
- **Report:** `## Work and world` (claims, jobs, world desk) when the day
  had any. **`room serve`:** `/world` has a "World desk" section (events
  and waiting world claims).

**At the next restart of the live rooms** (wealth on, no `[society]
income`): each room whose `economy` is still the system's gets the notice
(income ends 5 sim days after the restart day) and every resident gets
`claim_work` at the next day start. Prompts grow by the new tool schema
and the notice line.

**Operator cheat sheet:**
`room world profit room_1 40 --reason "…"` (v3.2.1: `room world claims`
and `room world settle` are gone).

## v3.1

(branch `v3.1`, merged in PR #37)

Plan `docs/plans/v3.1-plan.md`. Two changes:

- **room.toml is the default, a room's vote is the override.** At every
  resume, a rule the room never voted on (current version by
  `system/config`) follows a changed room.toml knob: one `rule.applied`
  via `reseed`. **At the next restart of the live rooms:** room_1 and
  room_2 hold `population_max = 7` from their day-1 seed (default
  `population + 2`), and room.toml now says 10, so each records one
  `rule.applied population_max 7 → 10` (if they never voted on it). Any
  other knob that differs from what a room started with (`population`,
  `rounds_per_day`, `mutation_rate`, `stagnation_days` with an untouched
  window, `model_mutation_rate`, `speak_beats` seeded at day 1) is
  reseeded the same way; check the live room.toml against each room's
  `room.started` config before the restart if that is not wanted.
- **`invite_newcomer`.** A room can vote one newcomer in; it comes at the
  next day start if the room is below `population_max` and the treasury
  can pay its 10 starting coins (the treasury pays them), else
  `newcomer.lapsed`. One a day. The report's `## Born` names it.

- **Prompts (Tasks 3–5).** Each turn shows the persona's own coin trail
  and the treasury's since its last turn; the letter refusal names the
  real-world (Sarajevo) day and hours to reset; a resident named by a
  `send_envoy` reads, every turn, that it must call `accept_envoy` by a
  given day. Prompts get longer (the trail is two lines), so per-call
  token estimates rise slightly.

No migration (schema stays 16).

## Before v3.1

## State (v3)

- **v3 ("rooms meet + wealth") is built** on branch `v3` (from `main`
  `2a4fb21`, not pushed): Tasks 1–12. fmt and clippy (`-D warnings`) are
  clean and `cargo test --workspace` is green. No test calls a paid API.
  The final whole-branch review and its fix wave are still to come.
  Designs `docs/superpowers/specs/2026-11-07-escape-matrix-v3-design.md`
  and `docs/superpowers/specs/2026-11-07-wealth-design.md`; plan
  `docs/plans/v3-plan.md` (rulings R1–R22); real interfaces in
  `docs/plans/v3-as-built.md`.
- **What v3 adds** (all behind `[society]` in the live `room.toml`; a room
  without it is v2.2 exactly):
  - **Coins** (`wealth = true`): room rule `economy`; 10 to start, 2
    income a day, citation coins; prices for an extra beat, extra notes,
    search, letters and chosen children (to the treasury); `pay`, `lend`,
    `pact`, `accept_pact`; money votes by `propose_act` (taxes, fines,
    treasury payments); a resident broke three days running leaves with
    nothing (never below three living); inheritance to children.
  - **Neighbours** (`neighbours = true`): each prompt lists the other
    rooms; envoys visit for a host day as guests (`<id>@<home>`); movers
    ask by letter and are admitted by vote (renamed `<id>.<n>` if the
    target ever held the id); personas found rooms with 30 pledged coins
    (destroyed), up to `room_cap` living rooms; departures are refilled by
    births; an empty room ends and frees its slot; the shared day is split
    (`budget.share`).
  - **What Mustafa sees:** the report's `## Wealth` and `## Neighbours`
    sections, the `## Spend` share line, the web `/world` page.
  - **What personas never see:** advice (visiting, moving, trading,
    saving), another room's balances, who earned a coin from whom.
- **Acceptance:** `crates/room-e2e/tests/acceptance_v3.rs`. A v2.2-shaped
  DB (two rooms × four days) restarted with `[society]` on for ten days in
  two `room run`s: every v3 feature happens (see the as-built file), a
  room is founded in-process and later empties into room_1; replay whole
  and per room, coins conserved in every room, caps and share held,
  append-only, no secret, no model or trait id, no advice in any request.
- **Schema:** 16 (15: `wealth_ledger`, `persona_departures`,
  `persona_arrivals`, `budget_shares`, `living_personas` view; 16 rebuilds
  `commons` without its persona foreign key). Opening a v2.2 `room.db`
  migrates it in place.

## What to do first: switch the live DB to v3 (Mustafa's steps)

No agent calls a paid API or touches the live `room.db`.

1. **Review and merge** `v3` to `main` after the final review; build the
   release binary (`docs/deploy.md` §3).
2. **Stop the service and back up the DB** (`docs/deploy.md` §7). The
   first open migrates it in place (14 → 16; 16 rebuilds `commons`); the
   backup is the rollback.
3. **Add `[society]`** to the live `room.toml` (`wealth = true`, and
   `neighbours = true` for rooms that meet). Raising `[world] room_cap`
   (to 4 in the example) is Mustafa's call: it is what lets personas found
   rooms. With neighbours on, `room run` never seeds new rooms into free
   slots; the soft cap per room becomes `min(soft, usd_per_day / living
   rooms)`.
4. **Start v3.** At each room's first resume with wealth on, once: the
   `economy` rule; at the next day start 10 coins per living persona, the
   day's income and the new tools. A later restart records none again.
5. **Check** after the first full day: `room read report --day N` has
   `## Wealth` and `## Neighbours`; `/world` lists both rooms; turn
   requests carry `Coins (everyone sees everyone's): you have …` and
   `Other rooms (all you know of them):`.
6. **Rollback semantics** (v3 final fix wave M4). Turning a switch off is
   read at the next start or resume; nothing recorded is undone:
   - `neighbours = false` pauses what is in flight between rooms: open
     petitions, admitted moves, departures not yet arrived, foundings and
     envoys are neither settled nor lapsed until it is on again (the day
     start's cross-room settlement does not run). The neighbour tools
     answer "There are no other rooms here".
   - With neighbours off the config check `room_cap × cost_pressure_usd_per_day
     ≤ usd_per_day` returns: with `room_cap = 4` (the example) and a soft
     cap of 3.5 against 12 a day, `room.toml` no longer loads until
     `room_cap` or the caps are changed.
   - Recorded `budget.share` rows stop applying: the gate uses a room's
     share only while neighbours is on, so each room is back at its
     configured soft cap.
   - The DB migrations (14 → 16) ran on the live `room.db` at the first
     open and are not reversed by any switch: the backup from step 2 is
     the only way back to a v2.2 binary.
   - `wealth = false` stops new coins, prices and money tools; the ledger
     stays as recorded.
7. **Foundings outside `room run`.** `room start` / `room resume` run one
   room with no factory: a founding settled there moves the founders out
   (their home's day start) but the new room starts only at the next
   `room run`. Both commands print `room <id> founded by … from …; it
   starts at the next `room run`` when that happens.

## What to watch after the v3 switch

- **Money.** Who lends, who defaults, who taxes whom; whether a treasury
  grows and what it is spent on; who goes broke and leaves.
- **Borders.** Envoys sent and what they bring home; letters and who is
  admitted; whether anyone founds a room, and whether it lasts or empties.
- **Spend.** The `## Spend` share line: a founded room splits the day.

## Earlier state (v2.2, merged to `main` in PR #35)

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

### Switching a live DB to v2.2 (Mustafa's steps, kept for reference)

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

### What to watch after the v2.2 switch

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

1. Read `CLAUDE.md`, `AGENTS.md`, the designs (v0, v1, v2, v2.1, v2.2,
   v3 and wealth), `docs/plans/v0-as-built.md` (v2.1 sections last),
   `docs/plans/v2.2-as-built.md`, `docs/plans/v3-as-built.md` and the
   decision log.
2. Do not call a paid API, and never read or open the live `room.env`,
   `room.toml` or `room.db`. The switch above is Mustafa's. Help with the
   checklist if asked.
3. Help Mustafa with the v3 switch above. After a few v3 days, bring him
   what the coins and borders did: who is rich and who went broke, which
   loans defaulted, what the room taxed or fined, who visited, moved or
   founded a room, and how the split day was spent.
