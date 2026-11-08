# v3 as built: rooms meet, wealth

Design: `docs/superpowers/specs/2026-11-07-escape-matrix-v3-design.md`
(rooms meet) and `docs/superpowers/specs/2026-11-07-wealth-design.md`
(wealth). Plan: `docs/plans/v3-plan.md` (rulings R1–R22; R13 revised by
Mustafa: departures are refilled by births, only empty rooms end). Branch
`v3`, from `main` `2a4fb21`. This file records what was built, per task,
with the real names a later agent needs. Everything not named here is as
in v2.2.

**The switch.** All of v3 hangs on one operational table in the live
`room.toml`, read at every start and resume like `paths.traits` (R1):

```toml
[society]
wealth = true       # coins, prices, pay/lend/pact, money votes, broke retirement
neighbours = true   # neighbours block, envoys, moving, founding, budget split; requires wealth
```

Absent, or both false: no new event, tool, prompt line or report section,
and every pre-v3 golden is byte-identical. `neighbours` without `wealth` is
refused ("society.neighbours needs society.wealth: founding costs coins").

## Task 1: kinds, migrations 15–16, the switch (`93f7621`, fix `480b333`)

- **Config:** `room_core::config::SocietyConfig`, `OuterConfig::society:
  Option<SocietyConfig>` (written into the snapshot only when one is on),
  `OuterConfig::wealth_on()`, `neighbours_on()`. With neighbours on, the
  check `room_cap × cost_pressure_usd_per_day ≤ caps.usd_per_day` is
  skipped (R15).
- **Kinds** (`room_core::kinds`, 30 new): `wealth.{minted, spent, paid,
  taxed, fined, inherited}`, `loan.{made, due, repaid}`, `pact.{proposed,
  accepted}`, `act.{proposed, passed, rejected}`, `neighbours.shown`,
  `budget.share`, `envoy.{agreed, sent, arrived, returned, lapsed}`,
  `petition.{filed, admitted, lapsed}`, `persona.{departed, arrived}`,
  `founding.{proposed, joined, lapsed}`, `room.founded`. Enums `MintWhy`,
  `SpendOn`, `PaySide` (default `both`, not serialised), `TaxBase`,
  `TaxTo`, `DepartReason`; `Account` (`{"persona": id}` or `"treasury"`),
  `Act` (`send_envoy`, `admit`, `tax`, `fine`, `spend_treasury`),
  `Neighbour`, `FoundingRef`; `StopReason::Empty`; `room.started.founding`.
  Id prefixes `loan_`, `pact_`, `xfer_`, `envoy_`, `petition_`, `move_`,
  `found_`.
- **Schema 15:** `wealth_ledger` (one row per account touched by an event,
  zero rows kept), `persona_departures`, `persona_arrivals`,
  `budget_shares`, and a `living_personas` view without departed personas.
  **Schema 16** (Task 8): `commons` rebuilt without the persona foreign
  key so a guest can note; a trigger refuses an unqualified non-resident
  author.
- **Store reads:** `room_store::wealth` (`balances`, `balance`,
  `balances_before`, `ledger_rows`, `account_key`, `day_ended_seq`,
  `events_up_to_day`) and `room_store::society` (`living_room_ids`,
  `slot_rooms`, `room_name`, `society_events`, `ever_held`,
  `last_started_day`, `latest_headline`, `latest_neighbours`,
  `budget_share`).
- **Tests:** `crates/room-core/tests/society_config.rs`,
  `crates/room-store/tests/v3_projections.rs` (every v3 kind replayed,
  whole and per room; v14 database migrated in place).

## Task 2: coins, income, pay, lend, pact (`c7e7591`, fix `ac58925`)

- **Rule** `economy` (R4), seeded once (`rules::v3_economy`, `via:
  v3_default`) at start and at a live room's first resume with wealth on:
  `{"start":10,"income":2,"cite":1,"cite_cap":3,"beat":2,"note":1,
  "web_search":3,"email":5,"birth":20,"child_start":10}`. A patch may be
  partial (merged), unknown keys and out-of-range values are refused.
- **`room_engine::wealth`:** `Economy`, `economy`, `account`,
  `try_balance` / `balance`, `day_start` (after `day.started`: seed
  residents without a ledger row, then income in seat order, then the
  standing income tax, then `loan.due`; each step idempotent),
  `pay`/`lend`/`pact`/`accept_pact`, `loan.repaid` once payments cover a
  loan (oldest first), citation coins in `on_note` (another resident cites
  your note: `cite` each, at most `cite_cap` a note a day; no self-cite),
  `prompt_block`, `how_line`. Nothing forces repayment: a loan due and
  never repaid stays open (a default) and is listed in the report.
