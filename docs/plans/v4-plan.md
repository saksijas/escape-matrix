# escape-matrix v4 Plan: rooms deal with rooms

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task.

**Goal:** rooms connect (ties: a shared board, cross-room pay and loans,
treasury-to-treasury payments), merge, and secede into a free slot with a
voted endowment; a guest can ask its host to take it in. No attack or theft
mechanic is built: those stay possible outcomes of the primitives.

**Design:** `docs/superpowers/specs/2026-11-09-v4-rooms-deal-with-rooms-design.md`
(read it first; section numbers below are its §). Prior art:
`docs/plans/v3-plan.md` (rulings R1–R22, the cross-room rule),
`docs/plans/v3-as-built.md`, `docs/plans/v3.1-plan.md`,
`docs/plans/v3.2-plan.md`, `.claude/skills/room-event-log/SKILL.md`.

**Branch:** `v4` from `main` (`cf56916` or later). No migration (schema
stays 16).

## Global Constraints

- All v3 constraints hold: append-only, replay byte-equal (whole DB and
  each room alone), the budget gate, no secrets, no model id in any prompt,
  **no `HashMap`/`HashSet`**, no paid calls in tests, no trait id in
  prompts.
- **No randomness is added.** No new draw, no `Rng` use in v4 code.
- **No attack wording.** No persona-facing text (tool descriptions,
  results, refusals, prompt lines) names attack, raid, theft, steal,
  infiltrate, fraud, betray, or suggests a strategy. Test:
  `no_attack_or_advice_words` over every request in each v4 E2E.
- **Everything is behind `[society] neighbours = true`.** With it off,
  every v4 tool and act answers "There are no other rooms here" and no v4
  event is written; every pre-v4 golden stays byte-identical.
- **Cross-room rule (v3 R22) plus one:** a two-sided fact (`ties.opened`,
  `ties.closed`, `merge.agreed`, every coin half pair) is one `append_all`
  transaction writing a half in each log; the other room's half carries
  that room's `last_started_day` (`envoys::home_event`). Persona moves stay
  two-phase by `move_id`.
- **Fixed numbers:** `TIE_WINDOW_DAYS = 3`, `MERGE_WINDOW_DAYS = 3`,
  `BOARD_TEXT_MAX = 500`, `BOARD_POSTS_SHOWN = 8`, `MERGE_MAX_LIVING = 32`.
- Fence shared-file edits with `// v4 Task <n>`.
- `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test --workspace` pass before every commit. Goldens change only
  where a task names it.

## Rulings

- **V1 — merges need a tie** (design §1, open question 1).
- **V2 — host choice:** more living at `merge.agreed`; tie → earlier
  `room.started` seq.
- **V3 — loans follow parties** via the `persona.departed`/`arrived`
  chain (design §3); `due_day` in the lender's days.
- **V4 — refill capped:** `moves::refill` births only while living <
  `population` rule (design §5, open question 5).
- **V5 — secession rules:** voted rules travel, config rules seed from
  room.toml, norms not copied (design §5).
  *V5 notes (review fix):* a rule the origin retired by vote is seeded
  again in the new room; a voted rule the new room would not seed (a pool
  or gene rule it has no pool or library for) is not copied. Also: the
  mirror of the stagnation window travels only if what it mirrors was
  voted (or world), and the two window rules travel together; a world
  price under the `v3_2` stipend end travels; `income_ends` is rebased to
  the new room's days (origin day at `room.founded` → day 1); an
  inherited rule travels on from a founded room.
- **V6 — founding cost stays 30**, destroyed.
- **V7 — guests may `ask_to_join` their host only.**

Mustafa may overturn any ruling before the task that uses it starts.

## Review Focus

1. **Two-log transactions.** A crash can never leave one half of
   `ties.opened`, `merge.agreed` or a coin pair. Test:
   `two_halves_are_one_transaction` (Task 1 helper, used in 2, 3, 4).
2. **Merge in flight.** Every row of the design's §4 in-flight table, plus
   a stop between `room.merged` and `room.ended`, and between the absorbed
   side's departures and the host's arrivals. Test: `merge_survives_restart`.
3. **Shared seed ids.** Merging two live-shaped rooms renames every
   colliding id once, and loans and the coin trail follow the rename.
4. **Coins conserved** per room, counting `{"room": …}` halves.
5. **No attack wording, no advice** in any request.

---

## Task 1: kinds, accounts, merged rooms free their slot (est. 45 min)

