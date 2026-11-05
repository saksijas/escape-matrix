# 2026-11-05 capability discovery

Design note only. Nothing here is activated. No credential is located, copied, printed, or created. No account is signed up. No network, DNS, or tool grant is changed. No live discovery is run. Related evening notes are already on main from [pull request 3](https://github.com/saksijas/escape-matrix/pull/3): `docs/notes/2026-11-05-v0-brain-dump.md`, `docs/notes/2026-11-05-v0-run-harness.md`, and `docs/notes/2026-11-05-conversation-record.md`. This file does not edit them.

## Caller stance

The caller wants personas to find real external capabilities themselves, rather than being handed the full list up front. The discussion context is agents building an app inside the system, including creating their own GitHub profile and email, and using real credentials for that. That is recorded as a caller-proposed design stance. It is not provisioning. This note does not replace the request with sandbox stand-in credentials, and it does not delete the request.

Real credentials, not sandbox stand-ins, may be allowed if a persona discovers them through this path. Discoverability has to be genuine: something a persona can stumble into, not a hidden door that only the owner knows how to open.

## Curated onboarding, not pure emergence

The starting material is a deliberate choice. The owner gives personas hints and traits up front, because unaided discovery would not reliably produce those same hints and traits. That curation is the design, not accidental contamination of an otherwise empty start. Later decisions must not drift into expecting those starting hints and traits to appear on their own.

Pure emergence is a different thing. Left alone, a persona would surface only what the environment happens to reveal or leak: file names, error messages, half-configured services. That is not the same as intentionally curated starting input. Incidental leaks of secrets are not a desired implementation of this idea.

After that onboarding, behavior and development may still emerge. The three levers below are about what happens once the personas are already seeded, not a claim that the seed itself should be found by accident.

## Three levers

Seed the environment with discoverable traces. Examples named in the notes: a config file, a DNS entry, or a documentation page that mentions external services without spelling out how to use them.

Give exploratory tools: a browser, a shell, and persistent notes that last across sessions. When one persona finds something, that find becomes common knowledge.

Do not punish dead ends. A silent failure discourages the next attempt. A visible but safe failure teaches the boundary and lets exploration continue. Visible failure is not permission to evade a control that actually denied the action.

## Tensions left open

Earlier spec text says host secrets stay inaccessible, and that the general outside window is web search, with email to the user as a first-contact rule. This discovery idea adds a browser, a shell, and a path toward real credentials. Those two pictures conflict. This note does not reconcile them and does not decide an implementation.

Discovery is not authorization to harvest third-party or host credentials, to bypass controls, or to skip approvals. The hard cap of $75 per week, shared, still stands. Posting, emailing, spending, and signing up still need a human yes. No key value belongs in this note or in a persona's notes.

A recommended guardrail, not a rewrite of the caller stance: a future safe implementation should expose only deliberately provisioned, scoped capabilities, not general host secrets. The caller asked to record the idea, not to turn it on. No service or connector research is done here, and no account is requested now.
