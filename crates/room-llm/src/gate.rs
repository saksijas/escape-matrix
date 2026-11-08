//! v1 Task 2 (design v1 §5.1, D25, D34; ruling R4): the shared budget gate.
//!
//! Every room of a `room.db` spends from one weekly budget. Before a call
//! is sent the gate *reserves* its pre-call estimate: in one step, under
//! the shared store's lock and inside one `BEGIN IMMEDIATE` transaction, it
//! sums the spend in each window (every envelope cost plus every open
//! reservation), compares it plus the estimate with every cap, and appends
//! either `budget.reserved` or `budget.clamped`. Two rooms can therefore
//! never both pass on the last few cents. The call itself runs outside the
//! lock. `budget.settled` then closes the reservation at the real cost (or
//! the estimate, flagged, when the call failed).
//!
//! The money of a reservation is carried once, by an envelope `cost`:
//! [`BudgetGate::settle_with`] puts the settle next to the event that
//! carries it (`model.response`, a search's `tool.result`), in the same
//! transaction; [`BudgetGate::settle`] and [`BudgetGate::settle_open`]
//! (crash recovery) give the settle its own cost. An open reservation
//! counts as spent, so a crash never under-counts.
//!
//! Caps (D34), all rolling windows in real time:
//! - `week`: `caps.weekly_usd_cap`, every room, 7 days;
//! - `day`: `caps.usd_per_day`, every room, 24 h;
//! - `room_day`: `caps.usd_per_room_day`, this room, 24 h;
//! - `day_soft`: `world.cost_pressure_usd_per_day`, this room, 24 h,
//!   checked only below `room_day` (when equal, `room_day` is recorded).
//!
//! A clamp that time frees is waited out (D22). A clamp whose estimate
//! alone is over the cap (`permanent`) can never be freed by waiting: the
//! engine parks that room only.

use room_core::config::OuterConfig;
use room_core::event::{Actor, Cost, Event, NewEvent};
use room_core::id::{EventId, RoomId, prefix};
use room_core::json::Finite;
use room_core::kinds::{
    BudgetClamped, BudgetCounter, BudgetReserved, BudgetScope, BudgetSettled, EventKind,
};
use room_store::{SharedStore, Store, StoreError, spent_since};

use crate::router::{CallContext, CapRoom};

const DAY_MS: i64 = 24 * 3600 * 1000;
const WEEK_MS: i64 = 7 * DAY_MS;
/// The actor of every `budget.*` event.
pub const GATE_ACTOR: &str = "router";

/// The caps the gate enforces (D34). Built from `room.toml` by
/// [`GateCaps::of`]; agent code never sees a setter.
#[derive(Debug, Clone, PartialEq)]
pub struct GateCaps {
    /// Shared: rolling 7 days, every room.
    pub weekly_usd_cap: f64,
    /// Shared: rolling 24 h, every room.
    pub usd_per_day: f64,
    /// Per room: rolling 24 h hard cap.
    pub usd_per_room_day: f64,
    /// Per room: rolling 24 h soft cap (`world.cost_pressure_usd_per_day`).
    pub room_soft_usd_per_day: f64,
    // v3 final fix wave (I2)
    /// Whether a room's latest `budget.share` caps its soft limit: `true`
    /// only while `[society] neighbours` is on. With it off (a rollback), a
    /// share recorded earlier no longer applies.
    pub split: bool,
}

impl GateCaps {
    pub fn of(cfg: &OuterConfig) -> Self {
        Self {
            weekly_usd_cap: cfg.caps.weekly_usd_cap,
            usd_per_day: cfg.caps.usd_per_day,
            usd_per_room_day: cfg.caps.usd_per_room_day,
            room_soft_usd_per_day: cfg.knobs.world.cost_pressure_usd_per_day,
            split: cfg.neighbours_on(), // v3 final fix wave (I2)
        }
    }
}

