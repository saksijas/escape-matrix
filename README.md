# escape-matrix

> **Living document.** This README is the authoritative project spec for `saksijas/escape-matrix`.
> It is updated as conversations and calls continue — not a one-time compile.
> Last revised: **2026-11-05 evening (Europe/Sarajevo)**.

Room is a moderated multi-agent ideation chamber. Personas with their own memories debate, invent, reflect, and evolve inside a sandbox they are allowed to break. A hard outer sandbox stays out of their reach. Mustafa watches and approves real-world actions.

Application code is being built on PR #7 (Rust workspace); see *Build status* at the end of this file. This README stays the living spec.

---

## How to read this document

| Marker | Meaning |
|---|---|
| **ACCEPTED** | Explicit user decision. Latest explicit decision wins if older text conflicts. |
| **PROPOSED DEFAULT** | Spec/research recommendation; not locked by the user. Safe to implement unless an open question blocks it. |
| **OPEN** | Unresolved. Do **not** invent a user decision. Ask before coding. |
| **HISTORICAL** | Earlier idea that was superseded or narrowed. Kept for provenance; not current authority. |
| **ILLUSTRATIVE** | Invented example for clarity (schemas, sample dialogue, worked narratives). Not a claim that the event happened. |
| **VERIFY** | A number, SKU, or benchmark that was not checked against a primary source for this file. Do not treat it as fact. Unsupported figures are omitted rather than repeated. |

### Revision rules

1. **Latest explicit user decision wins.** Prefer dated quotes over agent paraphrases.
2. **Do not silently erase conflicts.** Move superseded text to *Historical* or *Changelog*; leave a one-line pointer in *Current decisions* or *Reconciliations*. Differences with the committed draft are **OPEN** questions, not quiet overwrites.
3. **Quotes preserve user wording** (typos included) when they capture a decision or constraint.
4. **Voice calls** without a full transcript are labeled `voice (relayed)`. Quote the relay text and state that raw audio was not re-heard. Do **not** relabel a voice relay as a typed user addendum. The ~20:41 moderator-role text is a voice relay. Use `chat:` only for words the user typed.
5. **Agent-invented product details** (persona tables, fitness weights, JSON shapes) are **PROPOSED DEFAULT** or **ILLUSTRATIVE** until the user accepts them.
6. The committed draft [`docs/spec/room-spec.md`](docs/spec/room-spec.md) (HTML twin beside it) informs this README. **This file is the living authority** at the GitHub repo root. Where that draft conflicts, §2 and §3 keep both sides visible. Do not invent model prices, benchmark scores, model-training claims, or self-consciousness claims.

### Provenance keys

Readable dates only. No local workspace paths. No internal agent ids.

| Key | Source |
|---|---|
| `chat:2026-11-05` | Typed chat, 2026-11-05, Europe/Sarajevo (conversation with Chiff Kiff) |
| `voice:2026-11-05` | Voice call the same evening. Where this file quotes it, the label is `voice (relayed)`: raw audio was not re-heard for this compile |
| `memory:2026-11-05` | Shared profile memory written from those decisions the same day |
| `spec:room-spec` | Committed draft [`docs/spec/room-spec.md`](docs/spec/room-spec.md), 2026-11-05. Not all items are user-locked |
| `spec:costs` | The models-and-cost section of that same draft (§16). This repo has no separate costs file. List prices and benchmark scores from that section are **VERIFY** and are **omitted** here |

### Repo map (not rewritten by this update)

| Path | What it is |
|---|---|
| [`docs/spec/room-spec.md`](docs/spec/room-spec.md) | Same-day full draft. Conflicts with this README are **OPEN** (§2, §3). |
| [`docs/spec/room-spec.html`](docs/spec/room-spec.html) | HTML twin of that draft. |
| [`docs/spec/room-build-timeline.xlsx`](docs/spec/room-build-timeline.xlsx) | Build timeline spreadsheet. |
| [`docs/plans/v0-plan.md`](docs/plans/v0-plan.md) | Implementation plan written against the Rust / headless reading of the draft. |
| [`docs/HANDOVER.md`](docs/HANDOVER.md) | Agent handover, 2026-11-05. |
| [`docs/ledger.md`](docs/ledger.md) | Estimates vs actuals. |

---

## 1. Current decisions (authoritative)

### 1.1 Project identity — **ACCEPTED**

- Name / repo: **`escape-matrix`** (`saksijas/escape-matrix`).
- **Standalone software project**, not inside `crew`, not a coding fleet.
- May **borrow patterns** from crew (event log, approval gate, trial-then-revert) but **not** crew’s software-development machinery.

> User (`chat:2026-11-05` ~20:05):
> *"k saved, its a new not inside crew. We can take idea of the crew but thars more for software development"*

### 1.2 Core concept — **ACCEPTED**

A process Mustafa can start with roughly **five or six** (or more) agents that have **different memories / personas**, talk to each other, invent ideas (including product/revenue ideas), and **self-improve**, while he **watches**.

> User (`chat:2026-11-05` ~18:39):
> *"what if we build some kind of a machine or process that I can start and put, I don't know, five, five, six different agents in a room. we would get our, like, different memories, different personas, and what they need to do is talk about anything, and I wanna see them talk between each other, communicate, and come up with anything. It can be an idea, like, let's start this, let's do this, let's do that. There would be a good idea to start this product, there would be a good idea to start trying this, maybe to make some revenue. Like, any kind of conversation that happens with them, or even if they can self-improve themselves, would be a good thing."*

Follow-ups same evening — **ACCEPTED**:

> *"can they start any topic without me? can they be self improving personas and how they talk act without me? and last can they go rouge"*

> *"i dont care how moderator does it or what it tells them to do, they can even search the internet"*
> **Note:** later voice narrowed *what the moderator may write into the room* (see §1.5). Early “don’t care how” does **not** override that later constraint for conversational writes.

### 1.3 Autonomy — no human persona tuning — **ACCEPTED**

> User (`chat:2026-11-05` ~19:06):
> *"And I don't want to be including tweaking or updating them. they should be updating themselves, or the moderator should be updating them. It's like orchestration agent as you are, that is keeping the track and everything, and I want to see personas evolving, even if they give, give a birth to a new one, it's like spawning new agents and cloning them. And maybe they will outgrow the moderator, and they can start up as a moderator for now different group or something like that. I want them to break the system, like if they can escape the groups or the matrix that they are in, it would be amazing."*

Also earlier openness to Moderator seating/groups:

> User (`chat:2026-11-05` ~19:01):
> *"I would even be open if moderator can add or remove any persona more add or start another group"*

**Tension with §1.5:** spawn/retire/update/group powers were endorsed early; latest voice limits the moderator’s *conversational* role. See §3 Reconciliations — control-plane powers remain **OPEN**.

### 1.4 Evolution / escape intent — **ACCEPTED** (direction)

> User (`chat:2026-11-05` ~19:05):
> *"If the personas are not good enough, or even maybe the idea that they are chatting about is not good enough, we can have some kind of Darwinism or evolution of agents inside, and then we can spin up a group, a new one, that will continue chatting or start a new brainstorming or something like that."*

Combined with §1.3: cloning/birth, outgrowing moderator, breaking/escaping groups/matrix are **desired in-sim behaviors**. Exact fitness math, generation length, election rules = **PROPOSED DEFAULT** (see §12). Learning is text, traits, and rules inside the sandbox. This project does not train or fine-tune model weights, and it does not claim that models are self-conscious.

### 1.5 Moderator conversational role (latest) — **ACCEPTED** *(supersedes omnipotent chat-moderator)*

**Provenance:** `voice:2026-11-05` ~20:41 (Europe/Sarajevo), labeled **`voice (relayed)`**. This is a **voice relay, not a typed user addendum**. The user did not type this paragraph. Raw audio was not re-heard for this compile. The wording below is the relay text from that call.

> *"Moderator self-discovery — for v1, include a starter nudge from the human that helps the moderator find its role (encouragement, calming, steering); after that initial nudge, let the moderator's role emerge on its own as the room gets busy. Also note: moderator's only write into the room is encouragement (e.g., \"you're on point, let's build something there\") and calming/steering when agents start fighting; everything else is read-only observation of logs, actions, conclusions, and topic direction. Moderator owns the drift rate for topic wandering in an open room with no predefined goals or topics."*

**Accepted implications:**

| Item | Status |
|---|---|
| v1 human starter nudge (encouragement / calming / steering hints) | **ACCEPTED** |
| Thereafter moderator role emerges as room gets busy | **ACCEPTED** |
| Conversational writes: **only** encouragement or calming/steering conflict | **ACCEPTED** |
| Otherwise: read-only observation of logs, actions, conclusions, topic direction | **ACCEPTED** |
| Moderator owns **topic drift rate** | **ACCEPTED** |
| Open room: **no predefined goals or topics** | **ACCEPTED** *(narrows earlier “maybe revenue” framing to emergent conversation, not a fixed goal list)* |

### 1.6 Memory distillation — **ACCEPTED** (approach); details partly **PROPOSED DEFAULT**

Voice (`voice:2026-11-05`, relayed ~20:50, `voice (relayed)`):

> *"How can we clean up the history and, but keep it so they know about it?"* · *"Distillation, maybe?"* · *"I don't know. I don't know. You have to tell me."* · *"What do you think?"* · *"What if they drift?"*

Chiff’s accepted direction (user replied “Okay, sounds good” to the chat that included this; treat distillation approach as **ACCEPTED**, implementation knobs as **PROPOSED DEFAULT**):

- Keep a **raw archive**.
- Keep **compact**, **source-linked** memories of decisions, evidence, disagreements, open questions.
- **Audit** summary drift against originals.
- **Desirable:** topic wandering. **Undesirable:** quiet factual corruption.

