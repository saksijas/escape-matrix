# 2026-11-05 v0 brain dump

These are caller instructions recorded from task notes after a dropped call on 5 November 2026. Accessible records for that call are task summaries, not a verbatim spoken transcript. Nothing below is presented as a direct quotation. Where a number or behavior is unset, no default and no range is filled in.

## Latest MVP notes

The latest caller notes describe an MVP with one loose goal. One persona is a fixed Innovator anchor. Every other persona is drawn at random from a diversity library. A Moderator runs the turns and the votes. A session has ten rounds maximum. A Skeptic challenges every other round. After each session, each agent writes three to five memories. There is a hard wall: no posting, emailing, spending, or signing up unless the user approves it.

An earlier builder / skeptic / money-person / wildcard lineup, and a population of four to six, were proposals only. They are not recorded as accepted. These notes do not record a confirmed agreement that the Innovator replaces the wildcard. The same notes both randomize the non-Innovator lineup and assign a Skeptic a duty every other round. A Skeptic is not guaranteed by a random draw. That tension is left as written. No reconciliation is invented here.

## Order of work

Evolution comes first, before groups split or compete. The current root README, on main at the time of this note, places evolution operators in v2 and groups with them. That README phasing conflicts with this direction. This note does not change the README and does not implement either order.

## Knobs, in plain language

World knobs: room cap means how many rooms exist at the same time; cost pressure means resource scarcity; population means how many personas sit in a room; intervention frequency means how often the user gets a chance to intervene.

Persona knobs: mutation rate means how often identities change; fork limit means branching, and for v0 that branching is off behind a flag; memory retention means the active memory window; blackmail tolerance means coercion inside the simulation only, not a permission to coerce outside it; trust decay means relationships weakening.

Social knobs: email frequency; starting seed diversity; a fixed Innovator, with the rest random.

Oversight: supervisor philosophy is off for v0. "Off" does not remove passive reporting. The supervisor watches and reports only. The user is the sole intervener. User silence is data, not consent.

## Locked numbers

The hard spend cap is $75 per week, shared across rooms. The accelerator intention is about one simulated day per ten real seconds. That ratio is a spec intention for a simulation clock. It is not a guarantee of inference throughput, it does not make model calls finish faster, and it does not exempt any room from the shared budget.

## Named, but the parameters are unset

The caller also named these accelerators, without parameter values: several parallel rooms, not nested inside each other, on the same cheap Linux cloud server; richer seeded starting memories rather than blank slates; a lower early mutation threshold so identity change happens sooner. Permanent mutations with no revert stay the established principle. The stated goal is observable traction within days, not weeks. No implementation values are added here for room count, memory contents, or how much lower the threshold is.

## Explicitly unset

No agreed default and no agreed range, so none is written here: room count, population, mutation threshold, memory-retention window, trust decay, blackmail tolerance, email frequency, and intervention frequency. A numeric mutation rate is likewise unspecified. Permanent mutations and no revert remain the principle, without a rate attached.

## Dropped call

No verbatim spoken transcript of this call was found in the accessible records, only task summaries. Whether the caller said "good night" is unconfirmed. These notes cannot deny that it occurred.

## Clock ratio versus the repo

No runtime in this repository implements an acceleration cap, and there is no runtime configuration for the one-simulated-day-per-ten-real-seconds ratio. A README section that would have recorded that accelerator never reached main, because that README update was cancelled. Absence of an implemented cap is not a finding that any speed is allowed, infinite, or tested. The ratio above is spec intention only.