**What.**
- `room_core::kinds`: the new kinds of design §9 with payload structs;
  `Account::Room(RoomId)` (`{"room": id}`); `StopReason::Merged`,
  `DepartReason::Merged`; `Act::{OpenTies, CloseTies, PayRoom, Merge,
  Endow}`; optional `transfer_id`/`side` on `loan.made` and `loan.repaid`
  (absent on old events). Id prefixes `tie_`, `offer_`, `merge_`, `post_`.
- `room_store`: `wealth_ledger` projects `{"room": …}` halves to the
  room's own treasury row; `slot_rooms` frees `merged` as well as
  `empty`; `persona_departures` accepts `merged`.
- `tests/common`: `coins_conserved` counts room halves; helper
  `two_halves_are_one_transaction(store, kind, key)`.
- Every new kind in `all-kinds.jsonl` and the samples; `room serve`
  renders a DB holding all of them.

**Tests:** `crates/room-store/tests/v4_projections.rs` (each kind replayed
whole and per room; a `{"room": …}` half moves only its own treasury; a
`merged` room frees its slot).

## Task 2: ties (est. 60 min)

**What.** `room_engine::ties` (new):
- acts `open_ties {room}` and `close_ties {room}` (`check`: neighbours on,
  another living room, not this room; open: no tie already; close: a tie
  exists).
- `apply(open_ties)`: if the other room has a live offer to this room,
  `ties.opened` both logs in one transaction; else `ties.offered`.
- `settle` (in `moves::settle`, after envoys): lapse own offers at
  `day ≥ offered_day + TIE_WINDOW_DAYS` or when the other room ended.
- `tied(store, a, b) -> Option<TieId>`, `ties_of(store, room)`.
- Neighbours block: `Tied with this room since its day N.` and incoming
  offer lines (design §6).
- `propose_act` description gains the open_ties/close_ties sentences
  (design §12, verbatim).

**Tests** (`ties.rs`): offer lapses; offer + counter → tied, both logs
one transaction; offers in the same beat open once; close; reopen; offer
to a room that ends lapses; neighbours off → refused, nothing written.

## Task 3: the board, coins and loans across ties (est. 75 min)

**What.**
- Tool `write_board {room, text}` (neighbour tool; not a guest tool):
  tied room, text 1..=500 one line, neutralised (`prompt::clean`), one
  post per persona per beat → `board.posted`. Prompt: per tie, posts since
  the persona's previous completed turn, at most 8, `and N more`.
- `pay` and `lend` accept `to = "<id>@<room>"` for a resident of a tied
  room: two halves, one transaction (`wealth.paid`; `loan.made` with
  `transfer_id`/`side`). Results name the other room; the cross-room
  `lend` result names the lender's day.
- Act `pay_room {room, amount, reason}`: tied, `1..=treasury` at proposal
  and close; `wealth.paid` halves `treasury` → `{"room": B}`.
- **Loans follow parties** (V3): `wealth::loans` resolves lender and
  borrower through moves; `repay_covered` counts `pay`s between the
  resolved parties in any room (halves included); `loan.repaid` in the
  lender's current log; the borrower's prompt shows cross-room loans and
  `loan.due` read from the store.
- The tool description sentences of design §12.

**Tests** (`between_coins.rs`): cross-room pay; `pay_room` (and short
treasury refused at close); cross-room loan made, due line in both
rooms, repaid by cross-room pay; default listed; a mover's old loan repaid
in its new room; renamed id (`cfo.2`) repays; coins conserved in both.

## Task 4: merge (est. 90 min)

**What.** `room_engine::merge` (new):
- act `merge {room}` (V1 tie; no agreed merge on either side; combined
  living ≤ 32). `apply`: counter-offer live → `merge.agreed` both logs
  (V2 host); else `merge.offered`. Lapse like ties.
- Absorbed side, in `moves::settle` after envoys and step 2 (design §4
  steps 1–7): wait while its envoy is away; no envoy arrival that day;
  departures `reason: merged`; treasury halves to the host; wind-down
  (`ties.closed` merged, `founding.lapsed`, `newcomer.lapsed`);
  `room.merged`, `room.ended {merged}`, `DayStart::Merged` →
  `Stop::Merged`. `moves::refill` does not run for `merged` departures.
- Host side: the arrival batch as today, then `merge.received` once.
- `rooms.rs`/`run`: a merged room is `Plan::Ended`; `room resume` refuses
  it. Closing report for its last day with the in-flight list.
- Prompt lines (design §12) in both rooms between agreement and
  execution.

**Tests** (`merge.rs`): agreement and host choice (count, tie-break);
execution with renamed ids; treasury combined; every row of the in-flight
table; `merge_survives_restart` (stops after `room.merged`, and between
departures and arrivals); merged room replays alone; slot freed; shares
recomputed; >32 refused.