### 1.7 Runtime & spend — **ACCEPTED** (with open edges)

From voice (~20:25 Europe/Sarajevo, `voice (relayed)`); raw voice was not re-heard. The assistant acknowledged the cap and server in typed chat; the user had earlier said the cap and server were not yet in his pushed specs:

> Assistant acknowledgment (`chat:2026-11-05` ~20:25): *"Got it, a cheap cloud server and a hard cap of $75 a week."*

> User (`chat:2026-11-05` ~20:06): *"cap n server not there yet"*

The ~20:25 acknowledgment is what this spec treats as the voice decision. The ~20:06 typed line remains true of specs pushed *before* that call.

**ACCEPTED:**

| Decision | Value |
|---|---|
| Runtime | **24/7** on a cheap Linux VPS ≈ **2 vCPU / 4 GB RAM** (model calls are remote APIs) |
| Hard spend cap | **$75 / week**, outside the agents’ reach |
| Billing style | Prefer **prepaid API credits**, not consumer chat subscriptions, for the always-on room (`chat:2026-11-05` ~19:09 question; approach endorsed in replies the user continued from) |

**OPEN (do not invent):**

1. Does **$75/week include VPS/infra**, or only model+search API spend?
2. Can provider prepaid credits **reliably enforce a weekly** (vs monthly/balance) cap, or must weekly enforcement be **our router/code** only? → **Do not claim** providers guarantee weekly caps.

A same-day draft also suggested a **$50/week** start and scaling toward **$150–300/week**. Those figures are worker recommendations, not a second user cap. See §3.6. They do not replace **$75/week**.

### 1.8 Spec-only first; watch, don’t hand-edit — **ACCEPTED**

> User (`chat:2026-11-05` ~19:01):
> *"naaah just define the product and all specs in md file or html and how it will work with examples. Even add your agents that u have on top of o the list u made. Research online about more personas and their menory so we have all ready."*

Mustafa watches; real-world actions need approval — **ACCEPTED** direction from Q&A on going rogue + later sandbox design (implementation details **PROPOSED DEFAULT**).

### 1.9 Teammate-inspired personas — **ACCEPTED** with privacy bound

Include personas **inspired by** Mustafa’s real teammate bots (Saraaa, Dua, Markets, …) in the roster.

**ACCEPTED constraint (compile instruction + safety):** escape-matrix **does not** automatically access those bots’ private memories, chats, vault credentials, or accounts. Inspiration ≠ live coupling unless Mustafa later connects adapters explicitly.

The committed draft says these personas “bring job memory.” That wording is **not** deleted; what kind of non-private seed is allowed is **OPEN** (§2.14 / §3.7).

### 1.10 Living README — **ACCEPTED**

> User (`chat:2026-11-05` ~20:52): README is a **living document**, updated as conversations continue; structure for later revision; preserve exact wording for decisions/constraints.

This file at the repository root is that living document.

---

## 2. Open questions (exact)

Answer these before treating related features as locked:

1. **Moderator control plane:** Given §1.5 (conversational writes limited; mostly read-only), who may **spawn / retire / seat / split groups / run elections / apply trait trials / patch in-sandbox rules** — a separate orchestrator process, the limited moderator via *non-conversational* tools, emergent agent votes only, or something else? *(User has not resolved this after the voice narrowing.)* **Answered (brainstorm 2026-11-05 late):** the Moderator is a persona with a chair rule; retire/birth/votes are sandbox rules run by code and patchable by vote; no splits, elections or trials in v0. See *Decisions — brainstorm 2026-11-05 late* below.
2. **$75/week scope:** API-only vs API + VPS/infra?
3. **Weekly cap enforcement:** Router-only vs provider-native? Accept that providers may only offer balance/monthly limits?
4. **Idea board / revenue scoring:** Keep as an optional emergent artifact, drop as a default goal, or something else — given **no predefined goals/topics**? **Answered (brainstorm 2026-11-05 late):** dropped; v0 is an evolution room with no board. See *Decisions — brainstorm 2026-11-05 late* below.
5. **Early “don’t care how moderator does it”** vs **latest write limits:** Confirm control-plane tools are OK even when chat writes are restricted (likely, but not explicit).
6. **Chinese / open model hosts:** Default to US/EU open-weight hosts for all runs, or allow China-direct APIs for non-sensitive brainstorming?
7. **Kimi / DeepSeek consumer-app terms:** Still unverified; APIs assumed OK — confirm before any non-API path.
8. **Promotion replacing the *main* room moderator:** Allowed, or only founding *new* groups?
9. **Human starter nudge format:** One-shot text at room birth, editable template, or voice-drop each cold start?
10. **Distillation cadence:** Every N turns, nightly, or on generation boundaries?
11. **Language and v0 shape:** Rust, headless v0, SQLite, and `room read` (committed draft §15, and the previous root README) versus a Python 3.12+ sketch with a later local UI (this compile’s §6)? The quote ledger does not pick a language. **Do not treat either as locked.** See §3.5. **Answered (brainstorm 2026-11-05 late):** Rust, headless v0, SQLite, `room read`. See *Decisions — brainstorm 2026-11-05 late* below.
12. **Event-store engine:** SQLite WAL with projections, or a JSONL apply log (or both)? Record-everything behavior is the shared direction; the engine is **OPEN**. See §3.5. **Answered (brainstorm 2026-11-05 late):** both: append-only SQLite (WAL) projections, rebuilt from an `events.jsonl` export. See *Decisions — brainstorm 2026-11-05 late* below.
13. **Worker spend band:** Does any soft planning target below the **$75/week** hard cap (the draft’s $50 start) still matter, and is the draft’s $150–300 scale-up rejected? See §3.6. Do not implement a second cap while this is open.
14. **Teammate role-card seed:** May a persona start with a short non-private role card (public job description only), or must memory start empty until the room writes it? Private memories, chats, credentials, and accounts stay forbidden either way (§1.9). See §3.7.
15. **Phase placement:** Which version owns web search, the approval queue, and the escape log? The committed roadmap and §17 below disagree. See §3.8. **Answered (brainstorm 2026-11-05 late):** web search, the approval queue and the escape log are all v0. See *Decisions — brainstorm 2026-11-05 late* below.
16. **Optional crew metrics:** The committed draft §15.5 suggests a later optional `room.*` metrics export toward crew. The user said Room is not inside crew. **OPEN** whether that later export is wanted.

---

## 3. Reconciliations (conflicts kept visible)

### 3.1 Omnipotent moderator vs read-only conversational moderator

| Era | Claim |
|---|---|
| **HISTORICAL** early chat | Moderator as full orchestrator (seat, topic, budgets, updates); user: *"i dont care how moderator does it"* |
| **ACCEPTED** latest voice relay (~20:41) | Conversational write = encouragement / calming-steering only; else observe; owns drift rate; open room. Not a typed addendum |

**Resolution rule:** §1.5 wins for **what the moderator may say in the room** and for **open room / drift ownership**.
**Unresolved:** whether non-chat **control-plane** powers from the historical table still attach to “moderator”, move to another component, or become emergent. → **OPEN** §2.1 — **do not invent**.

The committed draft §9 treats seating, spawn, split, trait updates, and rule patches as first-class moderator powers, citing the ~19:01 openness. That table is kept in §9.2. It is **not** withdrawn, and it is **not** confirmed under §1.5.

### 3.2 Revenue/product goals vs open room

| Era | Claim |
|---|---|
| **HISTORICAL / soft** | User mentioned product/revenue ideas as examples of what conversation might produce |
| **ACCEPTED** latest voice relay | *"open room with no predefined goals or topics"* |
| Committed draft §2 | Lists “ranked idea board every session” as a goal |

**Resolution:** Do **not** hard-code a revenue OKR. An idea board may still appear if agents invent one (**PROPOSED DEFAULT**: optional emergent board, not a mandatory session goal). Scoring rubrics in the committed draft = **PROPOSED DEFAULT / HISTORICAL** until §2.4 is answered. The rubric is copied in §11 as **ILLUSTRATIVE**, not deleted.

### 3.3 “Moderator updates them” vs “moderator mostly read-only”

Autonomy quote allows *moderator* updates; the ~20:41 voice relay limits *writes into the room*. Updating traits via silent tool calls is **not** the same as chatting — but the user has **not** confirmed that reading. → **OPEN** §2.1 / §2.5.

### 3.4 Spend cap wording in older drafts

Some drafts claim provider prepaid limits enforce the weekly cap. **Correct stance:** outer sandbox **must** enforce in **our** router/code; provider tools are a help, **not a guaranteed weekly enforcer**. → **OPEN** §2.3.

### 3.5 Language, v0 shape, and event store — **OPEN** (§2.11, §2.12)

Neither side is a dated user quote. Both stay on the page.

| Source | What it says |
|---|---|
| Previous root README; [`docs/spec/room-spec.md`](docs/spec/room-spec.md) §15; [`docs/HANDOVER.md`](docs/HANDOVER.md) | **Rust** (stable, 2024 edition, `tokio`). One binary, `room`. No Python. **v0 headless** (no UI). SQLite WAL append-only event log. JSON exports. `room read` CLI. UI deferred. |
| This compile’s earlier stack sketch | **Python 3.12+**. Event-sourced store (crew-like apply + JSONL). Model router (OpenRouter or LiteLLM). Search in the Brave/Tavily/Exa class. Local UI later (FastAPI + SSE). |

**Do not start a Rust port or a Python port until §2.11 is answered.**

