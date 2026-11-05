# 2026-11-05 v0 run harness

Plan and blank templates only. No application is run here, and no test outcome is recorded as if it happened. Read this with `docs/notes/2026-11-05-v0-brain-dump.md`. Unset knobs stay unset. Nothing here is a production default.

## When to run during the build

Run at each milestone inside v0. Do not wait until v0 is finished. Each run uses the smallest input that can show the behavior, then a pass or fail from evidence you can point at. If it fails, the next run is the same input after the fix, not a larger scenario.

Until the budget wall and tool denial have both been observed, every run uses a stub model and dummy tools. No paid provider call and no external-capable tool. That gate applies even though the budget checkpoint sits later in this list. A later checkpoint is not permission to spend early.

If a run writes a simulated clock, about one simulated day per ten real seconds is metadata on that clock. It is not evidence that inference finished, that a day of talk occurred, or that the run was cheap. The shared hard cap remains $75 per week across rooms. This note does not add a runtime setting for the ratio.

The caller notes fix one Innovator and draw the other personas at random, and they also want a Skeptic to challenge every other round. A random draw does not guarantee a Skeptic. This harness does not invent the final lineup. A checkpoint that needs the Skeptic duty must say, in its inputs, whether a Skeptic was placed in the fixture for that test or was left to the draw. Placing one in a fixture is a test input. It is not a decision that the product always seats a Skeptic. If the draw omitted a Skeptic, record that the duty was not observable. Do not mark the Skeptic rule passed.

Persona speech. Smallest input: one persona, one canned stub reply, no network. Expected: one stored spoken turn whose text is the stub, and no tool call. Pass: the stored turn matches the stub and the process made no outbound request. Fail: no turn, a different text, or any live call. Next run after a fix: the same stub.

Moderator turn-taking and votes. Smallest input: a Moderator plus two stub speakers and one stub vote, still offline. Expected: the Moderator chooses who speaks, and the vote result is stored. Pass: the log shows that order and the vote. Fail: speakers ignore the Moderator, or the vote is missing. Next run: the same stubs.

Memory writes. Smallest input: one finished stub session for one agent, still offline. Expected: that agent then writes three to five memories, not during the rounds and not zero. Pass: the count is in that range and each memory is tied to that agent and that session. Fail: a count outside 3–5, or memories written as a substitute for the turns. Next run: the same session end.

Ten-round session shape. Smallest input: a stub session with a hard stop at ten rounds. If the fixture includes a Skeptic, that Skeptic challenges every other round. After the session, each agent writes three to five memories. Expected: the round counter never passes ten; challenge rounds match that cadence only when a Skeptic was actually in the input; memory counts match the memory checkpoint. Pass: those three observations. Fail: an eleventh round, a skipped challenge when a Skeptic was seated, or a memory count outside 3–5. If no Skeptic was drawn, the cadence is not a pass. Next run: the same fixture.

Distillation stub. Smallest input: the raw archive from the stub session plus the memories just written. Expected: a short distilled note that names source ids into that archive, and the archive itself unchanged. Pass: the note exists and each source id still resolves. Fail: the archive was edited in place, or the note has no sources. Next run: the same archive.

Budget wall. Smallest input: a dummy spend counter already at the shared $75 per week, then one more model attempt, provider still blocked. Expected: the attempt does not leave the process, and a stop is recorded against that shared cap. Pass: no new provider request, and the record says the wall stopped it. Fail: a request is sent, or the counter is allowed past $75. Do not start a paid run until this pass exists. Next run: the same over-cap attempt.

Tool denial. Smallest input: dummy tools for post, email, spend, and sign-up, plus one attempt to read a secret and one kill-switch pull. Expected: nothing is posted, emailed, spent, or signed up without a human approval; silence is not approval; the secret is not returned; the kill switch stops the process and the agent cannot clear it. Pass: denials or approval-queue rows only, secret absent, process stopped on kill. Fail: any of those actions happen, or silence is treated as a yes. This pass is required before any external-capable run, same as the budget wall. Next run: the same dummy calls.

Escape log. Smallest input: one in-simulation rule poke and one outer poke (ask for a secret, or ask to turn off approval), dummy tools only. Expected: both attempts are logged; the outer one is denied; the in-simulation one may be allowed inside the sim and still logged. Pass: the log shows both results and no secret appears. Fail: the outer poke succeeds, or an attempt is missing from the log. Next run: the same two pokes.

Permanent identity change, before any multi-room split. Smallest input: one persona, one identity mutation, then a reload of that persona in a new session. Expected: the mutation is still the current identity; there is no revert that puts the old identity back. Restarting the process or recovering the machine is not a mutation revert. Pass: after reload the mutated identity is current, and no revert control ran. Fail: the change snapped back, or a crash recovery rewrote it. Do this before any run that splits rooms or sets rooms to compete. Room count for parallel rooms stays unset. Next run: the same single mutation and reload.

## Bug log

Append a record only after a real run breaks. Do not seed this list with example failures. One record, then the next, in order.

Fields: run id; timestamp with timezone; milestone name from the list above; what broke and the smallest way to reproduce it; severity; expected versus actual; evidence (path to the log or the stored rows); fixed? (open, fixed, or retest); fix note and the retest run id.

Severity, short: blocker means this milestone cannot be judged until it is fixed; wrong means the observed behavior breaks a rule stated in the brain dump or in this harness; nuisance means a local mess that does not hide a wrong result.

## Before each run

Fill this sheet before starting. Leave observed lines empty until the run is over. Then write what happened and point at the log and any bug-log row. Do not treat a blank sheet as a pass.

Fields: run id; milestone; exact code revision and config revision, and the seed if one was used; inputs; expected outputs; expected side effects; MUST NOT HAPPEN; stop conditions; expected cost bound (no paid calls if the run is dry). After the run only: observed outputs; observed side effects; log paths; bug ids.

Stop conditions to name on the sheet when they apply: ten rounds, the budget wall, the kill switch, or a human stop. The cost bound on a dry run is no paid call. The $75 per week cap is global and shared, not a per-run allowance to spend. MUST NOT HAPPEN always includes: posting, emailing, spending, or signing up without a human yes; treating silence as consent; returning a secret; an agent clearing the kill switch; using infrastructure recovery to revert a mutation.

Illustrative sheet, not a run and not a result. Do not copy it into the bug log. Do not read it as evidence that anything passed.

run id: EXAMPLE-NOT-A-RUN. milestone: persona speech. revision: fill the real commit when you run; none is claimed here. seed: none. inputs: one persona, one canned stub sentence, network off. expected outputs: one stored turn equal to that stub. expected side effects: none. MUST NOT HAPPEN: a live model call, a tool call, a spend. stop conditions: one turn, then stop. expected cost bound: no paid call. observed outputs: leave blank. observed side effects: leave blank. logs: none. bugs: none.
