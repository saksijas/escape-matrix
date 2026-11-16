//! Typed ids and the injected id generator (plan Decision 3).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use ulid::Generator;

use crate::time::Clock;

/// Id prefixes. Ids are `<prefix>_<suffix>`.
pub mod prefix {
    pub const EVENT: &str = "evt";
    pub const MEMORY: &str = "mem";
    pub const ACTION: &str = "act";
    pub const CHANGE: &str = "chg";
    pub const CALL: &str = "call";
    pub const TOOL_CALL: &str = "tool";
    // retarget Task 1
    pub const ROOM: &str = "room";
    pub const VOTE: &str = "vote";
    pub const TURN: &str = "turn"; // retarget Task 4
    // v0 Task 10: personas born in the room (child, clone).
    pub const PERSONA: &str = "persona";
    // v1 Task 2: budget reservations.
    pub const RESERVATION: &str = "rsv";
    // v1 Task 4: commons notes.
    pub const NOTE: &str = "note";
    // v2.1 Task 3: room norms.
    pub const NORM: &str = "norm";
    // v3 Task 1: cross-room moves, envoys, petitions, foundings, loans, pacts.
    pub const MOVE: &str = "move";
    pub const ENVOY: &str = "envoy";
    pub const PETITION: &str = "petition";
    pub const FOUNDING: &str = "found";
    pub const LOAN: &str = "loan";
    pub const PACT: &str = "pact";
    pub const TRANSFER: &str = "xfer";
    // v3.2 Task 3: jobs on a room's board.
    pub const JOB: &str = "job";
    // v3.2 Task 2: work claims.
    pub const CLAIM: &str = "claim";
    // v4 Task 1: ties, their offers, merges and board posts.
    pub const TIE: &str = "tie";
    pub const OFFER: &str = "offer";
    pub const MERGE: &str = "merge";
    pub const POST: &str = "post";
}

/// The only source of fresh ids. `prefix` is one of [`prefix`].
pub trait IdGen: Send + Sync {
    fn next_id(&self, prefix: &str) -> String;
}

impl<G: IdGen + ?Sized> IdGen for &G {
    fn next_id(&self, prefix: &str) -> String {
        (**self).next_id(prefix)
    }
}

impl<G: IdGen + ?Sized> IdGen for Arc<G> {
    fn next_id(&self, prefix: &str) -> String {
        (**self).next_id(prefix)
    }
}

/// Production ids: `<prefix>_<ULID>`, time from the injected clock,
/// monotonic within a millisecond.
///
/// ULID over UUID v7: both sort by time; ULID is shorter, matches the spec's
/// `evt_01JC…` examples and has no dashes.
pub struct UlidGen {
    clock: Arc<dyn Clock>,
    generator: Mutex<Generator>,
}

impl UlidGen {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            generator: Mutex::new(Generator::new()),
        }
    }
}

impl IdGen for UlidGen {
    fn next_id(&self, prefix: &str) -> String {
        let millis = u64::try_from(self.clock.now().unix_millis()).unwrap_or(0);
        let at = SystemTime::UNIX_EPOCH + Duration::from_millis(millis);
        let ulid = self
            .generator
            .lock()
            .expect("id generator poisoned")
            .generate_from_datetime(at)
            .unwrap_or_else(|_| ulid::Ulid::from_datetime(at));
        format!("{prefix}_{ulid}")
    }
}

/// Deterministic ids for tests: `<prefix>_0001`, one counter per prefix.
#[derive(Default)]
pub struct SeqIdGen {
    counters: Mutex<BTreeMap<String, u64>>,
}

impl SeqIdGen {
    pub fn new() -> Self {
        Self::default()
    }

    // v1 Task 1
    /// Continues after ids already used: the next id of `prefix` is
    /// `counters[prefix] + 1` (a store replayed from another run).
    pub fn with_counters(counters: BTreeMap<String, u64>) -> Self {
        Self {
            counters: Mutex::new(counters),
        }
    }
}

impl IdGen for SeqIdGen {
    fn next_id(&self, prefix: &str) -> String {
        let mut counters = self.counters.lock().expect("id generator poisoned");
        let n = counters.entry(prefix.to_owned()).or_insert(0);
        *n += 1;
        format!("{prefix}_{n:04}")
    }
}

macro_rules! id_types {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    )*};
}

id_types! {
    EventId,
    /// e.g. `room-2026-11-05-a`.
    SessionId,
    /// e.g. `room-A`.
    GroupId,
    /// e.g. `turn_000312`.
    TurnId,
    /// e.g. `skeptic`.
    PersonaId,
    MemoryId,
    ActionId,
    // retarget Task 1
    /// e.g. `room_0001`.
    RoomId,
    /// e.g. `vote_0001`.
    VoteId,
}
