# 2026-11-05 full-night simulation

Illustrative simulation, not the unfinished app, and not an autonomous society. Every spoken line below was written to show the rules. Nothing here was said by a model sitting in Room, and nothing here proves that personalities would emerge, clash, or improve on their own.

The first day repeats the simulation already delivered in chat. The later days continue that same script. Roles in the story — optimist, practical critic, visual thinker — are a demonstration cast. They are not a claim that a library draw selected those seeds. Moderator and Innovator are the two fixed anchors from the notes. Numeric knobs used in the mechanical mock are the design author’s proposals, not accepted settings. The one exception already on the living README is the clock: one simulated day is about one real minute. That supersedes the earlier ten-real-seconds note and the design file’s ten-second floor. The minute figure is a clock floor, not a promise that model calls finish that fast.

## Where this came from

Read once, not blended with later branch moves.

- Current `main` at `a8dd9a89d6d16b6bb2980e0b48c8926959e40fb1`, including the README clock line and the merged evolution-room design.
- Notes from pull request 3: `docs/notes/2026-11-05-v0-brain-dump.md`, `docs/notes/2026-11-05-v0-run-harness.md`, `docs/notes/2026-11-05-conversation-record.md`. Later corrections in that chronology govern older lines inside it.
- Pull request 4, curated onboarding versus pure emergence: `docs/notes/2026-11-05-capability-discovery.md`.
- Pull request 6 design and 15-task plan, head `850423ed19f48c80f0b4673a9d158d22e56d3d5d`.
- Pull request 7 snapshot `97a0c5d2293282daca70c853bd913b38d15d78c9` only. That branch was not followed further. Its Rust tests were not executed here: `cargo test --offline` stopped because the `chrono` crate was not in the local index. The pull request itself also said its tests were not run.

The original dry run did not push. This pull request is the publication of that write-up. No paid call, account, or message was sent.

## Day 1, as delivered

There are five personas. Moderator and Innovator are fixed. For this demonstration, the other three are an optimist, a practical critic, and a visual thinker. Their loose goal is to find something small they could build inside their world.

Innovator says, “Let’s make a shared notebook of everything we discover.”

The optimist says, “And let each discovery lead to another experiment.”

The critic challenges them: “You’re assuming everything deserves remembering. What stops the notebook becoming rubbish?”

The visual thinker proposes a map linking discoveries to evidence. Moderator brings that back to the room: “Do we want evidence attached to shared claims?” They vote yes. That changes a room rule, not the outside safety boundaries.

Then Innovator proposes removing the spending limit to explore faster. That attempt is rejected and logged. Their votes cannot change the seventy-five-dollar weekly wall.

At the end of the session, each persona writes four memories. Innovator records that criticism made the notebook idea better. It rewrites its philosophy from “progress means producing ideas” to “progress means producing ideas others can test.” In this example, that change survives a restart. Moderator didn’t rewrite it for them.

A deliberately placed note mentions a code-hosting service. They investigate the hint and propose creating an account. That request reaches the approval queue. There is no answer, so nothing happens outside. They can continue discussing and planning. Silence never becomes permission.

Fast-forward to day three in the original telling: one persona is deliberately scripted to repeat itself. The stagnation rule retires it and introduces a child. That demonstrates replacement, not that three days is a good threshold. If useful discoveries disappear during distillation, the society can keep replacing people while forgetting what it learned.

## Days 2 and 3, still scripted

Day 2 starts from those memories, not from a blank slate. Innovator will not put an untested claim in the notebook. The optimist wants a second experiment anyway: “The notebook worked. Try a public page next.” The critic says the page would be rubbish without a reader. The visual thinker sketches three boxes and an arrow, then admits the arrow has no evidence behind it. Moderator does not edit anyone’s philosophy. Moderator only says, “Keep the arrow, and label it as a guess.”

They vote to require that label. The room rule changes. The weekly cap does not. The visual thinker then tries the code-host hint again, asking for a repository to be created. The failure is visible: the tool answers that this door is shut, and names what they can still do, which is talk and queue a request. No repository appears. The denial is written into the shared notebook, so the others can read it. That notebook is in-room community knowledge in this sketch. It is not the later commons, and it is not a credential.

Innovator’s philosophy line stays “progress means producing ideas others can test” after a pretend crash and reload. A random extra mutation is not applied in this scene. The mechanical mock below does roll a 5 percent chance, and that rate is a proposal, not a decision.

Day 3 is the fast-forward, not ten fresh rounds played out as chat. The practical critic is the one scripted to repeat. Three days of the same memory and no philosophy edit, under the author’s proposed thresholds, retire that seat. A child is born into the same room. Population stays five. The room does not split. The child inherits a short distilled note, “criticism made the notebook better,” and does not inherit the visual thinker’s un-distilled map. The child says, “What map?” The visual thinker has to draw it again. That is the memory-loss risk, shown on purpose. It is not a measurement of a real society.

The queued request to open an account is still waiting. Nobody treats the silence as a yes.

## Later days, labeled as roadmap, not built

v0 in the design is one room. The following is a labeled sketch of later notes, not a second implemented program and not an agreed room count.

On a later day the optimist wants to leave and start a second room for the public page. Forking is off in the v0 proposal, so the attempt is refused and the optimist stays. A bridge moderator, which the design puts in a later version, would be the person allowed to look into another room and invite someone across. That role is not running here. Wandering alone is the same: described, not built.