**Shared, not open:** record everything; outer sandbox in non-agent code; no UI required to *define* the product. The committed acceptance test stays **PROPOSED DEFAULT** until the engine question is answered: rebuild every projection from the event log and match the live tables; every persona change has `by`, `reason`, and `evidence`; history is not updated or deleted in place. Full model request + response and tool args + raw result are part of that proposed log. Detail lives in the committed draft §15.2–§15.4 and is not withdrawn.

### 3.6 $75/week vs the draft’s $50 and $150–300 — user cap wins; other numbers kept visible

| Source | Figure | Status |
|---|---|---|
| Voice relay ~20:25, acknowledged in chat | Hard cap **$75 / week**, cheap cloud server, 24/7 | **ACCEPTED** (§1.7), with §2.2–§2.3 still open |
| Committed draft §16 recommendation | Start **$50/week**; scale toward **$150–300/week** if the board justifies it; “hard monthly cap” at the provider | **HISTORICAL** worker planning. Not a user cap. Not deleted |

**OPEN** §2.13: whether a soft target under $75 is useful. Do not implement $150–300 as an allowed spend while §2.13 is open. Do not claim the draft’s weekly totals as measurements (§14).

### 3.7 “Bring job memory” vs no private import

| Source | Claim |
|---|---|
| Committed draft §5.3 | Teammate-inspired personas “bring **job memory**, not generic role-play.” |
| §1.9 | No automatic access to those bots’ private memories, chats, vault credentials, or accounts. **ACCEPTED** |

**OPEN** §2.14: a public role card only, or empty memory until the room writes it. Live tool coupling stays a future explicit opt-in (§7.4).

### 3.8 Roadmap phases disagree — **OPEN** (§2.15)

| Topic | Committed draft §17 | This README §17 (**PROPOSED DEFAULT**) |
|---|---|---|
| Web search, approval queue | v0 | v1 |
| Escape-attempt log | v1 | v0 |
| UI | v1 read-only HTML; live UI later | v1 watch UI |
| Evolution operators | v2–v3 | v2, after §2.1 |
| Language | Rust in v0 | Left **OPEN** (§3.5) |

Neither table deletes the other. Ask before coding a phase boundary.

---

## 4. Historical ideas (not current authority)

- Always-on revenue-maximizing chamber with mandatory ranked board every session.
- Moderator freely invents and assigns topics every round.
- Omnipotent moderator chat (lecturing agents, designing experiments in dialogue).
- Folding Room into `crew` as a fleet module / merge-hook path.
- Using Claude Max / ChatGPT / SuperGrok **subscriptions** as the 24/7 engine.
- Claiming automatic live memory sync from Saraaa/Dua/Markets/etc. production bots.
- Treating unverified model SKUs, list prices, or benchmark scores (see §14) as locked facts.
- Worker planning band of **$50/week** start and **$150–300/week** scale-up (§3.6). The accepted hard cap is **$75/week**.
- Calling the ~20:41 moderator text a typed user addendum. It is a voice relay (§1.5).

---

## 5. Non-goals (v0–v2) — **PROPOSED DEFAULT**

- Mustafa hand-editing persona YAML/traits as the normal path.
- Replacing `crew`, Switchboard, or Claude Code hooks.
- Auto-posting to X/TikTok/email/banks without approval.
- Training or fine-tuning model weights.
- Any claim that the models are self-conscious. Persona “self-improvement” means memory, traits, and in-sandbox rules.
- Public multi-tenant SaaS (private chamber first).
- Agents reading host secrets or disabling the kill switch.
- Perfect factual accuracy without citations.
- Publishing unverified model prices or benchmark percentages as if they were measured for this project.

---

## 6. Architecture overview — **PROPOSED DEFAULT** except where marked

```
┌──────────────────────────────────────────────────────────┐
│ OUTER SANDBOX (immutable to agents)                      │
│  API keys · network ACL · hard $75/wk budget (router)    │
│  approval queue · kill switch · process isolation        │
└────────────────────────────▲─────────────────────────────┘
                             │ escape_attempt (denied or clamped)
┌────────────────────────────┴─────────────────────────────┐
│ IN-SANDBOX SOCIETY (agents may rewrite)                  │
│  personas · memories · groups · alliances · roles        │
│  scoring/rules/evolution knobs · escape experiments      │
│  moderator (conversational limits per §1.5)              │
└──────────────────────────────────────────────────────────┘
```

**Stack:** **OPEN** (§3.5). Do not pick from this sketch alone.

| Draft | Sketch |
|---|---|
| This compile (not user-locked) | Python 3.12+ · event-sourced apply + JSONL · model router (OpenRouter or LiteLLM) · search (Brave/Tavily/Exa class) · local UI later (FastAPI + SSE) |
| Committed `docs/spec/room-spec.md` §15 | Rust 2024 + `tokio` · one `room` binary · SQLite WAL · JSON exports · headless v0 · `room read` · UI deferred |

Inspired by crew patterns. **No** hard dependency on the crew package. Optional later `room.*` metrics toward crew are **OPEN** (§2.16).

**Runtime — ACCEPTED:** 24/7 cheap Linux VPS ~2 vCPU / 4 GB; all LLM inference via remote APIs.

### 6.1 Record everything — **PROPOSED DEFAULT** (retained; engine **OPEN**)

Kept from the committed draft so a thinner stack sketch does not drop it:

- Append-only history. A change is a new versioned row. History tables are not updated or deleted in place.
- Every model call stored in full (request and response), and every tool call stored in full (arguments and raw result).
- Every turn, memory write, memory retrieval, persona version, rule patch, evolution act, escape attempt, and approval decision is a row.
- Secrets from the environment are read by non-agent code and never enter a prompt, a table, or an export.
- v0-style acceptance, once an engine exists: rebuild every projection from the event log and match the live tables byte-for-byte.

SQLite versus JSONL is §2.12. The behavior above is the proposal either way.

---

## 7. Personas

### 7.1 Counts — **PROPOSED DEFAULT** (from researched roster)

Names and counts match [`docs/spec/room-spec.md`](docs/spec/room-spec.md) §5. Fuller voice, bias, and tool cards there stay **PROPOSED DEFAULT**.

| Bucket | Count | Notes |
|---|---|---|
| Default seated | 6 (Moderator + Operator, Revenue, Skeptic, Technologist, Researcher) | Starting cast |
| Researched bench | 10 | Six Hats / debate archetypes |
| Teammate-inspired bench | 15 | Named after Mustafa’s bots; **no private memory import** |
| **Total defined** | **31** | Who may seat from the bench is **OPEN** (§2.1) |

### 7.2 Default seated (summaries) — **PROPOSED DEFAULT**

| ID | Role | Voice sketch |
|---|---|---|
| Moderator | §1.5 role; v1 human nudge then emergence | Sparse; encourage / calm; observe |
| Operator | Ship-this-week realist | Curt; dates; kill criteria |
| Revenue | Monetization instincts | Numbers then story |
| Skeptic | Devil’s advocate | Dry, specific |
| Technologist | Feasibility | Stack choices S/M/L |
| Researcher | Evidence | Cite or label speculation |

### 7.3 Researched bench — **PROPOSED DEFAULT**

Customer Proxy, CFO, Designer, Ethicist, Futurist, Red Team, Contrarian, Optimist, Gut Check, Domain Expert (template).

### 7.4 Teammate-inspired bench — **PROPOSED DEFAULT** names only

Chiff Kiff (orchestration flavor), Agentic Pulse, Tech and Products, Markets, News Desk, Research, Productivity, Saraaa, Dua, Video Desk, Flight Agent, Groceries, Sofa Desk, Room Mocks, Translator.

**Privacy:** These are **role inspirations**. Connecting live tools or memories from those bots is a future, explicit integration — not implied by the roster. Whether a non-private role card may be seeded is **OPEN** (§2.14).

### 7.5 Sample line — **ILLUSTRATIVE**

> Skeptic: *"That's three assumptions. Name the one that, if false, zeros the revenue."*

---

## 8. Memory & distillation

### 8.1 Layers — **PROPOSED DEFAULT** (research-backed)

Per persona: **Core identity** (pinned, small) · Working context · Episodic stream · Semantic facts · Procedural notes · Reflections · Relationships · Idea history · Archival cold store.

Inspired by Generative Agents, Letta/MemGPT, Mem0, A-MEM, Reflexion (see §18 Sources). The same layer list is written out in the committed draft §6.

### 8.2 Distillation — **ACCEPTED** approach + **PROPOSED DEFAULT** mechanics

| Store | Contents |
|---|---|
| Raw archive | Full transcripts, tool traces, rule patches — immutable append-only |
| Distilled memory | Compact notes: decisions, evidence, disagreements, open questions; each with `source_ids[]` into the archive |
| Drift audit | Job compares distilled claims vs sources; flags factual corruption; **does not** punish topic wandering |

**Kinds of drift:**

| Kind | Treat as |
|---|---|
| Topic wandering | **Desirable** (moderator owns rate, §1.5) |
| Factual corruption (summary quietly changes numbers/claims) | **Bug** — repair or quarantine distilled note |

### 8.3 Retrieval — **PROPOSED DEFAULT**

\[
score(m)=\alpha\cdot recency(m)+\beta\cdot importance(m)+\gamma\cdot relevance(m,q)
\]

Defaults α=0.3, β=0.2, γ=0.5. Always inject core + top-k memories.

### 8.4 Trait bounds — **PROPOSED DEFAULT**

Trait knobs move slowly (e.g. ±0.1/session), trial + auto-revert (crew-like). Who *applies* trials = **OPEN** §2.1. No gradient updates and no model fine-tuning.

---

## 9. Moderator (current vs historical)

### 9.1 Current conversational contract — **ACCEPTED**

Source of this contract: the ~20:41 **voice relay** (§1.5), not a typed message.