/// One room's open claim on the budget. Settle it exactly once
/// ([`BudgetGate::settle`] or [`BudgetGate::settle_with`]); one that is
/// never settled stays counted at its estimate until
/// [`BudgetGate::settle_open`] closes it on the room's next resume.
#[derive(Debug)]
#[must_use = "a reservation must be settled"]
pub struct Reservation {
    id: String,
    room: RoomId,
    usd: Finite,
    ctx: CallContext,
    event: EventId,
}

impl Reservation {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn room(&self) -> &RoomId {
        &self.room
    }
    /// The reserved estimate.
    pub fn usd(&self) -> Finite {
        self.usd
    }
    /// The `budget.reserved` event.
    pub fn event(&self) -> &EventId {
        &self.event
    }
}

/// A cap said no; `budget.clamped` was recorded and nothing was reserved.
#[derive(Debug, Clone, PartialEq)]
pub struct Clamped {
    pub scope: BudgetScope,
    pub room: RoomId,
    pub limit: f64,
    /// What the spend would have been with this call.
    pub attempted: f64,
    pub est_usd: f64,
    /// No wait frees it: the estimate alone is over the cap.
    pub permanent: bool,
    /// The `budget.clamped` event.
    pub event: EventId,
}

#[derive(Debug, thiserror::Error)]
pub enum GateError {
    #[error("budget cap reached: {:?} for room {} (permanent: {})", .0.scope, .0.room, .0.permanent)]
    Clamped(Clamped),
    /// Every gated call belongs to a room (its `session_id`).
    #[error("a gated call needs a room (session_id)")]
    NoRoom,
    #[error("cost is not finite")]
    Cost,
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// The shared gate: the shared store handle plus the caps. Cheap to clone;
/// clones (and gates built over the same [`SharedStore`]) are one gate,
/// since the atomic step is the store's lock and transaction.
#[derive(Clone)]
pub struct BudgetGate {
    store: SharedStore,
    caps: GateCaps,
}

struct CapCheck {
    scope: BudgetScope,
    limit: f64,
    attempted: f64,
    est: f64,
}

impl BudgetGate {
    pub fn new(store: impl Into<SharedStore>, caps: GateCaps) -> Self {
        Self {
            store: store.into(),
            caps,
        }
    }

    /// The shared store the gate sums and appends through.
    pub fn store(&self) -> &SharedStore {
        &self.store
    }

    pub fn caps(&self) -> &GateCaps {
        &self.caps
    }

    /// Reserves `est_usd` for the call `ctx` describes, or clamps. One
    /// atomic step: lock the store, open a `BEGIN IMMEDIATE` transaction,
    /// sum settled + open spend for week, day, room day and the room's
    /// soft cap, then append `budget.reserved` (all fit) or
    /// `budget.clamped` for the binding cap ([`binding`]: a permanent one
    /// first, else the first in that order).
    pub fn reserve(&self, ctx: &CallContext, est_usd: Finite) -> Result<Reservation, GateError> {
        let room = ctx
            .session_id
            .as_ref()
            .map(|s| RoomId::new(s.as_str()))
            .ok_or(GateError::NoRoom)?;
        let mut store = self.store.lock();
        let reservation_id = store.ids().next_id(prefix::RESERVATION);
        let now = store.clock().now();
        let reserved = envelope(
            &store,
            ctx,
            EventKind::BudgetReserved(BudgetReserved {
                reservation_id: reservation_id.clone(),
                room: room.clone(),
                usd: est_usd,
            }),
            ctx.caused_by.clone(),
        );
        let caps = self.caps.clone();
        let clamp_room = room.clone();
        let (events, clamp) = store.append_computed(|conn| {
            let checks = checks(&caps, conn, now, &clamp_room, est_usd.get())?;
            if let Some((c, permanent)) = binding(checks) {
                let finite =
                    |x: f64| Finite::new(x).map_err(|_| StoreError::Corrupt(format!("spend {x}")));
                let clamped = NewEvent {
                    body: EventKind::BudgetClamped(BudgetClamped {
                        scope: c.scope,
                        counter: BudgetCounter::Usd,
                        limit: finite(c.limit)?,
                        attempted: finite(c.attempted)?,
                        paused: true,
                    }),
                    ..reserved.clone()
                };
                return Ok((vec![clamped], Some((c, permanent))));
            }
            Ok((vec![reserved.clone()], None))
        })?;
        let event = events
            .into_iter()
            .next()
            .ok_or_else(|| StoreError::Corrupt("gate appended nothing".into()))?;
        match clamp {
            Some((c, permanent)) => Err(GateError::Clamped(Clamped {
                scope: c.scope,
                room,
                limit: c.limit,
                attempted: c.attempted,
                est_usd: c.est,
                permanent,
                event: event.id,
            })),
            None => Ok(Reservation {
                id: reservation_id,
                room,
                usd: est_usd,
                ctx: ctx.clone(),
                event: event.id,
            }),
        }
    }

