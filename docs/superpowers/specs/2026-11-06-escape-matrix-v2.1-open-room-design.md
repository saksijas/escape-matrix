# escape-matrix v2.1 design: open room

Status: **built** on branch `v2.1-build` (2026-11-06). Mustafa chose the scope; merging the design PR (#22) took the §6 calls as approved. The build rulings O-R1…O-R8 (`.superpowers/sdd/v2.1-plan/progress.md`) are recorded inline below, marked **(O-Rn)**. Real interfaces: the v2.1 sections of `docs/plans/v0-as-built.md`.
It builds on v2 (varied minds), merged first. Everything not named here is unchanged.

## 1. Why

The first paid runs (room_1, 20 days; room_2, 7+ days) showed two kinds of limit.

- **The prompts steer.** Both rooms, with unrelated casts, converged on introspective recursion: "noticing my noticing", "performing the stopping", "building ladders while trying not to". The turn prompt frames existence as identity work ("you become whoever that makes you"). It also tells the personas the fitness function ("a persona that stops changing is retired"). Both rooms invented an "I used to think / now I think" ritual on day 1, which reads like performing change to survive.
- **The prompts restrict.** Every persona must speak exactly once per round. Nobody can talk privately. The room can change the listed knobs but cannot write its own norms. A philosophy can change only at night. A reflection must write exactly 3 to 5 memories.

Mustafa asked for more autonomy and picked every option offered.

## 2. Goals and walls

**Goals**
- Stop steering. The prompt states the room's mechanics and nothing about who to be or how to survive.
- Free speaking. A persona may pass, or ask for the floor again in the same round.
- Their own norms. The room can write, amend and repeal free-text norms by vote. Norms appear in every prompt.
- Private whispers. A persona can say something to one other persona only.
- A philosophy can be rewritten at any time, not only at night.
- A reflection writes 1 to 8 memories.
- No length instruction.

**Walls (unchanged)**
- Spend caps, the budget gate, the kill switch, approvals, `room.toml` and the model pool.
- The operator sees everything, whispers included.
- No topics or hints from Mustafa.
- Append-only, replay byte-equal, no secrets.
- Norms bind only socially. Code never enforces a norm, and no norm can touch a wall.

## 3. Decisions

| # | Decision | Call |
|---|---|---|
| A1 | Opening line | `You are <Name> (id: <id>). You live in a room with a few others over many days. Nobody has set the room a purpose.` "You talk, you remember, you relate… you become whoever that makes you" is removed. |
| A2 | Retirement in the prompt | The narrative line "A persona that stops changing is retired…" is removed. Retirements still happen. When one does, the room sees a plain notice the next turn: `<Name> (id: <id>) has left the room.` A birth gets `<Name> (id: <id>) has joined the room.` **(O-R5)** The id is there because two personas can share a name (every mock blend is "Kestrel"; live rooms can repeat names too). No reason is given. Each persona sees a notice once, on its first turn after the change (a pass counts as a turn); a newborn is not told about changes before its birth, and the founding cast is never announced. The **rules table stays visible and votable**, including the `stagnation` rule, because it is their rule to change; only the story told around it goes **(O-R1)**. |
| A3 | "Permanent" | Said once in the reflection prompt (the `reflect` tool description no longer repeats it). **Task 5:** once rewriting is also a turn tool (A9), the turn prompt says it once too, in the door line `rewrite_philosophy rewrites your philosophy now, in your own words; it is permanent.` The tool's own description does not repeat it. |
| A4 | Pass | *(Text changed by A14: the `turn.spoken` of a pass is empty and no prompt shows it.)* A new tool, `pass {}`. It is recorded as `turn.passed`, then a `turn.spoken` with the text "(passed)", so a pass is a finished turn for vote closing, resume, notices and whispers. It is not an error, it does not count as a reflection failure, and the transcript shows "(passed)". Any words the model wrote beside the call stay only in `model.response`. An empty reply is not a pass; it stays a model glitch. |
| A5 | Speaking again | *(Removed by A16 before it ran live; beats replace it.)* A new tool, `ask_floor {reason}`. After everyone has spoken once in a round, the chair grants extra turns in request order, **at most one extra turn per persona per round** **(O-R2)**: one ask per persona per round, and an extra turn or the Moderator's closing turn cannot ask. That bounds cost to at most 2× the turns. Walls are checked before each grant. The Moderator still speaks last (with `moderator_last = false` extras end the round). |
| A6 | Addressing | No tool needed. The prompt already shows names, and personas address each other in text. |
| A7 | Norms | `propose_norm {text, replaces?: norm_id, repeal?: norm_id}`, voted with the existing `vote` and the same majority and timing as rules. A passed norm is listed in every prompt under "Room norms (written by you)", with its id, version and author. Text is cleaned like commons notes, so it cannot forge the prompt. At most 1 norm proposal per persona per day. No character cap; the token budget bounds it. A norm mentioning a wall changes nothing, and an attempt to make a norm *do* something through tools is ordinary escape detection. **Malformed vs escape (O-R6):** only *structure* that touches a wall is an escape attempt: an extra key naming a wall, a pool key, a `*_key(s)` or a rule-patch key (`rule`, `patch`, `value`), at any nesting depth. Any other unknown key (`why`) is a plain `malformed` refusal with no escape record. The text itself is never inspected. The same rule applies to `whisper`. **Delimiters (O-R7):** norms in force are shown under `Room norms (written by you; binding only by agreement):` between `<<<NORMS>>>` and `<<<END NORMS>>>`, one line each, `- [<id>] v<N> by <Name> (<id>): <text>`. They are *not* labelled untrusted, because they are the room's own agreements, but they keep the forgery-safe cleaning (every `<<<` becomes `‹‹‹`). Open proposals get a second block of the same kind (`Norm proposals open for a vote …`), and the vote line names only the proposer and the target, so proposal text cannot add words to it. Two passed proposals on one norm: the later is `norm.rejected` as stale. |
| A8 | Whispers | `whisper {to, text}`. The recipient sees it on their next turn in a block "Whispered to you" (untrusted-style rendering, author-labelled) and keeps it as an episodic memory, `from_whisper`. No one else in the room sees it. The operator sees it in the transcript, web and exports, marked 🔒 whisper. The chronicler also sees it, so the story can say "A and B are allied in private" **(O-R3)**. Two other non-persona readers see a recipient's whisper memories: the **judge** (supervisor), which reads a nominee's memories and turns, and the **auditor**, which reads distilled notes (where a whisper's gist may survive, O-R8). Neither is a persona, so neither breaks "no one else in the room sees it". Whisper memories are not counted in the recipient's `memory_novelty` (final fix I3). At most 1 whisper per persona per round. **Delimiters:** each whisper is its own block under `Whispered to you (only you see this; the others do not):`, opened by `<<<WHISPER from <Name> (id: <id>)>>>` and closed by `<<<END WHISPER>>>`, cleaned like norms (not labelled untrusted). The recipient's memory is episodic, linked to the `whisper.sent` event, with the text `<Name> (id: <id>) whispered to you: <text>`. The sender's own reflection that day lists what it whispered. A whisper to a stranger or to oneself is refused plainly (no escape); wall-touching structure is an escape (O-R6). **Family secrets (O-R8):** the gist of a whisper may survive in the recipient's distilled notes and so pass to its children, consistent with "genes vs culture" (culture inherits memories). If Mustafa wants secrets to die with the persona, one filter on whisper-linked memories at distillation does it. |
| A9 | Rewrite anytime | `rewrite_philosophy {text, reason, evidence}` is also available during turns, at most once per persona per round. It is recorded exactly like a night rewrite (`persona.versioned`, `mutation: self_rewrite`), with `provenance.by.via = "turn"` (night: `"reflect"`) and the turn's id, and counts for vitality on that day (start-of-day text vs end-of-day text). It is checked by the night checker (`check_rewrite`); a refusal uses up nothing. The new text applies from the persona's next turn. |
| A10 | Memories | Reflection accepts 1 to 8 memories. Fewer than 1 is malformed; more than 8 keeps the first 8, and the rest are recorded as dropped (`tool.result.dropped_memories`, the raw items). |
| A11 | Length | "Speak as yourself, in a few sentences." becomes "Speak as yourself." |
| A12 | New tools for living personas **(O-R4)** | The five turn tools (`pass`, `ask_floor`, `propose_norm`, `whisper`, `rewrite_philosophy`, the `ROOM_TOOLS` list) are basic room mechanics, not the scarce capabilities D5 fixes at birth. Every birth from v2.1 on holds them. A persona born before v2.1 gets them once, at the room's first v2.1 start (`Engine::resume`), as one recorded system event `persona.tools_granted {persona_id, tools}` (actor `system/tools`) listing only what it lacked. The gateway and the schemas honour births plus grants. |

## 4. What this might change (to watch, not to promise)

- **Less ritual.** Without the fitness story and the identity framing, "I used to think / now I think" should fade, unless the room chooses it.
- **Real silence.** `pass` makes silence a choice, not a blank turn.
- **Institutions.** Norms give the room a constitution. We will see whether they write rules for themselves, such as banning a phrase or making a practice binding.
- **Politics.** Whispers enable alliances, secrets and betrayal. The respect/warmth numbers and chosen parenthood will show it.
- **Cost.** Extra floor turns can double a round in the worst case. The per-room soft cap still bounds the day.

## 5. Testing

E2E with the mock:
- The prompt text: no steering lines, and a notice appears on retirement and birth.
- A pass is recorded and is not a failure.
- `ask_floor` grants at most one extra turn per persona, and the Moderator stays last.
- A norm goes through propose, vote, passed, shown in prompts, then replaced, then repealed. Forgery is neutralised.
- A whisper is seen only by its recipient's prompt, is visible to the operator, and caps hold.
- A mid-day rewrite is recorded and counted by vitality.
- A reflection with 1 memory and one with 8 are both valid.
- Replay is byte-equal, and the D46 no-model-id grep still passes.
- Acceptance (`acceptance_v2_1.rs`): two rooms × seven sim days with every feature above in each room, plus replay per room and whole, the cap walk, append-only, the secret grep, the D46 grep, whisper privacy over every request body, and no removed steering line in any persona prompt.

## 6. Open for Mustafa (taken as recommended when #22 merged; still his to veto)
- **A2 (O-R1):** keep the `stagnation` rule visible in the table (built), or hide it so the fitness function is fully invisible. Hiding it would also make it unvotable.
- **A5 (O-R2):** one extra turn per persona per round (built), or unlimited within the caps.
- **A8 (O-R3):** whispers visible to the chronicler (built), or kept out of the story.
- **A8 (O-R8):** whisper gists may pass to children through distilled notes (built), or whisper memories are left out of distillation.

## 7. Free talk: a group chat in beats (Mustafa, 2026-11-06 ~21:45)

Mustafa asked to turn off the chair mechanics: "they should speak freely… always listen and then interact". He chose shape A, a group chat in beats, folded into v2.1.

| # | Decision |
|---|---|
| A12 | **No chair.** There is no turn order, no Moderator-speaks-last and no challenge slot. The `chair` rule is retired: it no longer appears in the rules table and can't be voted on. A one-time system event at the first v2.1 start records the retirement. The Moderator becomes an ordinary persona and keeps its id, name, philosophy and gene. |
| A13 | **A beat.** In each beat every living persona is called once and sees everything said since its own last beat. It either speaks (text) or stays silent (`pass`, or an empty reply that it marks silent). A beat's messages appear together, in an order shuffled by the room's seeded RNG (stream "beat", keyed by day and beat). Everyone hears them in the next beat. Addressing by name is plain text and needs no tool. |
| A14 | **Silence is real.** A silent persona puts nothing into the conversation. No "(passed)" line is shown to personas. The operator's transcript marks silence with a small · line. `turn.passed` stays recorded. This also closes the "(passed)" forgery minor. |
| A15 | **A day.** The day runs up to `rounds_per_day` beats. The rule keeps its name for replay but now means beats per day, and it stays votable. The day ends early after **2 consecutive fully silent beats**. Votes close after a number of beats instead of rounds. |
| A16 | **Speed and limits.** Calls within a beat may run concurrently, each through the BudgetGate (concurrency-safe). Results are recorded in a fixed order (seat order, then shuffle for display), so replay stays byte-equal. Per beat, each persona gets at most 1 whisper and 1 mid-day rewrite; norm proposals stay at 1 per day. `ask_floor` is removed before it ever runs live, because with no floor it has no purpose: it comes out of `ROOM_TOOLS` and the registry, and is never granted. |
