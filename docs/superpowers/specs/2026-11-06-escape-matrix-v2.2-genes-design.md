# escape-matrix v2.2 design: genes of character

Status: **approved in chat by Mustafa, 2026-11-06** ("yes, write it up"). It builds on v2 (model genes) and v2.1 (open room). Everything not named here is unchanged.

## 1. Why

Personas today are born whole: either as one of 32 seed philosophies, or as a model's blend of two parents' current texts. That has two limits:
- Nothing is inherited in parts.
- Nothing hidden can resurface.

Mustafa wants character to work like human genes:
- Small traits from a library, combined.
- The stronger trait is expressed.
- Hidden traits come back from grandparents.
- Selection decides which traits spread.

## 2. Decisions (Mustafa, 2026-11-06)

| # | Decision |
|---|---|
| G1 | **Uses.** Births are built from traits (genetics). The library grows beyond the seeds to fill missing kinds of minds. Reports show which traits survive. (Mustafa did not pick "design your own"; he never composes personas by hand.) |
| G2 | **Historical figures and archetypes contribute traits, not whole personas.** Examples: Machiavelli, da Vinci, a pope, a peasant, King Arthur, King James, Henry VIII. Each atom carries its source as a label. A born persona mixes atoms from many sources and becomes someone new. |
| G3 | **Human-like genetics.** Each persona carries two copies (alleles) of every trait kind. The stronger one is expressed and the other is carried silently. A child gets one copy from each parent, picked at random from that parent's two, so recessive traits skip a generation and resurface from grandparents. |
| G4 | **Genes, not rewrites.** A persona's philosophy text is how it lives its expressed traits, and it keeps rewriting that text freely. Children inherit the parents' genotype, not their rewritten text. Lived experience passes down only as distilled memories, which already exist. |
| G17 | **Wants and scarcity (Mustafa, 2026-11-06: "will they ever become interesting?").** An eighth trait kind, `wants`, gives each persona a motive: wealth, recognition, truth, revenge, safety, love, power, freedom, legacy, belonging. Its source atoms come from the seeds and from historical figures (Machiavelli: power, da Vinci: knowledge). The room also gets one **scarce shared resource** that personas must compete or bargain for: **seats**. The population is capped (`population_max`), so a chosen birth takes a seat. On top of that, each persona gets a small daily allowance of **speaking time**, counted in extra turns or words, which it can give to another persona, trade or hoard. These are mechanics, not topics: nobody is told what to talk about. |
| G5 | **Dominance evolves with survival.** An atom's strength rises when its carriers survive a judgement or have children, and falls when they are retired. Successful traits become more dominant over time. |

## 3. Builder calls (mine, open to veto)