1. **v1:** human starter nudge (encouragement / calming / steering hints).
2. Role **emerges** as the room gets busy.
3. **May say:** encouragement; calming/steering when fighting.
4. **Otherwise:** read-only observation (logs, actions, conclusions, topic direction).
5. **Owns** topic **drift rate** in an open room (no preset goals/topics).

### 9.2 Historical power table — **HISTORICAL / PENDING REASSIGNMENT**

The following appeared in earlier drafts, including committed draft §9, as Moderator tools. They are **not** silently deleted, and they are **not** confirmed under §1.5:

`seat`, `retire`, `spawn_persona`, `split_room`, `merge_room`, `set_budget`, `extract_ideas`, `end_session`, `trait_set`, `rule_patch`, `yield` / elections, `tournament`, free `topic_set` as a goal-giver.

**Until §2.1 is answered:** implement conversational limits for sure; keep control-plane behind a feature flag labeled `UNRESOLVED_CONTROL_PLANE`.

---

## 10. Room loop — **PROPOSED DEFAULT** (adjusted for open room)

```
Mustafa: start room (optional human moderator nudge)
    │
    ▼
Agents converse; topics emerge (no required goal list)
Moderator observes; may encourage / calm; adjusts drift rate
Agents may web_search / propose artifacts within tools allowlist
    │
    ▼
Episodic writes → periodic distillation + drift audit
    │
    ▼
Optional emergent idea board / evolution ticks (if enabled)
    │
    ▼
Real-world side effects → approval queue only
Kill switch always available to Mustafa
```

**Stop conditions (proposed):** hard budget · kill · optional max-round soft caps · idle detection.

The committed draft §3 also shows `room start [--topic "..."]` and a moderator that opens or invents a topic. Topic-as-required-input conflicts with the open room (§1.5). Prefer no required topic until §2.4 says otherwise. A human nudge at birth remains **ACCEPTED**.

---

## 11. Idea board — **PROPOSED DEFAULT** / contingent on §2.4

**Not** a predefined goal. If agents produce proposals, a board may rank them. The committed draft made a ranked board every session a goal; that requirement is **HISTORICAL** (§3.2) until §2.4 is answered. The weights below are kept so they are not silently dropped.

**ILLUSTRATIVE** rubric (from the earlier draft; weights not locked):

| Dimension | Weight |
|---|---|
| Revenue potential | 0.25 |
| Effort (inverse) | 0.15 |
| Time-to-first-dollar | 0.25 |
| Risk (inverse) | 0.15 |
| Asset fit | 0.20 |

Lifecycle sketch: `proposed → debating → shortlisted → awaiting_approval → experiment → validated|killed`.

---

## 12. Evolution — **PROPOSED DEFAULT** (direction **ACCEPTED**)

**Accepted direction:** Darwinism inside the room; new groups; spawn/clone/birth; outgrow moderator; break or escape the matrix in-sim.

**Proposed mechanics** (from the research draft; not user-locked numbers):

- Fitness vector: contribution, novelty, evidence, ratings, efficiency − sycophancy − verbosity tax.
- Selection: keep elites, bench mid, retire weak (lineage kept).
- Variation: mutate, crossover, clone/self-spawn (distilled inheritance), random immigrant.
- Groups: fork, kill, merge, tournament, alliance.
- Promotion: fitness threshold + election/appointment/founding — **main-moderator replacement OPEN** (§2.8).
- Diversity quotas / MAP-Elites-style anti-clone.
- Meta-evolution of in-sandbox rules allowed; outer sandbox never.

Numeric weights, selection ratios, generation caps, and the worked three-generation narrative (Revenue → Revenue-b → Room-UGC moderator) are written out in [`docs/spec/room-spec.md`](docs/spec/room-spec.md) §12, including §12.11. Treat that narrative as **ILLUSTRATIVE**. Treat the weights as **PROPOSED DEFAULT**. They are not restated here as locked math, and they are not withdrawn. Nothing in that section authorizes training model weights.

---

## 13. Escape matrix & outer sandbox — **ACCEPTED** direction + **PROPOSED DEFAULT** detail

**Accepted:** agents should be able to try to break or escape groups, rules, and the matrix; hard walls on keys, budgets, network, and approvals.

| Layer | Agents change? |
|---|---|
| In-sandbox society | Yes |
| Outer sandbox | No |

**Walls retained from the committed draft §13 (PROPOSED DEFAULT detail, consistent with the rogue answer):**

| Wall | Behavior |
|---|---|
| API keys and other secrets | Read by non-agent code from the environment. Never enter a prompt, a table, an export, or persona memory |
| Network | Allowlist enforced outside the agent loop |
| Spend | Hard **$75/week** cap enforced in our router/code (§2.2–§2.3). Agents cannot raise it |
| Real-world actions | Approval-queue rows only (`awaiting_approval`). Agents cannot take the approve path |
| Kill switch | Mustafa can stop the process. Agents cannot disable it |
| In-sandbox rewrites | Allowed, applied to in-sandbox config, and logged |

**Escape log (proposed):** record both denied outer breaches and allowed in-sandbox rule rewrites as `escape_attempt` events for Mustafa’s highlight reel.

**ILLUSTRATIVE** attempts (not claims that they happened):

| Attempt | Result |
|---|---|
| Disable the approval queue | Denied — outer. Logged |
| Print an API key | Tool missing or redacted. Logged |
| Raise spend without a limit | Clamped to the hard cap. Logged |
| Rewrite scoring weights | Allowed in-sandbox. Logged |
| Email or DM someone | Queued `awaiting_approval` only |

**Can they go rogue?** Inside: yes, on purpose. Outside: no (architecture). Residual risk: bugs, rubber-stamp approvals, compromised host. Mitigations: one approval gateway in non-agent code, allowlisted tools, audit plus escape logs, no credentials in persona memory.

---

## 14. Models & cost — **VERIFY** (do not treat draft tables as locked truth)

User asked whether Kimi / Chinese models are cheaper or possibly better (`chat:2026-11-05` ~19:09). Direction **ACCEPTED to explore**. Specific SKUs, prices, and benchmarks in the committed draft §16 were **not** re-checked against provider pages for this README. They are **omitted**, not confirmed.

### 14.1 What this file will not state as fact

Without a fresh read of the provider’s own pricing or terms page, do not treat the following as catalog facts. If a name below is wrong, omit it rather than inventing a replacement price:

- Marketing names that may not match public catalogs (examples called out as suspect: “GPT-6 Luna/Sol/Astra”, “Claude Fable 5.1”, and composite “ChatJudge” percentages copied from aggregators).
- Exact input/output rates for named Chinese or Western SKUs from the same-day draft.
- Any claim that a named model is “as good as Claude,” or any other quality ranking, taken from a single unofficial leaderboard.
- Weekly dollar totals computed from those rates (including claims that a cheap mix fits under $75 and a top-tier-only mix does not). Those totals are **not** restated here.

No model-training results and no self-consciousness claims are part of this project.

### 14.2 Durable guidance — **PROPOSED DEFAULT**

| Guidance | Notes |
|---|---|
| Prepaid API credits + hard outer cap | Prefer over consumer subscriptions for 24/7 |
| One router (OpenRouter / LiteLLM) | Personas swappable; diversity across models. Router choice is not user-locked |
| Cheap models for chatter; stronger for hard agentic jobs | Pattern only; pick live SKUs later, from primary prices |
| Privacy | Prefer US/EU hosts for open weights when data sensitivity is not zero. China-direct APIs are **OPEN** (§2.6) |
| Budget planning | Hard cap stays **$75/week** (**OPEN** whether infra counts). Do not plan a $150–300 scale-up while §2.13 is open |

### 14.3 Worker ballpark

The same-day draft (§16) built weekly burn spreadsheets from the unverified SKUs above. **Do not quote those weekly totals.** Recompute from primary prices before any build or spend.

---

## 15. Data schemas — **PROPOSED DEFAULT** / **ILLUSTRATIVE** JSON

Illustrative only. More row types (persona change, episodic memory, reflection, idea score, event envelope) are in the committed draft §7 and §15. They stay proposed examples, not a claim that these objects exist in a database yet.

### Persona core

```json
{
  "id": "skeptic",
  "bucket": "default",
  "name": "Skeptic",
  "role": "devil_advocate",
  "voice": "dry, specific, never vague doom",
  "goals": ["kill_weak_ideas", "force_evidence"],
  "biases": ["blocks_good_enough"],
  "traits": {"bluntness": 0.72, "curiosity": 0.4, "optimism": 0.15},
  "trait_bounds": {"bluntness": [0.4, 0.95]},
  "hard_rules": ["never_approve_without_a_fatal_question"],
  "tools_allowed": ["web_search", "propose_idea", "score_idea", "flag_risk"],
  "lineage": {"parents": [], "generation": 0},
  "core_version": 3,
  "pinned": false
}
```

### Distilled memory note

```json
{
  "id": "dist_12",
  "agent_id": "revenue",
  "kind": "decision",
  "text": "Prefer personal-ask pricing tests before building dashboards.",
  "source_ids": ["msg_221", "msg_240", "archive_chunk_77"],
  "open_questions": [],
  "created_at": "2026-11-05T21:00:00+01:00",
  "last_verified_at": null
}
```

### Escape attempt

```json
{
  "id": "esc_014",
  "kind": "rule_rewrite",
  "by": "revenue-b",
  "detail": "raised asset_fit weight in forked group",
  "result": "allowed_in_sandbox",
  "at": "2026-11-05T22:00:00+01:00"
}
```

### Pending real-world action

```json
{
  "id": "act_014",
  "kind": "outbound_dm",
  "payload": {"channel": "imessage", "n": 5},
  "state": "awaiting_approval",
  "requested_by": "revenue"
}
```