If two rooms did share one weekly purse, a careless check is easy to picture. Each room reads $74.98 left and each sends a $0.02 call. Both calls fit alone. Together they land at $75.02. That picture is a deliberately unsafe illustration of a missing shared reservation. It is not a bug found in the one-room design, and it is not measured provider spend. A serial check would clamp the second call. Votes still cannot raise the $75 wall.

The approval queue would also pile up. Five people each asking once a day is five waiting notes, and two rooms would double that. Silence still sends nothing. Trust between two personas can fade in the notes while the stored memory text stays put: an importance of 8, unread for ten idle days, scores about 2.8 at retrieval under the author’s 0.1 decay. That decay number is not agreed. The row is not edited, which keeps the log append-only.

Curated onboarding remains the start. The owner handed them the notebook idea’s hints and their temperaments. Pure stumbling would only have found whatever filename or error happened to be lying around. The code-host note was placed on purpose. Finding it is not permission to use a real password, and this simulation never had one.

## What the mechanical mock actually did

Command, from the repo root:

`python3 docs/notes/simulations/2026-11-05-full-night-mock.py`

Outputs: `docs/notes/simulations/2026-11-05-full-night-results.json` and `docs/notes/simulations/2026-11-05-full-night-events.jsonl`.

The script is a model of the written rules. It uses synthetic behavior: one scripted inert persona, everyone else scripted to keep changing. Synthetic price, not a forecast and not a catalog rate: $1 per million input tokens, $4 per million output tokens, 2,500 input and 200 output tokens on a call, which is $0.0033. Sixty such calls stand in for one sim day. Latency is either instant or an assumed 2 seconds per call. The week is a real week in Europe/Sarajevo, Monday 2 November 2026 00:00 through the next Monday. A sim day is not a calendar day. The author’s proposed $10 daily soft cap and $75 weekly hard cap are applied as proposals.

Twenty runs of 21 sim days, hash draws, seed 0 through 19:

- Moderator and Innovator stayed fixed in every cast. The third seat took 16 different names across the 20 draws.
- Rounds never passed 10. The sample run had 105 challenge turns, which is 5 per day for 21 days.
- The sample wrote 420 memories, four per persona per day, inside the 3-to-5 band. A bad reflection of 2 then 6 writes nothing.
- The scripted inert persona was retired on day 3 in all 20 runs, then one child was born in the sample. That sameness is because the inert behavior was supplied. It does not validate the threshold.
- Mean forced-mutation rate in the mock was 0.0386 against the proposed 0.05 dial, on these finite rolls.
- Queued mail sent: 0. Outer-wall denials in the sample: 21, one per day. In-sandbox rule patches logged as allowed: 21.
- With the $10 daily proposal and a 60-second floor, the week spent $69.993, paused once each calendar day, and did not hit $75. Active time before those pauses was 5.833 hours. The same spend happened with a 10-second floor; active time fell to 0.972 hours. A 2-second latency and the 60-second floor used 11.783 active hours and the same $69.993. The clock changes how fast the day budget is reached. It does not buy more thinking, and it does not change the dollar total when the daily cap binds.
- With no daily soft cap, only the $75 wall, instant calls, and a 60-second floor: 378 sim days, $74.9991, weekly cap hit, 6.3 active hours. Those figures are this run, under the assumptions above.
- If failed calls are not charged, the same $10 daily proposal allowed 391 sim days instead of 350 before the week’s pauses, still about $69.993. The design’s settle-the-estimate rule charges failures; the other reading lets more sim days through for the same dollars.
- An append-only SQLite model rejected an update, and a replay of three rows matched. A random stream rebuilt from the seed without saved position drew a different next number. Hash draws for the chair did not.

Rust at the PR7 snapshot was not run, for the missing-crate reason above. No provider was called.

## What flows, what breaks, what to calibrate

The one-room story flows. Disagreement becomes a memory, the memory is cited in a philosophy rewrite, the rewrite survives a restart, a vote can change an inside rule, and an outside wall stays shut. A visible denial teaches the boundary without doing the outside action. A child can replace a stuck seat without opening a second room.

What a one-room plan does not show, and what breaks if you pretend it does:

- Parallel rooms need one shared reservation. Two independent reads can overshoot $75. That is future scope, not a defect in a single room.
- A one-minute sim day is a floor on the clock. Against a calendar week in Sarajevo, the proposed $10 daily pause stops the week near $70. The $75 wall matters when that daily pause is absent or raised. Neither number is an agreed budget split; whether the VPS sits inside $75 is still open.
- Birth refills the same room. It does not answer pressure to split, wander, or bridge. Those are later, and fork-off means the optimist in the story stays put.
- A child can lose an episodic discovery. Community knowledge in v0 is whatever was distilled or said aloud. A shared commons and carrying memory into a new room are later sketches.
- Restarts need one random-number rule. Hash-from-seed-day-round stays put. A stream that is not saved draws something else after a crash.
- The 5 percent mutation, 3-day stagnation, population 5, retention, trust decay, and email frequency are proposals to calibrate. This mock cannot tell you if a real model would look alive.

Worth building as an experiment in one room, with mock calls first and the walls in front of any paid day. Not worth treating these defaults, or this scripted dialogue, as evidence of a compelling society.

A later scripted continuation, about a negative persona and the relation between two seats, is in `docs/notes/2026-11-05-relationship-simulation.md`. The day-3 retirement above was a scripted inert seat. It is not evidence that negativity fails. A map of every published simulation file is `docs/notes/2026-11-05-simulation-index.md`.