| # | Call |
|---|---|
| G6 | **Eight trait kinds** (G17 adds `wants`); the original seven, matching the structure every seed already has: `belief`, `temperament`, `values`, `argues`, `refuses`, `failure`, `watches`. |
| G7 | **Library location and atom shape.** The library lives in `seeds/traits/*.json`. One atom is `{id, kind, text (first person, 1–2 sentences), source: {kind: seed\|historical\|archetype, name}, base_strength (0..1)}`. The text is a few lines, never a full paragraph. |
| G8 | **First library, about 300 atoms.** About 220 come from the 32 seeds (7 kinds each). About 80 come from historical and archetypal sources: Machiavelli, Leonardo da Vinci, a medieval pope, a peasant, King Arthur, King James VI/I, Henry VIII, Socrates, Diogenes, Joan of Arc, Cleopatra, a merchant, a monk, a court fool, a soldier, a scribe. Historical atoms describe documented or legendary characteristics, are written as first-person traits, and never claim to *be* the person. No living people are used. Mustafa reviews the library before it ships. |
| G9 | **Dominance is per room.** Each room evolves its own strengths, starting from `base_strength`. Strength is a projection derived from events (survival verdicts, births, retirements), so it is replayable and needs no editable state. The update: +0.05 per survival or parenthood of a carrier, −0.05 per retirement of a carrier, clamped to 0.05..0.95. |
| G10 | **Expression.** Expression is fixed at birth. For real inheritance (children, chosen births and mixed newcomers, G12), the copy with the higher current room strength is expressed; a tie is broken by the seeded RNG. Founders and upgraded seed-born personas do not use strength (G11, G14; ruling N3). Recorded in `persona.born` as `genotype: {kind: [allele_a, allele_b]}` and `expressed: {kind: atom_id}`. |
| G11 | **Founding a persona.** A seed founder's first allele per kind is its own seed atom. The second allele is a random library atom of the same kind, drawn by seeded RNG. The founder expresses its own seed atom of every kind and the drawn copy is always hidden (recessive), even when it is stronger; when the drawn copy equals the seed atom, the pair is homozygous and that atom is simply expressed (ruling N3). So founders carry hidden surprises that can resurface in descendants. A single-seed newcomer gets founder genes, so it also expresses its seed atoms. The founder's philosophy stays its seed text. |
| G12 | **Children, chosen births and mixed newcomers.** Each kind gets one random allele from each parent; for a newcomer the two "parents" are seeds. Mutation: with `mutation_rate`, one allele is replaced by a random atom of that kind. The birth philosophy is composed from the seven expressed atoms by one forced `compose` call (the existing blend machinery and role). Parents' distilled notes are inherited as memories, as today. |
| G13 | **Clones.** A clone copies the original's genotype and expressed set exactly, and its philosophy is the original's current text (as today). |
| G14 | **Upgrading existing personas.** At first v2.2 start, every living persona that has no genotype gets one recorded once (`persona.genotype_recorded`, from `system/genes`). A seed-born persona gets founder genes (G11): its seed's atoms, expressed, plus one random hidden copy. Any other persona (a child, clone or newcomer born before v2.2) copies its nearest seed ancestor's genotype and expressed set, which are that ancestor's seed atoms (ruling N3). The current philosophy text is left untouched. |
| G15 | **Prompts.** Personas never see trait ids, kinds, sources or strengths. They see only their own philosophy, as today. A test greps every prompt for atom ids and source names, as D46 does for model ids. |
| G16 | **Reports.** The daily report gains a `## Traits` section: atoms alive (expressed and hidden), strength changes that day, the most-spread atoms, sources by living share, and recessive traits that resurfaced today ("Machiavelli's belief came back in Kestrel from grandparent Innovator"). The web lineage page shows each node's expressed traits. |

## 3b. Builder calls after v2.1 (2026-11-07)

| # | Call |
|---|---|
| G18 | **The speaking allowance under beats.** v2.1 removed extra turns (`ask_floor`): every persona is asked once per beat. So the scarce speaking time of G17 becomes **beats you may speak in**. Each persona may speak in at most `speak_beats` beats a day (default 6 of `rounds_per_day` 10). Silence doesn't use one up. `give_floor {to}` hands one of today's remaining beats to another living persona, who can receive at most 3 a day. Everything is recorded, and unused beats expire at the end of the day. A persona with none left is not called. It still hears everything in its next called beat, and it is shown in the transcript as `· <Name> has no voice left today`. That also saves cost. The allowance is a room rule, so the room can vote to change it. |
| G19 | **Wants without the old chair.** The `wants` atom is shown inside the philosophy text and is never labelled. Recessive wants stay silent, as G16's "My call" says. |

## 4. Walls (unchanged)
- Caps and the gate.
- The kill switch.
- Approvals.
- The model pool.
- No topics or hints.
- Mustafa never edits a living persona.
- Append-only storage.
- Replay byte-equal.
- No secrets.

The library feeds births only.

## 5. Testing
E2E with the mock:
- Genotype recorded for every birth kind.
- A recessive trait resurfaces in a grandchild (seeded).
- The stronger copy is expressed in a child; a founder and an upgraded seed-born persona express their own seed atoms, the drawn copy hidden.
- A mutation swaps an allele.
- Strength rises and falls with survival and retirement, and replay is equal.
- Clones copy the genotype exactly.
- The upgrade records genotypes once.
- No trait id or source name appears in any prompt.
- The Traits report section appears.
- Library validation: every kind is covered, ids are unique, strengths are in range, no living people are named.

## 6. Open for Mustafa
- Reviewing the first library, especially the historical atoms.
- The strength step (±0.05) and its clamp.
- Whether hidden (recessive) traits should ever influence a persona's philosophy slightly, or stay fully silent. My call: fully silent until they are expressed in a descendant.