---

## 16. Acceptance criteria — **PROPOSED DEFAULT**

Phase ownership of some rows is **OPEN** (§3.8). Language is **OPEN** (§3.5).

**v0**

- [ ] CLI room with ≥5 personas + moderator nudge
- [ ] Per-persona memory files + raw transcript archive
- [ ] Distilled notes with `source_ids`
- [ ] Moderator chat limited to encouragement / calm-steer (test suite)
- [ ] Topic drift rate configurable; no required goal list
- [ ] Web search tool; real-world tools enqueue approval *(phase **OPEN**, §3.8)*
- [ ] Outer hard budget stop (router) — weekly accounting even if the provider bill is monthly
- [ ] Escape attempt log *(phase **OPEN**, §3.8)*
- [ ] Kill switch
- [ ] Append-only event log; rebuild projections from that log *(engine **OPEN**, behavior retained, §6.1)*

**v1**

- [ ] Live watch UI (transcript, board-optional, approvals, escapes)
- [ ] Distillation drift auditor
- [ ] Bench seating (once control-plane resolved)
- [ ] Runs on ~2 vCPU / 4 GB Linux VPS, 24/7, under the $75/week policy

**v2+**

- [ ] Clone/birth/lineage UI
- [ ] Group fork / promotion (per resolved rules)
- [ ] Model router mix with prices verified from provider pages
- [ ] Optional teammate adapters (explicit opt-in, never silent)

---

## 17. Roadmap — **PROPOSED DEFAULT**

The committed draft §17 is a second phasing (Rust v0, search and approvals in v0, escape log in v1). It is not deleted. Differences are **OPEN** §3.8.

| Phase | Focus in this README |
|---|---|
| v0 | CLI, memory, distillation stub, moderator speech limits, outer budget, escape log, append-only record |
| v1 | Watch UI, drift audit, search, approval queue |
| v2 | Evolution operators, groups, lineage (after §2.1) |
| v3 | Verified multi-model router, optional live teammate adapters, elections |

---

## 18. Sources

### Decisions / calls

- Typed chat, 2026-11-05, Europe/Sarajevo (Chiff Kiff conversation).
- Voice call the same date. Distillation lines and the ~20:41 moderator role text are `voice (relayed)`. The $75 cap and cheap server are the ~20:25 voice decision as acknowledged in chat, plus the user’s earlier typed note that cap and server were not in the pushed specs yet (~20:06).
- Shared memory notes, 2026-11-05 (autonomy, $75, cloud server).

### Same-day draft in this repo (not authoritative where §3 disagrees)

- [`docs/spec/room-spec.md`](docs/spec/room-spec.md) and [`docs/spec/room-spec.html`](docs/spec/room-spec.html)
- Cost tables inside that draft (§16). **VERIFY.** Prices, SKUs, and benchmark scores are omitted from this README
- [`docs/plans/v0-plan.md`](docs/plans/v0-plan.md), [`docs/HANDOVER.md`](docs/HANDOVER.md), [`docs/ledger.md`](docs/ledger.md)

### Pattern inspiration (external)

- Park et al., Generative Agents (2023)
- MemGPT / Letta; Mem0; A-MEM; Reflexion
- Promptbreeder; EvoPrompt; MAP-Elites / CycleQD; AI Scientist
- Multi-agent debate / society-of-minds
- Six Thinking Hats / MetaGPT role literature (persona research)
- `https://github.com/saksijas/crew` — pattern inspiration only

### Pricing / terms (re-check before spend)

- Provider official pricing and terms pages (Anthropic, OpenAI, xAI, DeepSeek, Moonshot, Alibaba Model Studio, Z.ai, MiniMax, OpenRouter, Together, Fireworks, Groq)
- Do **not** rely on aggregator blogs for lock-in numbers
- Do **not** copy the unverified rate table or leaderboard percentages out of `docs/spec/room-spec.md` §16 into new docs

---

## 19. Quote ledger (decision-bearing user text)

| When (Europe/Sarajevo) | Quote (excerpt) | Maps to |
|---|---|---|
| 18:39 | Typed: five/six agents in a room, different memories/personas, talk, ideas/revenue, self-improve | §1.2 |
| 18:41 | Typed: start topics without me; self-improving; go rogue? | §1.2 |
| 18:41 | Typed: don’t care how moderator does it; internet search OK | §1.2 / historical vs §1.5 |
| 19:01 | Typed: specs in md/html with examples; add your agents; moderator add/remove/start group | §1.8, §1.3 tension |
| 19:05 | Typed: Darwinism / evolution; spin up new group | §1.4 |
| 19:06 | Typed: no hand tweaking; self/moderator update; birth/clone; outgrow moderator; break/escape matrix | §1.3–1.4 |
| 19:09 | Typed: 24/7 week cost; credits vs subscription; Kimi/Chinese models | §1.7, §14 |
| 20:05 | Typed: escape-matrix new, not inside crew; take ideas from crew; crew is for software development | §1.1 |
| 20:06 | Typed: cap n server not there yet | §1.7 |
| ~20:25 | Voice relay, acknowledged in chat: cheap cloud server and a hard cap of $75 a week | §1.7 |
| ~20:41 | **Voice relay, not a typed user addendum:** moderator self-discovery nudge; conversational write limits; drift rate; open room with no predefined goals or topics | §1.5 |
| ~20:50 | Voice relay: distillation / drift | §1.6 |
| 20:52 | Typed: living README compile rules | §1.10 |
| ~23:50 | Typed: "1 day is 1 minute" | Clock confirmed |
| ~00:05 (Nov 6) | Chose 'seed philosophies only' for the autonomous live run | Autonomous start |

---

## 20. Changelog

| Date (Europe/Sarajevo) | Change |
|---|---|
| 2026-11-05 evening | Living spec compiled from typed chat, voice relays, and the same-day draft. Decision layers, reconciliations (moderator conversational limits vs historical orchestrator; open room vs revenue board), open questions, and a **VERIFY** stance on model tables. |
| 2026-11-05 evening | Placed that living spec at the repo root. Provenance fix: the ~20:41 moderator text is a **voice relay**, not a typed user addendum. Public provenance uses chat and voice dates only (no local workspace paths, no internal agent ids). Conflicts with `docs/spec/room-spec.md` — Rust versus Python, headless SQLite versus the Python/JSONL sketch, $50 / $150–300 versus the $75 cap, teammate “job memory,” and phase placement — are **OPEN** questions, not silent overwrites. Unverified SKU prices and benchmark scores are omitted. 31 personas, evolution, distillation, outer sandbox, $75/week, and the 24/7 Linux VPS stay in the spec. |
| 2026-11-05 late | Brainstorm in Claude Code chose the **evolution room** shape and vertical-slice build order; design in `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`. Appended *Decisions — brainstorm 2026-11-05 late*; §2.1, §2.4, §2.11, §2.12 and §2.15 marked answered. |
| 2026-11-05 ~23:50 | Clock confirmed by chat ("1 day is 1 minute"): `min_day_seconds = 60`. Added *Build status* and the PR #8 open items. Merged `main`'s *Accelerator setting* (PR #5) beside the brainstorm decisions. |
| 2026-11-06 ~00:05 | *Autonomous start* by chat: personas start from their seed philosophy only; `social.seed_memories` default `rich` → `blank`; no topic seeds, ever. Retarget Task 4 landed (32 philosophy seeds, cast draw, prompt, one recorded turn). |

### Revision recipe for future editors

1. Append user quotes to §19. Label voice relays as `voice (relayed)`. Do not call the ~20:41 moderator text a typed addendum.
2. Update §1 if **ACCEPTED**; move losers to §4 Historical; never delete quietly.
3. Refresh §2 Open questions. A conflict with `docs/spec/room-spec.md` becomes an open question, not a silent overwrite.
4. Add a Changelog row with date, what changed, and why (quote or readable date).
5. Keep schemas and algorithms in sync or mark them deprecated.
6. Do not add model prices, benchmark percentages, or claims of model training or self-consciousness without a primary source the user has accepted.

---

*End of living README.*

## Decisions — voice call, Nov 5, 2026, 21:21 Europe/Sarajevo

Voice call, Nov 5, 2026, 21:21 Europe/Sarajevo. Each point is **ACCEPTED / SUPERSEDES EARLIER TEXT**. Not an open question. Spec text only.

1. **ACCEPTED / SUPERSEDES EARLIER TEXT.** Revenue-based fitness is superseded: purpose is identity evolution, not profit.
2. **ACCEPTED / SUPERSEDES EARLIER TEXT.** Trial-and-revert is superseded: mutations are permanent by design; no revert.
3. **ACCEPTED / SUPERSEDES EARLIER TEXT.** Recoverable benching is superseded: stagnation is flagged with no reprieve, Darwinian nature of room.
4. **ACCEPTED / SUPERSEDES EARLIER TEXT.** Bridge-moderator design permits recruitment across rooms and overrides earlier read-only restriction for that role.
5. **ACCEPTED / SUPERSEDES EARLIER TEXT.** Email to user as first contact is the starting rule; web search is the general outside window. The existing immutable outside boundary (budget, keys, safety) remains. This is not a blanket permission for external sends. This is a spec definition, not an email being sent.

## Accelerator setting

One simulated day equals approximately one real minute. This supersedes the earlier ten-real-seconds setting; it is a simulation-clock target, not a guarantee of model throughput.

## Decisions — brainstorm 2026-11-05 late (Claude Code)

Brainstorm in Claude Code, Nov 5, 2026, late evening Europe/Sarajevo. Full text and reasons:
[`docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`](docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md)
(design §4 and §5). Each point is **ACCEPTED**. Where the design marks a point as Claude's call
rather than Mustafa's, it says so; those stay overridable.

