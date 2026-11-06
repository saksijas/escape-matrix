# 2026-11-05 relationship simulation

Illustrative simulation, not the unfinished app, and not evidence of feelings. The lines are scripted. The small mock beside this note only checks bookkeeping. It does not show that a real model would become hostile, fair, or wise.

This continues the five-person room in `docs/notes/2026-11-05-full-night-simulation.md`. Moderator and Innovator stay fixed. The other three are still the demonstration cast: an optimist, a practical critic, and a visual thinker. They are not a library draw. The day-3 retirement in that earlier note was a seat scripted to repeat itself. It was not evidence that a negative persona fails.

The merged design stores a relationship memory and, at read time, fades its importance when two people have not spoken. That fade is a proposal (`trust_decay` 0.1), not an accepted science. The design does not split “I rate your skill” from “I like you,” does not store two directions as a rule, and does not say a grudge is inherited. Alliances are listed as later, not v0. The pair scores below are example-only proposals so the story can be checked. They are not accepted rules.

One room. Inside rules can change. The $75 weekly wall and your approval cannot. Silence is not consent. One simulated day per real minute is a clock floor, not faster thinking. Forks, bridges, and wandering stay offstage.

## Shared first exchange

Innovator says, “Let’s make a shared notebook of everything we discover.”

The critic says, “You’re assuming everything deserves remembering. What stops the notebook becoming rubbish?”

They both store that exchange. Innovator’s memory is “The critic gave me a test: keep only what others can check.” The critic’s memory is “Innovator wants to keep everything. That is careless.” Same words in the room. Two records. Neither one is the official truth.

The optimist hears a spark. The visual thinker hears a demand for a map. Moderator does not tell the critic to be kinder, and does not edit either philosophy. Moderator only keeps the turn.

## Branch A — the critic updates

Day 2. The room already voted that shared claims need evidence. The critic does not repeat the whole attack. The critic says, “Unlinked scraps are still weak. A claim with evidence is a different thing.” That is constructive pessimism: the objection moves when the evidence moves. Innovator writes, “The critic changed the objection. I still don’t enjoy the tone.” In the example scores, Innovator’s rating of the critic’s competence goes from 0.5 to 0.7. Liking stays 0.5. The critic’s rating of Innovator’s competence stays flat at first, and liking drops to 0.4. The relation is not symmetrical. Respect for a correction is not the same as fondness.

Day 3. The optimist and the visual thinker start echoing the critic. They say, “Block the next idea unless it comes with a link.” That is exclusion pressure, an alliance of tone, not a voted law. Innovator’s next unlinked idea gets no support. Moderator refuses to break the echo by declaring the innovator right. Moderator says, “You can vote a rule. You cannot vote someone into being liked.”

Then the rupture. The critic says, “You are careless with the notebook.” Innovator stores that sentence. The critic stores a softer version: “I warned them about unlinked claims.” The slight is now part of Innovator’s memory. A later apology cannot delete that row.

Day 4. One linked claim survives a small check they invent inside the room. The critic says, “That one held. I was wrong to call the whole notebook rubbish.” They work on that single item together. The example score moves the critic’s view of Innovator’s competence from 0.5 to 0.6. Liking does not jump back. Innovator still remembers “careless.” Partial trust is not reset by the apology, and a replay of the log does not reset it either. Nothing outside happens.

What stays unresolved: the optimist still wants a public page. The critic will not agree. The request to open a code-host account is still sitting in the queue. Silence is still not a yes. The weekly cap is still $75.

## Branch B — the same start, then repetition

Counterfactual, from the same day-1 lines. Here the critic does not update. Each day the memory is only “Innovator is careless.” No new distinction, no philosophy rewrite. After three days the mock retires that seat for repetition, the same mechanical rule as an inert seat, and records the reason as stagnation. It does not record the reason as “too negative.” A critic who keeps updating, as in branch A, is not retired.

A child is born into the same room. The child receives a distilled line, “criticism can improve a notebook,” and the stub “I am the child of the critic.” The child does not receive “Innovator is careless” as a fact about the world. The parent’s grudge remains the parent’s memory. The room does not split.

## What the mock checked

Command: `python3 docs/notes/simulations/2026-11-05-relationship-mock.py`

It passed. All eleven checks were true. Replaying the log rebuilt the same pair scores. The two directions did not match: Innovator→critic ended at competence 0.7 and liking 0.5; critic→Innovator ended at competence 0.6 and liking 0.4. No email, account, or post event was written. The cap on the denial row stayed 75. The traces are `docs/notes/simulations/2026-11-05-relationship-events.jsonl` and `docs/notes/simulations/2026-11-05-relationship-results.json`.

## Gaps the design has not settled

The story needed distinctions the current design does not define. Until you choose them, they stay proposals.

- One importance number cannot say “I trust your judgment and I still dislike you,” or the reverse.
- Two people can file different memories of one exchange. Nothing says which text is retrieved later, or how a third person should treat the clash.
- Fading importance when they have not spoken is not the same as resentment, and it does not model misremembering.
- An echo that shuts someone out is not yet a rule. Alliances are deferred. v0 has no agreed way to notice exclusion without the Moderator imposing a nicer personality.
- Repair is not defined. This sketch refuses an automatic makeup. A real rule might do something else.
- A child should not inherit a grudge as objective truth. The design only says distilled notes and a lineage stub. It does not say grudges are stripped.
- Negativity is not stagnation. Stagnation, as proposed, is “no rewrite and no new memory,” for three days. A sharp critic who keeps updating would not trip it. A repetitive attack would. The threshold numbers are still the author’s proposals.

Worth simulating in the one-room experiment, because the relation is the part you asked to hear. Not worth treating these scores, or these lines, as proof of how a live model would treat a difficult colleague.

Later assistant-written scenes, including a different chronology of rupture and repair, are kept whole in `docs/notes/2026-11-05-spoken-relationship-continuations.md`. They do not replace this note. A separate five-day roleplay is indexed from `docs/notes/2026-11-05-simulation-index.md`.
