//! v2.1 Task 7 (design v2.1 §7, A12–A16): free talk in beats.
//!
//! There is no chair and no turn order. In a beat every living persona is
//! called once, in seat order (its `slot` is its seat index, its `round`
//! the beat number), and each call sees the room as it stood when the
//! beat began: what was said since its own last beat, never a message of
//! its own beat. Calls run one after another against that same snapshot
//! (A16's sequential option): no call can see another of its beat, so the
//! result is the same as concurrent calls recorded in seat order, and
//! replay stays byte-equal. A beat's messages are shown to the next beat
//! in an order shuffled by the room's seeded RNG ([`display_order`]).
//!
//! The snapshot's edge is the beat's first `turn.requested`
//! ([`room_store::Store::round_first_seq`]): every read a prompt makes of
//! things others did (turns, whispers, commons notes, open votes) stops
//! before it. A resumed beat finds the same edge, so it shows the same.
//!
//! A silent turn (`pass`, or a reply with no words) leaves nothing in the
//! room: its `turn.spoken` text is empty and no prompt shows it. A day
//! ends early after [`QUIET_BEATS`] fully silent beats in a row; that end
//! is derived from the log (no event of its own).

use room_core::id::PersonaId;

use crate::rng::Rng;

/// Fully silent beats in a row that end the day early (A15).
pub const QUIET_BEATS: u32 = 2;

/// The actor of a beat's `turn.requested`.
pub const BEAT_ACTOR: &str = "beat";

/// The `turn.requested` reason of every call of a beat.
pub const BEAT_REASON: &str = "beat: everyone is asked once";

/// The order a beat's `n` messages are shown in: a permutation of
/// `0..n` (indexes into the messages in record order, which is seat
/// order), drawn from `Rng::for_draw(rng_seed, ["beat", day, beat])`.
/// Pure: every listener, a resumed beat and a replay see the same.
pub fn display_order(rng_seed: u64, day: u32, beat: u32, n: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    Rng::for_draw(rng_seed, &["beat", &day.to_string(), &beat.to_string()]).shuffle(&mut order);
    order
}

/// One message of a beat, as a listener hears it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub day: u32,
    pub beat: u32,
    pub speaker: PersonaId,
    pub text: String,
}

/// `messages` (in record order) grouped by `(day, beat)` and each group
/// put in its [`display_order`]; groups stay in time order.
pub fn arrange(rng_seed: u64, messages: Vec<Heard>) -> Vec<Heard> {
    let mut out = Vec::with_capacity(messages.len());
    let mut group: Vec<Heard> = vec![];
    let flush = |group: &mut Vec<Heard>, out: &mut Vec<Heard>| {
        if let Some(first) = group.first() {
            let order = display_order(rng_seed, first.day, first.beat, group.len());
            out.extend(order.into_iter().map(|i| group[i].clone()));
        }
        group.clear();
    };
    for m in messages {
        if group
            .first()
            .is_some_and(|g| (g.day, g.beat) != (m.day, m.beat))
        {
            flush(&mut group, &mut out);
        }
        group.push(m);
    }
    flush(&mut group, &mut out);
    out
}

/// Whether a turn's recorded text is silence (no words at all).
pub fn is_silent_text(text: &str) -> bool {
    text.trim().is_empty()
}