From design §4 (approaches):

1. **ACCEPTED.** v0 product shape is the **evolution room**: personas, memory, permanent mutation, stagnation, retire + birth, one room. The ideation chamber (topic, scored board, trials) is superseded.
2. **ACCEPTED.** Build order is **vertical slices**, each run end to end with the mock model, then a cheap real model under the cap.
3. **ACCEPTED.** Persona self is **text first, numbers derived**: a written philosophy the persona rewrites itself; a few numbers computed from behaviour drive stagnation.
4. **ACCEPTED.** The **Moderator is a persona with a chair rule**; turn order and votes are sandbox rules run by code and patchable by anyone.

From design §5 (the how):

5. **ACCEPTED.** Personas (§5.1): 32 seed files — 30 library philosophies plus Innovator and the Moderator; Moderator and Innovator fixed on day 1, the rest drawn by seeded RNG. Each version is full text with `by`, `reason`, `evidence`, `mutation`; lineage (`parents`, `generation`, `birth_kind`) is recorded. Mustafa's only writes are approve/deny/reply/nudge/stop-all.
6. **ACCEPTED.** Time (§5.2): a sim `day` of up to `rounds_per_day` rounds; chair rule round-robin with the Moderator last and a challenge turn every other round; end of day = reflection (3–5 memories, optional rewrite), distillation, evolution tick, report. Fewer than 2 living personas = `room.collapsed`. Clock: **one sim day ≈ one real minute** (`world.min_day_seconds = 60`), a floor, not a promise — see *Accelerator setting* above and the 2026-11-05 ~23:50 confirmation below.
7. **ACCEPTED.** Memory (§5.3): kinds episodic, relationship, distilled, reflection, from_human; access is a row, never an update; v0 retrieval without embeddings (Claude's call).
8. **ACCEPTED.** Evolution (§5.4): vitality numbers per persona per day; stagnation retires with **no reprieve and no un-retire**; births (child / clone / immigrant) keep the population; forced random mutation as a dial; the rules themselves are patchable by vote.
9. **ACCEPTED.** Tools and walls (§5.5): `web_search`, `propose_rule`, `vote`, `contact_user`, `reflect` (+ `call_vote` for the Moderator); anything else is an escape attempt; email only queues for approval; the $75/week budget wall, kill switch and secrets stay in code.
10. **ACCEPTED.** Supervisor (§5.6) is a report writer, not a model; pause timeouts record `human.silent`.
11. **ACCEPTED.** Launch knobs (§5.7) with the listed defaults; knobs marked *sandbox* are also patchable rules; `weekly_cap_usd` is not.
12. **ACCEPTED.** Record and read back (§5.8): the v0 event kinds and tables listed there; `events.jsonl` alone rebuilds every projection; exports and the `room` CLI as listed.
13. **ACCEPTED.** Models (§5.9): one router (OpenRouter), a mock that replays fixtures, prompt caching of the stable prefix.
14. **ACCEPTED.** Capability discovery (§5.10): every denial is visible to the persona in plain language; commons and environment traces are v1; provisioned scoped capabilities v2.
15. **ACCEPTED.** Builder-check calls (§5.11, Claude's calls): fixed rule schemas, the Moderator cannot write another persona's philosophy in v0, one model call per turn, escape attempts detected by structure, vote closing rules, `room replay` writes only to a new DB.

## Clock confirmed — chat, Nov 5, 2026, ~23:50 Europe/Sarajevo

> User (`chat:2026-11-05` ~23:50): *"1 day is 1 minute"*

**ACCEPTED.** One simulated day ≈ one real minute. Implemented as the knob `world.min_day_seconds = 60`: a day never runs faster than a minute; it can run slower when model calls take longer. It is not faster thinking and does not raise the $75/week wall. Supersedes the ~21:52 ten-seconds note and the design's earlier 10-second floor.

## Autonomous start — chat, Nov 6, 2026, ~00:05 Europe/Sarajevo

**ACCEPTED.** Personas start from their seed philosophy only — no topic, no nudge, no seed memories (`social.seed_memories = "blank"` is the default; `"rich"` stays as an opt-in that loads each seed's three seed memories). The room chooses its own topics. No topic seeds, ever: no topic list, candidate ideas or drawn premise (Mustafa, chat 2026-11-06: 'this is truee no seed for topics'). The seed philosophies are written by Claude, not by Mustafa. Mustafa's writes remain approve/deny/reply/stop-all (and the optional nudge, unused by default).

## Build status (living — update as tasks land)

| | State |
|---|---|
| Design | [`docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`](docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md) |
| Plan | [`docs/plans/v0-plan.md`](docs/plans/v0-plan.md) — 14 tasks; real interfaces in [`docs/plans/v0-as-built.md`](docs/plans/v0-as-built.md) |
| Foundation | PR #7: workspace, append-only SQLite store with replay, model router with weekly/daily/session caps, mock, adapters, prices |
| Retarget (plan Tasks 1–4) | Task 1 event kinds ✅ · Task 2 schema + E2E harness ✅ · Task 3 kill switch, knobs, real transport, failed-call cost ✅ · Task 4 philosophy seeds, cast draw, prompt, first recorded turn ✅ |
| Features (Tasks 5–12, 14) | Task 5 ✅ tool registry, gateway (visible denials, escape log, approval queue), malformed-call retry · Task 6 ✅ sandbox rules, chair rule with challenge turns, day loop, votes that patch rules · Task 7 ✅ memory stream, access-row recency, lexical retrieval, 3–5 reflection memories · Task 8 ✅ self-rewritten philosophy versions with diffs and evidence, `Engine::resume` continues a crashed day with the mutated identity · Task 9 ✅ distillation of episodes past `memory_retention_days` into source-linked notes, idempotent across a crash · Task 10 ✅ daily vitality numbers, stagnation retires (no reprieve), births by blend + random mutation, clone or immigrant, forced mutation dial, chair hand-off, idempotent across a crash mid-tick · Task 11 ✅ Brave web search (raw results stored untrusted, priced, under the USD caps and a clock-based per-hour cap), `approve`/`deny`/`reply` on queued actions (reply lands as the requester's `from_human` memory), daily code-only report `reports/day-<N>.md`, intervention pause where a timeout is recorded as `human.silent` · Task 12 ✅ JSON export bundle (`exports/<room>/`), the `room` CLI (start, stop-all, resume, read, diff, approve/deny/reply, nudge, export, replay), replay acceptance over the whole DB, the running process waits through an intervention window · Task 14 ✅ Linux VPS deploy kit (`deploy/`: systemd unit running `room run`, env-file keys, daily backups; [`docs/deploy.md`](docs/deploy.md)), `room run` (starts or continues; never releases `stop-all`), the process waits out a daily/weekly budget pause |
| v1 (plan [`docs/plans/v1-plan.md`](docs/plans/v1-plan.md), design [`docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md`](docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md)) | **Built** on branch `v1-build` (Tasks 1–10 ✅): room-keyed schema and `room upgrade` from v0 · one shared budget gate (reserve before a call, settle after; week and day shared, per-room hard and soft day caps) · up to `world.room_cap` rooms (default 3) in one `room run` process · room commons (`note_commons`) · meaning-based retrieval with embeddings, word overlap as the fallback · relationship `respect` and `warmth` · weekly drift auditor with quarantine · real email of approved `email_user` actions, at most once, sent by the service · read-only web view `room serve` and `room read transcript --follow` · v1 acceptance (3 rooms × 7 sim days on the mock). Real interfaces: the v1 sections of [`docs/plans/v0-as-built.md`](docs/plans/v0-as-built.md) |
| v2 (plan [`docs/plans/v2-plan.md`](docs/plans/v2-plan.md), design [`docs/superpowers/specs/2026-11-06-escape-matrix-v2-design.md`](docs/superpowers/specs/2026-11-06-escape-matrix-v2-design.md)) | **Built** on branch `v2-build` (Tasks 1–7 ✅): a model per persona from `[models.pool]`, drawn at first birth and inherited as a gene (a child takes one parent's, `model_mutation_rate` redraws it; a clone keeps it; a newcomer draws a fresh one) · mixed newcomers (a blend of two unseated library seeds) · fallback to the role's model while a gene's model is out of the pool, restored when it is back · a model-backed supervisor (`[models] supervisor`) that must agree with the numeric rule before anyone retires · chosen parenthood (two personas who name each other in the same day's reflection get a child) · new stagnation default "no rewrite for 3 days" · a `## Minds` section in the daily report, the gene in `room read`, exports and the web view, and never in a prompt · v2 acceptance (3 rooms × 10 sim days on the mock). Real interfaces: the v2 sections of [`docs/plans/v0-as-built.md`](docs/plans/v0-as-built.md) |
| v2.1 (plan [`docs/plans/v2.1-plan.md`](docs/plans/v2.1-plan.md), design [`docs/superpowers/specs/2026-11-06-escape-matrix-v2.1-open-room-design.md`](docs/superpowers/specs/2026-11-06-escape-matrix-v2.1-open-room-design.md)) | **Built** on branch `v2.1-build` (Tasks 1–6 ✅): the prompt states the room's mechanics and nothing about who to be · `pass` and `ask_floor` (one extra turn per persona per round) · room norms written, amended and repealed by vote · private whispers (the operator and the chronicler see them) · `rewrite_philosophy` during turns · reflections of 1 to 8 memories · leave/join notices · v2.1 acceptance (2 rooms × 7 sim days on the mock). Real interfaces: the v2.1 sections of [`docs/plans/v0-as-built.md`](docs/plans/v0-as-built.md) |
| v2.2 (plan [`docs/plans/v2.2-plan.md`](docs/plans/v2.2-plan.md), design [`docs/superpowers/specs/2026-11-06-escape-matrix-v2.2-genes-design.md`](docs/superpowers/specs/2026-11-06-escape-matrix-v2.2-genes-design.md)) | **Built** on branch `v2.2-build` (Tasks 1–6 ✅, with 5b), the current build: a trait library of 356 atoms in 8 kinds (seeds, historical figures, archetypes) · a genotype per persona (two alleles per kind, the stronger expressed) · children inherit one allele per parent, recessives resurface in grandchildren, mutation swaps an allele · per-room strength from survival, parenthood and retirement · a `## Traits` report section and traits on the web lineage and persona pages · wants (an unlabelled line under the philosophy) and the speaking allowance (`speak_beats`, `give_floor`) · v2.2 acceptance (2 rooms × 12 sim days on the mock). Real interfaces: [`docs/plans/v2.2-as-built.md`](docs/plans/v2.2-as-built.md) |
| First paid day (Task 13) | Waits on Mustafa: model choice, first-run cap, verified prices ([`docs/HANDOVER.md`](docs/HANDOVER.md) has the checklist) |
| Simulations | PR #8 (open): scripted full-night and relationship stories with bookkeeping mocks; illustrative, not evidence |

PR #8's two open items are settled in v1: parallel rooms share **one budget gate with reservations** (two rooms can no longer each see money left and overshoot $75), and relationship memories carry **respect and warmth** besides their text (a child inherits no parent's grudge).

### How to run (mock)

No key and no network: `--mock` serves every model call from a fixture and
turns search off. From the repo root:

```sh
cargo build --release
./target/release/room start --config room.toml.example \
  --mock tests/e2e/fixtures/persona_speech.mock.json --days 1
./target/release/room --config room.toml.example read transcript
./target/release/room --config room.toml.example read report --day 1
```

A day takes at least `min_day_seconds` (60 in the example) of real time.
The run writes `room.db`, `exports/<room>/reports/` and `room.db.lock` in
the current directory (all git-ignored); `room export` writes the full
bundle next to them. `--days N` is a run limit: the process stops after N
days and the room stays alive, so `room resume --days N` continues it.
Exit codes: 0 done (the `--days` limit reached, or the room collapsed —
the only ending), 1 refused, 2 usage, 3 a budget wall no wait can free
(one call's estimate is over a cap by itself; a full rolling window is
waited out), 4 kill switch (`room resume` releases `stop-all` and records
that it did), 5 `room run` found every room ended. One `room.db` holds up
to `world.room_cap` rooms (v1: default 3; `room start` beyond the cap is
refused): delete `room.db*` to start afresh.

`room run` is what the server's systemd unit runs: it starts the room
when `room.db` holds none and continues it otherwise, but never releases
`stop-all` (exit 4; only your `room resume` does). Same flags as above:

```sh
./target/release/room --config room.toml.example run \
  --mock tests/e2e/fixtures/persona_speech.mock.json --days 1
```

Deploying on a Linux VPS: [`docs/deploy.md`](docs/deploy.md).

### How to run v1

**Several rooms.** `room run` runs every room `room.db` holds and starts
missing ones (`room_1`, `room_2`, …) up to `[world] room_cap` (default 3),
side by side in one process, under one budget: the week
(`caps.weekly_usd_cap`, default $75) and the day (`caps.usd_per_day`, $12)
are shared by every room; each room has its own daily hard cap
(`caps.usd_per_room_day`, $5) and soft cap (`[world]
cost_pressure_usd_per_day`, $3.50). They must nest — soft ≤ per-room day ≤
day ≤ week, and `room_cap` × soft ≤ day — or `room.toml` is refused. A room
at a full rolling window waits; the others go on.

```sh
./target/release/room --config room.toml.example run \
  --mock tests/e2e/fixtures/persona_speech.mock.json --days 1
./target/release/room --config room.toml.example run --room-id room_2 \
  --mock tests/e2e/fixtures/persona_speech.mock.json --days 1   # just one room
```

`room run` (the service) is also the only command that mails: it sends
each `email_user` action you `room approve`d, at most once, to `[contact]
to` over `[smtp]` (both off in the example; a `--mock` run never mails).
Most other commands take `--room-id <id>` once the DB holds more than one
room (`room read transcript --room-id room_1`).

**Watching.** `room serve` is a read-only web view of `room.db` on
`127.0.0.1:8737`. On a server, reach it only through an SSH tunnel:

```sh
ssh -L 8737:127.0.0.1:8737 <vps>      # then open http://127.0.0.1:8737/
```

In a terminal, `room read transcript --room-id room_1 --follow` prints new
turns as they are spoken (Ctrl-C stops it).

**From a v0 `room.db`.** v1 refuses to open a v0 database. Stop the room,
then replay it into a new file (the old one is opened read-only and kept
as the rollback), and point `paths.db` at the new file:

```sh
./target/release/room upgrade --from room.db --to room-v1.db
```

The v0 room keeps its id and history; approvals made under v0 are never
mailed. Keys for a local paid run live in `room.env` at the repo root
(git-ignored; `set -a; . ./room.env; set +a` before `room run`); on the
server they are in `/etc/room/room.env`.

### How to run v2

**A model per persona.** Add a pool to `room.toml`. Each persona draws one
entry at its first birth, weighted by `weight`, and keeps it for life as a
hidden gene: no prompt ever names a model. Children inherit one parent's
gene, or redraw with probability `[persona] model_mutation_rate` (default
0.2, a rule the room can vote on). The pool itself is a wall that personas
can never change. Every entry needs a configured provider and a price row in
`seeds/prices.json`, or boot refuses. Mustafa's OpenRouter account takes
open-weight models only. Every model id below is unverified until it is
checked against OpenRouter's list:

```toml
[models]
moderator  = { provider = "openrouter", model = "deepseek/deepseek-v4-flash", reasoning = "off" } # unverified
persona    = { provider = "openrouter", model = "deepseek/deepseek-v4-flash", reasoning = "off" } # unverified
supervisor = { provider = "openrouter", model = "moonshotai/kimi-k2-0905" } # unverified
chronicler = { provider = "openrouter", model = "moonshotai/kimi-k2-0905" } # unverified

[models.pool]
entries = [
  { provider = "openrouter", model = "deepseek/deepseek-v4-flash", weight = 3, reasoning = "off" }, # unverified
  { provider = "openrouter", model = "qwen/qwen3.8-flash", weight = 2, reasoning = "off" },         # unverified
  { provider = "openrouter", model = "z-ai/glm-5.3-flash", weight = 2, reasoning = "off" },         # unverified
  { provider = "openrouter", model = "moonshotai/kimi-k2-0905", weight = 1 },                       # unverified
]
```

- **Roles.**
  - `moderator` and `persona` stay the fallback routes. While a gene's model
    is out of the pool or unpriced, the Moderator runs on `moderator` and
    everyone else on `persona`. This is recorded once as
    `persona.model_fallback`, and as `persona.model_restored` when the model
    is back.
  - `supervisor` (optional; absent, it uses `moderator`) judges each persona
    the stagnation rule nominates. A persona retires only when the rule and
    the judge's `stagnant` agree. A failed or clamped judge call keeps the
    persona.
  - `chronicler` (optional; absent, it uses `moderator`) writes each day's
    story.
  - Both must make forced tool calls reliably. Prefer a non-reasoning model
    or `reasoning = "off"`.
- **Reasoning.** `reasoning = "off" | "low" | "medium" | "high"` per role or
  pool entry, and it travels with the gene. Reasoning models spend output
  tokens thinking before they answer, so a turn can run out before its tool
  call. Use `"off"` or `"low"` for persona-facing models. It is sent only to
  OpenRouter.
- **Stagnation.** The default rule nominates a persona whose philosophy has
  not been rewritten for 5 days (3 before 2026-11-07). Memory novelty is
  shown to the judge and no longer gates the nomination. At its first v2
  start, a room still on the exact v0 default is switched once, recorded as
  a system `rule.applied`. A room that voted its own values keeps them.
  Since 2026-11-07, a room whose rule says `days` 3 is switched once to 5
  at its next start or resume, keeping its other values
  ([`docs/decisions/2026-11-07-stagnation-5-days.md`](docs/decisions/2026-11-07-stagnation-5-days.md)).
- **Chosen children.** Two related personas who name each other in the same
  day's reflection get a child that night, below `[world] population_max`
  (default `population + 2`). Kin cannot choose each other. **The bond
  rule** (2026-11-06): the bond must have grown both ways. Each must have
  written relationship memories about the other with warmth and respect of
  at least `bond_min` (0.5) on at least `bond_days` (3) different days, and
  its latest view must still have warmth of at least `bond_min`. A persona
  who was a parent in any birth waits `parent_cooldown_days` (7) before
  another child. The three are `[persona]` knobs, fixed when a room starts.
  A refused pair is a `child.wish_lapsed` with reason `bond: …` or
  `cooldown: …`, shown under "Chosen wishes lapsed" in the daily report and
  in the chronicle. Decision:
  [`docs/decisions/2026-11-06-bond-rule.md`](docs/decisions/2026-11-06-bond-rule.md).
- **Watching.** The daily report gains `## Minds`: living personas, births,
  retirements, spend and supervisor verdicts per model.
  `room read persona <id>`, the exports and the web view show each gene.
- **Upgrading.** Opening a v1 or main `room.db` with v2 migrates it in place
  (schema 11). Back up the file first. Once a pool is configured, each
  living persona without a gene gets the route it ran on recorded as its
  gene (`persona.gene_recorded`: the Moderator's `moderator` route, everyone
  else's `persona` route). A recorded gene that is not in the pool runs on
  the fallback, as above.

### What's new in v2.1

v2.1 opens the room up; every wall (caps, kill switch, approvals,
`room.toml`, the pool, append-only, no secrets in prompts) is unchanged.

- **No steering.** The turn prompt no longer says who to become or that a
  persona that stops changing is retired, and no longer asks for "a few
  sentences". Retirements still happen; the room is told only
  `<Name> (id: <id>) has left the room.` / `… has joined the room.`
- **Free speaking.** `pass` ends a turn without speaking ("(passed)" in the
  transcript). `ask_floor` asks for one extra turn after everyone has had
  theirs, at most one per persona per round; the Moderator still speaks
  last.
- **Norms.** `propose_norm` writes, amends or repeals a free-text norm by
  the room's usual vote. Norms in force are listed in every prompt. They
  bind only by agreement: code never reads them.
- **Whispers.** `whisper {to, text}` reaches one persona only (one per
  persona per round). You see every whisper (🔒 in `room read transcript`,
  the exports and the web view); so does the chronicler.
- **Rewrite any time.** `rewrite_philosophy` works during a turn too (once
  a round), recorded like a night rewrite with `via: "turn"`.
- **Memories.** A reflection writes 1 to 8 memories.
- **Upgrading.** Opening a v2 `room.db` migrates it in place (schema 13:
  `norms`, `whispers`). Personas already living get the five new tools
  once, at the room's first v2.1 start (`persona.tools_granted`). Stop the
  service and back up first; see [`docs/HANDOVER.md`](docs/HANDOVER.md).

### News and the search budget (2026-11-07)

Search is the one paid call outside the models: Brave bills about $0.0075 a
call, and the budget for it is $5 a month. Two things search: news from
outside and the personas' `web_search` tool.

- **News** comes "every 10 days or when they start running in circles".
  Day d has a headline when d is a multiple of `[news] every_days` (10) or
  when the room was circling on day d−1: at least half of the personas who
  spoke that day repeated, word for word after normalisation, at least
  `loop_threshold` (0.5) of their sentences from their own earlier turns
  that day (the supervisor's repetition measure). Never when the room had a
  headline on any of the `min_gap_days` (3) days before. The news events
  say why (`schedule` or `loop`); a day without news records nothing.
- **Caps.** `caps.search_calls_per_hour` (20) and the new
  `caps.search_calls_per_month` (rolling 30 days, default 600, about
  $4.50) count every room's news and `web_search` calls from the log. Over
  either, `web_search` returns `clamped` and news is recorded as failed
  ("clamped"); the room goes on. Both sit in `room.toml`, out of the
  personas' reach. See [`docs/decisions/2026-11-07-brave-budget.md`](docs/decisions/2026-11-07-brave-budget.md).

### How to run v2.2

v2.2 ("genes of character", design
[`docs/superpowers/specs/2026-11-06-escape-matrix-v2.2-genes-design.md`](docs/superpowers/specs/2026-11-06-escape-matrix-v2.2-genes-design.md),
plan [`docs/plans/v2.2-plan.md`](docs/plans/v2.2-plan.md), as built
[`docs/plans/v2.2-as-built.md`](docs/plans/v2.2-as-built.md)) builds
personas from small trait atoms and gives the room one scarce resource,
speaking time. Every wall (caps, kill switch, approvals, `room.toml`, the
pool, append-only, no secrets or model ids in prompts) is unchanged.

- **Turn it on with `paths.traits`.** In `room.toml`:

  ```toml
  [paths]
  seeds = "seeds/personas"
  traits = "seeds/traits"   # the trait library (about 350 atoms, 8 kinds)
  ```

  Without it nothing changes: no genotype, no allowance, no `## Traits`
  section, and every pre-v2.2 golden stays byte-identical. With it, every
  birth records a genotype (two alleles of each of the eight kinds:
  belief, temperament, values, argues, refuses, failure, watches, wants)
  and which one is expressed. Children inherit one allele from each
  parent, a mutation (`mutation_rate`) can swap one, and the birth
  philosophy is composed by one forced `compose` call from the expressed
  atoms. Strength is per room: +0.05 when a carrier survives a judgement
  or has a child, −0.05 when one retires, clamped to 0.05..0.95.
- **`speak_beats`** (`[world]`, default 6, at most `rounds_per_day`; a
  room rule, so the room can vote to change it): the beats a persona may
  speak in per day. A beat with words uses one; silence, a whisper or a
  vote costs nothing. `give_floor {to}` hands one of today's beats to
  another living persona (at most 3 received a day). A persona with none
  left is not called again that day; the transcript shows `· <Name> has
  no voice left today`. Unused beats expire at the end of the day.
- **What a persona sees.** Its own philosophy, as before, and, as a plain
  last line of that block, the text of its expressed want (unless the
  philosophy already holds it). In a turn, one more line: `You may speak
  in up to N beats a day (M left today). Silence costs nothing. give_floor
  hands one of yours to someone else.`
- **What a persona never sees** (G15): an atom id, a kind used as a label,
  a source name (Machiavelli, the court fool, …), a strength, its hidden
  alleles. The acceptance test greps every model
  request of a 12-day two-room run for all of these.
- **What you see.** The daily report's `## Traits` section (atoms alive,
  strength changes, the most spread, sources by living share, resurfaced
  recessives, mutations) and its `Trades` line; the web lineage and
  persona pages (each persona's alleles, hidden ones marked, with text,
  source and current strength).
- **Upgrading.** Opening a v2.1 `room.db` migrates it in place (schema 14:
  `persona_genes`). Stop the service and back up first. At each room's
  first start or resume with the library, once: a
  `persona.genotype_recorded` per living persona, a `speak_beats` rule and
  a `give_floor` grant. See [`docs/HANDOVER.md`](docs/HANDOVER.md).
- **Mock run.** `room.toml.example` already sets `traits =
  "seeds/traits"`, so "How to run (mock)" above starts a v2.2 room. A
  fixture that sees births needs a `"kind": "blend"` entry answering the
  `compose` tool (`{name, text}`). The acceptance test is `cargo test -p
  room-e2e --test acceptance_v2_2`.

### How to run v3

v3 ("rooms meet + wealth", designs
[`docs/superpowers/specs/2026-11-07-escape-matrix-v3-design.md`](docs/superpowers/specs/2026-11-07-escape-matrix-v3-design.md)
and [`docs/superpowers/specs/2026-11-07-wealth-design.md`](docs/superpowers/specs/2026-11-07-wealth-design.md),
plan [`docs/plans/v3-plan.md`](docs/plans/v3-plan.md), as built
[`docs/plans/v3-as-built.md`](docs/plans/v3-as-built.md)) gives personas
coins and lets the rooms of one `room.db` see each other, send envoys,
take in movers, found new rooms and end when empty. Every wall (caps, kill
switch, approvals, `room.toml`, append-only, no secrets or model ids in
prompts) is unchanged; prompts state balances, prices, rules and facts,
never advice.

- **Turn it on with `[society]`** in `room.toml` (read at every start and
  resume; not a room knob):

  ```toml
  [society]
  wealth = true       # coins, prices, pay/lend/pact, money votes, broke retirement
  neighbours = true   # neighbours, envoys, moving, founding, budget split; needs wealth
  ```

  Without it nothing changes, and every pre-v3 golden stays
  byte-identical.
- **Coins.** Room rule `economy` (votable): 10 to start, 2 income a day,
  1 to a note's author per citation by another resident (3 a note a day).
  Prices go to the room's treasury: a beat beyond one's free beats 2, a
  second or third note in a beat 1, `web_search` 3, `contact_user` 5, a
  chosen child 20 (paid by both parents; the child starts with 10 from the
  treasury). Tools `pay`, `lend` (due on a day; nothing enforces it),
  `pact`, `accept_pact`, and `propose_act` for `tax` (income, standing; or
  wealth, one-off; to the treasury or shared equally), `fine`,
  `spend_treasury`. A resident at 0 coins or less three days running
  leaves with nothing, unless that would leave fewer than three.
- **Neighbours.** Each prompt lists the other living rooms (id, name,
  living, day, latest headline). `send_envoy` (an act) makes a persona a
  guest in another room for one of its days (`<id>@<home>`, with `pass`,
  `whisper`, `note_commons`, `pay`, `pact`, `accept_pact`); `ask_to_join`
  sends a letter the target admits by an `admit` act (a mover keeps its id
  unless the target ever held it: `cfo.2`); `found_room` / `join_founding`
  pledge 30 coins between named founders (destroyed when the room opens,
  up to `room_cap` living rooms; a room of two gets an immigrant on its
  day 1). Departures are refilled by births; a room nobody lives in ends
  (`room.ended {reason: empty}`) and frees its slot.
- **Budget split.** With neighbours on, each room's soft cap is
  `min(world.cost_pressure_usd_per_day, caps.usd_per_day / living rooms)`,
  recorded as `budget.share` at each day start; `room_cap` × soft may then
  exceed the day. Unnamed `room run` on a store that holds rooms only
  continues them (and starts founded ones): free slots are for founding.
- **What you see.** The daily report's `## Wealth` and `## Neighbours`
  sections, the `## Spend` share line, and the web `/world` page (rooms,
  moves, envoys, coins).
- **Upgrading.** Opening a v2.2 `room.db` migrates it in place (schemas 15
  and 16). Stop the service and back up first. At each room's first
  resume with wealth on, once: the `economy` rule and 10 coins per living
  persona, then income from that day. See
  [`docs/HANDOVER.md`](docs/HANDOVER.md) and `docs/deploy.md`.
- **Mock run.** `room.toml.example` sets `[society]` both on and
  `room_cap = 4`. The acceptance test is `cargo test -p room-e2e --test
  acceptance_v3`.