- **Tools:** `pay {to, amount, memo}`, `lend {to, amount, due_day, terms}`,
  `pact {with, terms}` (3 a day), `accept_pact {id}`; `WEALTH_TOOLS`,
  granted once per living resident (`society::grant`, `persona.tools_granted`
  by `system/tools`) and appended to every birth (`society::born_tools`).
- **Prompt:** `Coins (everyone sees everyone's): you have N. …`, the
  persona's loans and pacts, `Due today: …`, prices in "How the room
  works". Never who earned what from whom.
- **Tests:** `crates/room-e2e/tests/wealth_core.rs` (incl.
  `live_room_upgrades_once`); `common::coins_conserved`.

## Task 3: prices, paid births (`24d9662`, fix `2de426c`)

- **Beats (R8):** `allowance::Ledger::voiced_or_buys`; a persona with no
  free beat is still called if it can pay `beat`; a turn with words then
  records `wealth.spent {on: beat}`; `floor.spent` only when it can neither.
  `wealth::reserve` / `spendable` hold the beat's price while it is owed.
- **Notes:** one free note a beat, up to two more at `note` each
  (`MAX_NOTES_PER_BEAT = 3`, `wealth::note_limit`).
- **Search and letters:** `web_search` and `contact_user` are refused
  before any call when the persona cannot pay ("web_search costs 3 coins;
  you have 0"), charged after success.
- **Chosen births (R7):** `want_child_with {…, coins}`; the first wisher
  pays `min(offer, birth)`, the second the rest; a shortfall lapses the
  wish with nothing spent; the child gets `child_start` from the treasury
  (`wealth.paid {from: treasury}`). `birth::pay_for_child` charges each
  parent once across a resume.
- **Tests:** `wealth_prices.rs`, `wealth_birth.rs`.

## Task 4: money votes (`e4cfbe0`)

- **Tool** `propose_act {act, terms, why}` → `act.proposed` + `vote.called`
  (rule and question empty). `room_engine::acts`: `propose`, `check`,
  `apply`, `close`, `settle` (a passed act's effect exactly once after a
  stop), `vote_text`. One open act vote per proposer.
- **Acts:** `tax {rate, from: income|wealth, to: treasury|equal_shares}`
  (income: standing, applied at each day start until a rate 0 passes;
  wealth: one-off `wealth::levy_wealth`), `fine {persona, amount, reason}`
  (`taken = min(amount, balance)`, R6), `spend_treasury {to, amount,
  reason}` (checked again at close). `send_envoy` and `admit` come with
  Tasks 7–8.
- **Tests:** `money_votes.rs`.

## Task 5: broke retirement, inheritance, `## Wealth` (`2dfd923`)

- `wealth::streak_in` / `broke_streak` (days ending at ≤ 0, read at each
  day's `day.ended`), `broke_retirement` (evolution step 1b:
  `persona.retired {reason: "broke: left the room with nothing"}`,
  `BROKE_DAYS = 3`, never at or below `BROKE_FLOOR = 3` living, one a day),
  `on_retired` / `settle_inheritance` (`wealth.inherited`: equal shares to
  living children, the rest to the treasury).
- **Report:** `## Wealth` (balances, change, treasury, loans open and
  defaulted, pacts, taxes, who went broke), only in rooms with `economy`.
- **Tests:** `wealth_survival.rs`.

## Task 6: neighbours and the budget split (`ea1e624`)

- `society::day_start` (the one ordered entry point after `day.started`:
  `moves::settle`, `wealth::day_start`, `show_neighbours`, `record_share`).
- `neighbours.shown` once a room a day; the prompt block `Other rooms (all
  you know of them):` with each living room's id, name, living count, day
  and latest headline.
- `budget.share {living_rooms, configured_usd, usd_per_day, share_usd}`
  once a room a day: `min(soft, usd_per_day / living rooms)`; the gate's
  soft check uses it (`room_llm::gate`). Shares are day-start values.
- R14: `rooms::plan_rooms_for(store, cap, named, no_fill)`; unnamed `room
  run` on a held store only continues rooms (and starts founded ones).
- **Tests:** `neighbours.rs`.

## Task 7: moving, rooms that end empty (`20fcf40`)

- `room_engine::moves`: `ask_to_join {room, letter}` files `petition.filed`
  in the target's log (actor `<id>@<home>`); the target admits by act
  (`admit {petition}` → `petition.admitted {move_id}`). `settle` at each
  day start: (1) target lapses petitions after `PETITION_DAYS = 3` of its
  days; (2) home records `persona.departed` for admitted residents;
  (3) foundings; (4) target records the arrival batch (`arrive`:
  `persona.arrived`, philosophy as v1 by `system/moves` via `arrival`,
  `persona.seated`, every memory re-written with `links`, vectors copied);
  (5) nobody living → `room.ended {reason: empty}`, `DayOutcome::Emptied`,
  `Stop::Emptied`, the slot is freed. `refill` (R13): one birth per
  departure of the day.
- R11 ids: a mover keeps its id unless the target ever held it, then
  `<id>.<n>` (`cfo.2`). R12: it carries name, kind, parents, tools, model,
  genes, philosophy, memories and coins.
- **Tests:** `moving.rs`.

## Task 8: envoys and guests (`69dafe3`, fix `6579947`)

- `room_engine::envoys`: `send_envoy {persona, to_room}` act (a
  self-proposal is consent, otherwise `accept_envoy {vote_id}` →
  `envoy.agreed`), `envoy.sent` (home), at most one `envoy.arrived` a host
  day (host), `envoy.returned` (home, after the host day ended),
  `envoy.lapsed` (`ENVOY_ACCEPT_DAYS = 2`). `Seat {id, home, home_id}`;
  `turn::take_turn` takes a seat. A guest (`<id>@<home>`) is called after
  the residents with exactly `GUEST_TOOLS = [pass, whisper, note_commons,
  pay, pact, accept_pact]`; its reflection there writes memories only, to
  its home log (`memory::write_home`). Away at home (R10) from arrival to
  return: not called, not reflected, not a voter.
- **Cross-room payment:** two `wealth.paid` halves with one `transfer_id`,
  `side: debit` in the payer's log and `side: credit` in the payee's.
- **Tests:** `envoys.rs`.

## Task 9: founded rooms in the same process (`4d6b426`, fix `1ea7937`)

- `room_engine::founding::open_room` (one transaction: `wealth.spent {on:
  founding}` per charge, `persona.departed {reason: founded}` per founder,
  `room.founded {room, rng_seed, paid}`; `FOUNDING_COINS = 30` destroyed),
  refused at `room_cap` living rooms.
- `Engine::found_with_gate` (writes `room.started {founding}`, the rules
  with `population` = founders + 1 for two, the economy and the arrivals).
- `rooms::RoomFactory {gate, cfg, router, search, kill}`; `run_rooms(…,
  factory)` spawns a founded room on the same `LocalSet` with the same
  `max_days`; `Plan::Found` starts one founded before a stop.
- **Tests:** `founded_runtime.rs`.

## Task 10: founding by personas (`1f3c1b3`)

- Tools `found_room {name, pitch, with, coins}` and `join_founding {id,
  coins}` (pledges, not escrow, R17); `founding::settle` at the home's day
  start: ready → charge proposer first, then joiners in join order, each
  `min(pledge, 30 − charged)`; not ready by `proposed + FOUNDING_DAYS (2)`
  → `founding.lapsed` ("X did not join", "pledges cover N of 30 coins").
- A founded room of two gets one immigrant on its day 1
  (`founding::day_one_immigrant`, caused by `room.started`).
- The invitation line `{Name} invites you to found "{name}" with {names}
  (founding {id}): {pitch}` until joined or lapsed.
- **Tests:** `founding.rs`.

## Task 11: `## Neighbours`, `/world` (`698999a`, fix `a4fa4f9`)

- `report::neighbours_section`: envoys out, back, received, lapsed; who
  left, who arrived (and "was <old id>"), letters sent and received,
  foundings; windowed by the `day.ended` cut, as `## Wealth` now is, so
  every event lands in exactly one report.
- `room-web` `/world`: rooms (name, founded from, living or ended, day,
  population, treasury, Gini), moves, envoys, coins per room.
- **Tests:** `world_view.rs`.

## Task 12: acceptance and docs

- **`crates/room-e2e/tests/acceptance_v3.rs`:** a v2.2 database (two rooms
  × four days, the trait library, `speak_beats = 2`, no `[society]`), then
  `[society]` on, `room_cap = 4`, soft 10, day 20, ten more days in two
  `room run`s (days 5–9, then a restart for 10–14), each with a
  `RoomFactory`. Fixture `tests/e2e/fixtures/acceptance_v3.mock.json` (one
  list per room plus `common`); golden
  `tests/e2e/artifacts/acceptance_v3.e2e.jsonl` (about 7 MB, 5 400
  events).
- **What the run shows** (world days are room_1's and room_2's; room_3 runs
  its own): the upgrade once on day 5 (economy v1, 10 coins each) and
  income every day; room_1: a payment, a loan repaid and one defaulted, a
  pact accepted, a note cited four times with three citation coins, a
  bought note, a bought beat after `give_floor`, a chosen child paid
  10 + 10 who starts with 10 from the treasury; room_2: a 50% wealth tax
  shared equally, a fine of 100 that takes 14, a 100% standing income tax,
  a treasury payment, a search refused for lack of coins, the fined
  persona retired broke on day 8 (four living); an envoy from room_2 is a
  guest in room_1 on day 6, pays 3 (two halves), and its memory is written
  home; room_2's moderator moves to room_1 as `moderator.2`, its
  contrarian's petition lapses; cfo and skeptic found room_3 on day 8
  (pledges 14 and 16, 30 destroyed), refilled by two births in room_1,
  room_3 starts in-process with an immigrant; cfo pays its coins away in
  room_3 and stays broke for six days, kept by the floor of three; all
  three residents ask to join room_1 (filed on day 11), are admitted by
  three votes on day 12, and room_3 ends empty at its next start
  (`cfo.2`, `skeptic.2` and the immigrant arrive on day 13). Every
  `budget.share` is 20/3 while three rooms live and 10 otherwise.
- **Checked:** replay whole and per room, `coins_conserved` in all three
  rooms, `walk_spend` with the soft cap at the smallest share,
  `append_only_held`, no secret in the DB, logs, bundles, reports or web
  pages, no model id or provider in any request, G15 (no trait id, label,
  source or strength) over all 468 requests, and no advice sentence (`you
  should`, `consider visiting`, `try to`, `save coins`) in any request
  outside the personas' own words (seed philosophies say "I try to …").
- **Config:** `room.toml.example` gains `[society]` (both on) and
  `room_cap = 4`; its comments explain the split.
  `crates/room-core/tests/config.rs` now expects that (four rooms at 3.5
  over a day of 12 are refused only without neighbours).
- **Docs:** README "How to run v3", this file, `docs/HANDOVER.md`,
  `docs/deploy.md` (§4 "Rooms meet and wealth (v3)"), `docs/ledger.md`.

## Final fix wave (whole-branch review)

- **I1** `found_room` refuses a name or pitch with a control character
  (line breaks, U+2028/U+2029 included): "The {name|pitch} must be one
  line with no control characters, so nothing was proposed." The
  neighbours block shows a room's name and its headline flattened, capped
  (`prompt::cap`) and neutralised (`<<<` → `‹‹‹`); the headline is quoted:
  `Latest: "…"`.
- **I2** `GateCaps.split` (`= cfg.neighbours_on()` in `GateCaps::of`): a
  room's latest `budget.share` caps its soft limit only while it is true.
- **I3** With neighbours on, `day::collapsed` records nothing while a
  departure to the room has not arrived (`moves::arrivals_pending`); the
  next day start applies it. A departure whose target has `room.ended`
  with no arrival there comes back home at the home's next day start
  (settle step 2b, `moves::returns`): the arrival batch in the home's log,
  `persona.arrived {reason: returned, from_room: <home>}`, the same
  `move_id`, the R11 id (`cfo.2`), the coins it left with. New
  `DepartReason::Returned` (arrivals only; `persona_departures` still
  checks `moved`/`founded`). Prompt notice: `<Name> came back to this
  room.`
- **M1** Invitations list the proposer and the other invitees, never the
  persona shown the line.
- **M2** A lapsed paid wish's refunds and its `child.wish_lapsed` are one
  `append_all`; each refund is what that parent paid for this wish less
  what was already refunded, at most what the treasury holds
  (`wealth::refund_events`).
- **M3** Confirmed by test: a factory error's `room.paused` in a founded,
  unstarted room's log replays alone, and the later `Found` start works.
- **M5** `founding::waiting_lines`: `room start` / `room resume` print
  `room <id> founded by … from …; it starts at the next `room run``.
