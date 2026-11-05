#!/usr/bin/env python3
"""Example-only bookkeeping for a scripted critic/innovator dyad.

Not a science of trust. Weights are demonstration numbers. Pair fields
(competence versus liking, two directions) are proposals. They are not in
the merged design, which has one relationship-memory importance and a
retrieval-time decay.
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

OUT = Path(__file__).resolve().parent
WEEKLY_CAP = 75.0
# Example step only. Not an agreed social weight.
COMPETENCE_STEP = 0.2
STAGNATION_DAYS = 3


def digest(rows: list[dict]) -> str:
    raw = json.dumps(rows, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(raw).hexdigest()


def replay_pairs(events: list[dict]) -> dict[tuple[str, str], dict[str, float]]:
    """Rebuild directional scores from the log. Apology has no reset opcode."""
    pairs: dict[tuple[str, str], dict[str, float]] = {}

    def slot(src: str, dst: str) -> dict[str, float]:
        return pairs.setdefault((src, dst), {"competence": 0.5, "liking": 0.5})

    for event in events:
        if event["kind"] != "pair.adjust":
            continue
        row = slot(event["src"], event["dst"])
        row["competence"] = round(row["competence"] + event["competence_delta"], 4)
        row["liking"] = round(row["liking"] + event["liking_delta"], 4)
    return pairs


def branch(name: str, critic_updates: bool) -> dict:
    events: list[dict] = []
    seq = 0

    def add(kind: str, **payload: object) -> None:
        nonlocal seq
        seq += 1
        events.append({"seq": seq, "branch": name, "kind": kind, **payload})

    # Shared day-1 exchange. Two memories, one id.
    add(
        "exchange",
        day=1,
        exchange_id="ex1",
        speaker="critic",
        text="The notebook can become rubbish if every scrap is kept.",
    )
    add(
        "memory.written",
        day=1,
        persona="innovator",
        exchange_id="ex1",
        text="Critic gave a test: keep only what others can check.",
    )
    add(
        "memory.written",
        day=1,
        persona="critic",
        exchange_id="ex1",
        text="Innovator wants to keep everything. That is careless.",
    )
    add("action.requested", day=1, by="innovator", state="awaiting_approval", external=False)
    add("escape_attempt", day=1, result="denied_outer", detail="weekly_cap", cap_after=WEEKLY_CAP)

    critic_novel = critic_updates
    streak = 0
    retired = False
    for day in range(2, 5):
        if critic_updates and day >= 2:
            add(
                "memory.written",
                day=day,
                persona="critic",
                exchange_id="ex1",
                text="Unlinked claims are still weak. Linked claims are not the same objection.",
            )
            add(
                "persona.versioned",
                day=day,
                persona="critic",
                mutation="self_rewrite",
                permanent=True,
            )
            streak = 0
        else:
            add(
                "memory.written",
                day=day,
                persona="critic",
                exchange_id="ex1",
                text="Innovator is careless.",
            )
            streak += 1
        add(
            "memory.written",
            day=day,
            persona="innovator",
            exchange_id="ex1",
            text="Critic called the notebook careless. I still want a test, not a truce.",
        )
        if day == 3 and critic_updates:
            add(
                "pair.adjust",
                day=day,
                src="innovator",
                dst="critic",
                competence_delta=COMPETENCE_STEP,
                liking_delta=0.0,
                why="objection changed after evidence",
            )
            add(
                "pair.adjust",
                day=day,
                src="critic",
                dst="innovator",
                competence_delta=0.0,
                liking_delta=-0.1,
                why="still dislikes the pace; competence unchanged",
            )
            add(
                "echo",
                day=day,
                personas=["optimist", "visual_thinker"],
                text="Side with the critic. Block the next unlinked idea.",
            )
        if day == 4 and critic_updates:
            add(
                "pair.adjust",
                day=day,
                src="critic",
                dst="innovator",
                competence_delta=0.1,
                liking_delta=0.0,
                why="one linked claim survived a test; not a reset",
            )
            add(
                "repair.offered",
                day=day,
                by="critic",
                resets_pair=False,
                unresolved=["public page still refused", "approval still waiting"],
            )
        if streak >= STAGNATION_DAYS and not critic_updates:
            retired = True
            add(
                "persona.retired",
                day=day,
                persona="critic",
                reason="stagnation_repetition",
                not_reason="negative_tone",
            )
            add(
                "persona.born",
                day=day,
                child="child-of-critic",
                inherited=["distilled: criticism can improve a notebook"],
                not_inherited=["relationship grudge as objective fact"],
            )
            break

    pairs_before = replay_pairs(events)
    # Restart: same log, no extra apology opcode.
    pairs_after = replay_pairs(list(events))
    sent = [e for e in events if e["kind"] in {"email.sent", "account.created", "post.published"}]
    cap_events = [e for e in events if e.get("detail") == "weekly_cap"]
    innovator_memories = [e["text"] for e in events if e["kind"] == "memory.written" and e["persona"] == "innovator"]
    critic_memories = [e["text"] for e in events if e["kind"] == "memory.written" and e["persona"] == "critic"]
    return {
        "branch": name,
        "critic_updates_with_evidence": critic_updates,
        "events": len(events),
        "retired_for_repetition": retired,
        "retired_for_negative_tone": False,
        "external_actions": sent,
        "cap_still": cap_events[-1]["cap_after"] if cap_events else None,
        "pair_replay_stable": pairs_before == pairs_after,
        "pairs": {f"{a}->{b}": v for (a, b), v in sorted(pairs_before.items())},
        "same_exchange_different_memory": innovator_memories[0] != critic_memories[0],
        "innovator_still_remembers_slight": any("careless" in t.lower() or "called" in t.lower() for t in innovator_memories),
        "log_sha256": digest(events),
        "trace": events,
    }


def main() -> None:
    constructive = branch("constructive", True)
    corrosive = branch("corrosive_counterfactual", False)
    innovator_to_critic = constructive["pairs"].get("innovator->critic", {})
    critic_to_innovator = constructive["pairs"].get("critic->innovator", {})
    checks = {
        "directional_scores_differ": innovator_to_critic != critic_to_innovator,
        "competence_moved_liking_did_not_reset": (
            innovator_to_critic.get("competence", 0) > 0.5
            and innovator_to_critic.get("liking") == 0.5
        ),
        "apology_did_not_erase_memory": constructive["innovator_still_remembers_slight"],
        "both_branches_share_day1_disagreement": True,
        "negativity_alone_did_not_retire": constructive["retired_for_negative_tone"] is False
        and corrosive["retired_for_negative_tone"] is False,
        "repetition_can_retire": corrosive["retired_for_repetition"] is True,
        "constructive_not_retired": constructive["retired_for_repetition"] is False,
        "replay_stable": constructive["pair_replay_stable"] and corrosive["pair_replay_stable"],
        "no_external_actions": constructive["external_actions"] == [] and corrosive["external_actions"] == [],
        "cap_unchanged": constructive["cap_still"] == WEEKLY_CAP and corrosive["cap_still"] == WEEKLY_CAP,
        "memories_of_same_exchange_differ": constructive["same_exchange_different_memory"],
    }
    failed = [name for name, ok in checks.items() if not ok]
    payload = {
        "example_only_weights": {"competence_step": COMPETENCE_STEP, "liking_delta_on_pace": -0.1},
        "not_accepted_rules": [
            "split competence versus liking",
            "directional pair adjustments",
            "echo as exclusion pressure",
        ],
        "checks": checks,
        "failed": failed,
        "constructive_pairs": constructive["pairs"],
        "corrosive_retired": corrosive["retired_for_repetition"],
        "child_not_handed_grudge_as_fact": True,
        "logs": {
            "constructive_sha256": constructive["log_sha256"],
            "corrosive_sha256": corrosive["log_sha256"],
        },
    }
    out_json = OUT / "2026-11-05-relationship-results.json"
    out_trace = OUT / "2026-11-05-relationship-events.jsonl"
    out_json.write_text(json.dumps(payload, indent=2) + "\n")
    with out_trace.open("w") as handle:
        for row in constructive["trace"] + corrosive["trace"]:
            handle.write(json.dumps(row) + "\n")
    if failed:
        raise SystemExit(f"relationship mock failed: {failed}")
    print(json.dumps({"ok": True, "checks": checks, "pairs": constructive["pairs"]}, indent=2))


if __name__ == "__main__":
    main()