    /// Closes `r` on its own: at `actual` (a real cost), or at the
    /// estimate flagged `estimated` when `None`. The settle carries the
    /// spend as its envelope cost (use [`BudgetGate::settle_with`] when
    /// another event carries it).
    pub fn settle(&self, r: Reservation, actual: Option<Finite>) -> Result<Event, StoreError> {
        let (usd, estimated) = match actual {
            Some(usd) => (usd, false),
            None => (r.usd, true),
        };
        let mut store = self.store.lock();
        let mut new = settled_event(&store, &r, usd, estimated);
        new.cost = Some(cost_of(usd, estimated));
        store.append(new)
    }

    /// Appends `carrier` (an event whose envelope `cost` is this call's
    /// spend) and the settle of `r` at that cost, in one transaction. A
    /// `carrier` without a cost is refused, writing nothing.
    pub fn settle_with(
        &self,
        r: Reservation,
        carrier: NewEvent,
    ) -> Result<(Event, Event), StoreError> {
        let Some(cost) = carrier.cost.clone() else {
            return Err(StoreError::Refused(format!(
                "{} carries no cost to settle {} with",
                carrier.body.name(),
                r.id
            )));
        };
        let mut store = self.store.lock();
        let settled = settled_event(&store, &r, cost.usd, cost.estimated);
        let mut out = store.append_all(vec![carrier, settled])?.into_iter();
        match (out.next(), out.next()) {
            (Some(a), Some(b)) => Ok((a, b)),
            _ => Err(StoreError::Corrupt("settle appended too little".into())),
        }
    }

    /// Crash recovery (Review Focus 2): settles every open reservation of
    /// `room` at its estimate, flagged estimated, with the estimate as its
    /// own envelope cost, so it stays spent. Call it only when no call of
    /// `room` can be in flight (the room's resume). Each settle is caused
    /// by its `budget.reserved` and keeps its envelope (day, round, turn).
    pub fn settle_open(&self, room: &RoomId) -> Result<Vec<Event>, StoreError> {
        let mut store = self.store.lock();
        let mut out = vec![];
        for open in store.open_reservations(room)? {
            let usd = Finite::new(open.usd)
                .map_err(|_| StoreError::Corrupt(format!("reservation usd {}", open.usd)))?;
            let r = &open.event;
            let mut new = store.new_event(
                Actor::system(GATE_ACTOR),
                EventKind::BudgetSettled(BudgetSettled {
                    reservation_id: open.reservation_id.clone(),
                    usd,
                    estimated: true,
                }),
            );
            new.session_id = r.session_id.clone();
            new.group_id = r.group_id.clone();
            new.turn_id = r.turn_id.clone();
            new.day = r.day;
            new.round = r.round;
            new.caused_by = Some(r.id.clone());
            new.cost = Some(cost_of(usd, true));
            out.push(store.append(new)?);
        }
        Ok(out)
    }