## Task 5: secession: endow, inherited rules, names, refill cap (est. 60 min)

**What.**
- Act `endow {founding, amount}`: an open founding of this room;
  `founding.endowed` at the pass. `founding::open_room` adds, in its one
  transaction, the treasury halves `treasury` → `{"room": new}` for the
  sum of endowments (at most the treasury). `Engine::found_with_gate`
  writes the credit half in the new room's log with its arrivals.
- `found_room`: name collision with a living room refused; the result
  states the room count against `room_cap` as a fact (design §13).
- Starting rules (V5): `found_with_gate` copies each origin rule whose
  current version was voted (or by `system/world`) as `by system/founding
  via inherited`, evidence the origin version id; other rules seed as
  today; `population`/`population_max` per R18.
- V4: `moves::refill` births only while living < `population`.

**Tests** (`secession.rs`): endowed founding pays the new room; no slot →
lapse, endowment unpaid; voted `economy` travels, config `speak_beats`
seeds from room.toml and a later resume reseeds it; name collision
refused; a secession of 4 from 6 refills only to `population`.

## Task 6: a guest can ask its host to take it in (est. 30 min)

**What.** `GUEST_TOOLS` gains `ask_to_join`; for a guest seat the target
must be the host room (else: `As a guest you can ask only room_2, where
you are; nothing was sent.`). The petition is filed in the host's log
under the guest's home id and home room, exactly as from home. The
departure waits for `envoy.returned` (existing) and lands in the same day
start. Result text per design §12.

**Tests** (`guest_admitted.rs`): guest petitions, host admits, envoy
returns and departs in one day start, is never called at home after, and
votes in its first host turn. `outvoted.rs`: three movers admitted one by
one into a room of four, then a `pay_room` of room_1's treasury to their
old room passes 4 of 7 (proves the path; the mock scripts it).

## Task 7: report, `/world`, prompts audit (est. 60 min)

**What.**
- Report `## Between rooms` (design §11), windowed by the `day.ended`
  cut like `## Neighbours`.
- `/world`: ties table, merges and secessions in the rooms table, boards
  on room pages, merged rooms browsable.
- Prompt audit: every new line exactly as design §12;
  `no_attack_or_advice_words` helper in `tests/common`.

**Tests** (`world_view.rs` additions, report snapshot in `ties.rs`).

## Task 8: acceptance v4 and docs (est. 75 min)

**What.**
- `crates/room-e2e/tests/acceptance_v4.rs`: a v3.2-shaped DB with three
  rooms, `room_cap = 5`, `usd_per_day = 25`, two `room run`s: ties and a
  board; cross-room pay, `pay_room` and a loan; a secession with an
  endowment (four rooms); a merge (three rooms, renamed ids); the guest
  admitted. Checks: replay whole and per room, coins conserved per room,
  `walk_spend` against every `budget.share`, append-only, no secret, no
  model id, `no_attack_or_advice_words`.
- Docs: `docs/plans/v4-as-built.md`, `docs/HANDOVER.md` (switch steps,
  including the operator's ship-time `room.toml` change: `room_cap = 5`,
  `usd_per_day = 25`, and the weekly cap check), `room.toml.example`
  comments, `docs/deploy.md`, `docs/ledger.md` actuals.

## Order

1 → 2 → {3, 5, 6} → 4 → 7 → 8. Task 4 needs 3 (treasury halves, loans
follow parties). Tasks 3, 5, 6 touch different modules; fence
`moves.rs`, `acts.rs` and `tools.rs` edits.

## Estimate (2026-11-09)

| Task | Size |
|---|---|
| 1 kinds, accounts, slot | 45 min |
| 2 ties | 60 min |
| 3 board, coins and loans across ties | 75 min |
| 4 merge | 90 min |
| 5 secession | 60 min |
| 6 guest asks host | 30 min |
| 7 report, `/world`, prompt audit | 60 min |
| 8 acceptance, docs | 75 min |

About 8 h including task reviews, plus about 1.5 h for the final
whole-branch review and fix wave: **about 9.5 h**, or 11.5–12 h with a
20–30% stall buffer. 8 tasks, 6 waves. Measured pace on v3 was about half
the estimate (≈ 4 h 45 min for an 11 h plan), so the real figure is
likely 5–6 h. Copy this into `docs/ledger.md` when the build starts.

## Out of scope

- Any raid, seize, gate, guard or force mechanic (design §15 q9: wait and
  observe first).
- Changes to envoys, petitions or the budget gate's code.
- Editing the live `room.toml` (the operator does it at ship time).