    // v0 Task 14 (ruling D22), moved from the router.
    /// Whether a call of `est_usd` for `room` fits every cap now, without
    /// recording anything. A full window frees with time
    /// ([`CapRoom::Wait`]); a cap the estimate alone exceeds never does
    /// ([`CapRoom::Never`]).
    pub fn cap_room(&self, room: &RoomId, est_usd: f64) -> Result<CapRoom, StoreError> {
        let store = self.store.lock();
        let now = store.clock().now();
        let checks = checks(&self.caps, store.conn(), now, room, est_usd)?;
        Ok(match binding(checks) {
            None => CapRoom::Fits,
            Some((c, true)) => CapRoom::Never {
                scope: c.scope,
                counter: BudgetCounter::Usd,
                limit: c.limit,
                attempted: c.attempted,
            },
            Some((c, false)) => CapRoom::Wait {
                scope: c.scope,
                counter: BudgetCounter::Usd,
            },
        })
    }
}

// v1 Task 2 fix round 1
/// The one rule [`BudgetGate::reserve`] and [`BudgetGate::cap_room`] both
/// use: which failing cap binds, and whether it is permanent. A cap the
/// estimate alone exceeds (no wait frees it) wins over any cap that time
/// frees; among equals, check order (week, day, room day, day soft).
/// `None` when every cap fits.
fn binding(checks: Vec<CapCheck>) -> Option<(CapCheck, bool)> {
    let mut wait = None;
    for c in checks {
        if c.attempted <= c.limit {
            continue;
        }
        if c.est > c.limit {
            return Some((c, true));
        }
        wait.get_or_insert(c);
    }
    wait.map(|c| (c, false))
}

/// Every cap with what a call of `est` would bring it to, in check order.
fn checks(
    caps: &GateCaps,
    conn: &room_store::Connection,
    now: room_core::time::Timestamp,
    room: &RoomId,
    est: f64,
) -> Result<Vec<CapCheck>, StoreError> {
    let since = |ms: i64| {
        now.checked_add_millis(-ms)
            .map(|t| t.to_rfc3339())
            .unwrap_or_default()
    };
    let (day, week) = (since(DAY_MS), since(WEEK_MS));
    let check = |scope, limit, spent: f64| CapCheck {
        scope,
        limit,
        attempted: spent + est,
        est,
    };
    let room_day = spent_since(conn, &day, Some(room))?;
    let mut out = vec![
        check(
            BudgetScope::Week,
            caps.weekly_usd_cap,
            spent_since(conn, &week, None)?,
        ),
        check(
            BudgetScope::Day,
            caps.usd_per_day,
            spent_since(conn, &day, None)?,
        ),
        check(BudgetScope::RoomDay, caps.usd_per_room_day, room_day),
    ];
    // v3 Task 6 (R15): the room's share of the shared day, when it has
    // one, caps its soft limit. v3 final fix wave (I2): only while
    // neighbours is on.
    let share = if caps.split {
        room_store::budget_share(conn, room)?
    } else {
        None
    };
    let soft = match share {
        Some(share) => caps.room_soft_usd_per_day.min(share),
        None => caps.room_soft_usd_per_day,
    };
    if soft < caps.usd_per_room_day {
        out.push(check(BudgetScope::DaySoft, soft, room_day));
    }
    Ok(out)
}

fn cost_of(usd: Finite, estimated: bool) -> Cost {
    Cost {
        input_tokens: 0,
        cached_tokens: 0,
        output_tokens: 0,
        usd,
        estimated,
    }
}

fn envelope(
    store: &Store,
    ctx: &CallContext,
    body: EventKind,
    caused_by: Option<EventId>,
) -> NewEvent {
    let mut new = store.new_event(Actor::system(GATE_ACTOR), body);
    new.session_id = ctx.session_id.clone();
    new.group_id = ctx.group_id.clone();
    new.turn_id = ctx.turn_id.clone();
    new.day = Some(ctx.day);
    new.round = Some(ctx.round);
    new.caused_by = caused_by;
    new
}

fn settled_event(store: &Store, r: &Reservation, usd: Finite, estimated: bool) -> NewEvent {
    envelope(
        store,
        &r.ctx,
        EventKind::BudgetSettled(BudgetSettled {
            reservation_id: r.id.clone(),
            usd,
            estimated,
        }),
        Some(r.event.clone()),
    )
}
