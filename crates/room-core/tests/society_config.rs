//! v3 Task 1: the `[society]` switch and the v3 event kinds.
//!
//! Ways it can fail, each covered below:
//! - A room without `[society]` gains a snapshot key (old goldens drift).
//! - `neighbours` is accepted without `wealth` (founding costs coins).
//! - The split of the shared day does not relax the `room_cap` check, or
//!   relaxes it for a room that is not on the society switch.
//! - A new kind or payload does not round-trip, or writes a field the
//!   design says is absent (`side: both`, a `None`, an empty list).

use room_core::config::{ConfigError, OuterConfig};
use room_core::kinds::*;
use serde_json::{Value, json};

#[allow(dead_code)]
#[path = "samples/mod.rs"]
mod samples;

const BASE: &str = r#"
[caps]
weekly_usd_cap = 75.0
usd_per_day = 20.0
usd_per_room_day = 10.0
max_tokens_per_call = 4096
search_calls_per_hour = 20

[providers.mock]
kind = "openai_compatible"
base_url = "mock://unused"
api_key_env = "MOCK_API_KEY"

[models]
moderator = { provider = "mock", model = "mock-1" }
persona = { provider = "mock", model = "mock-1" }

[search]
kind = "brave"
base_url = "mock://unused"
api_key_env = "MOCK_SEARCH_KEY"

[paths]
db = "room.db"
exports = "exports"
kill_file = "KILL"
"#;

fn parse(extra: &str) -> Result<OuterConfig, ConfigError> {
    OuterConfig::from_toml_str(&format!("{BASE}\n{extra}"))
}

#[test]
fn society_off_by_default() {
    let cfg = parse("").unwrap();
    assert!(!cfg.wealth_on());
    assert!(!cfg.neighbours_on());
    assert!(cfg.snapshot().get("society").is_none());
    // Present but both false: still off.
    let cfg = parse("[society]\n").unwrap();
    assert!(!cfg.wealth_on() && !cfg.neighbours_on());
    assert!(cfg.snapshot().get("society").is_none());
    let cfg = parse("[society]\nwealth = false\nneighbours = false\n").unwrap();
    assert!(cfg.snapshot().get("society").is_none());
}

#[test]
fn society_switches_read_from_toml() {
    let cfg = parse("[society]\nwealth = true\n").unwrap();
    assert!(cfg.wealth_on() && !cfg.neighbours_on());
    let cfg = parse("[society]\nwealth = true\nneighbours = true\n").unwrap();
    assert!(cfg.wealth_on() && cfg.neighbours_on());
    assert_eq!(
        cfg.snapshot()["society"],
        json!({"wealth": true, "neighbours": true})
    );
    // A typo'd key is refused, like every other section.
    assert!(parse("[society]\nwealh = true\n").is_err());
}

#[test]
fn neighbours_need_wealth() {
    let err = parse("[society]\nneighbours = true\n").unwrap_err();
    assert!(
        matches!(&err, ConfigError::Invalid(m) if m.contains("society.neighbours needs society.wealth")),
        "{err}"
    );
}

#[test]
fn split_relaxes_room_cap_check() {
    let knobs = "[world]\nroom_cap = 4\ncost_pressure_usd_per_day = 10.0\n";
    // 4 rooms x $10 soft = $40 > $20 a day.
    assert!(parse(knobs).is_err());
    assert!(parse(&format!("[society]\nwealth = true\n{knobs}")).is_err());
    let on = format!("{knobs}\n[society]\nwealth = true\nneighbours = true\n");
    parse(&on).expect("the split guarantees the shared day");
    // The per-room check still holds with the split.
    let bad = "[world]\nroom_cap = 4\ncost_pressure_usd_per_day = 11.0\n\
               [society]\nwealth = true\nneighbours = true\n";
    assert!(parse(bad).is_err());
}

fn value_of(body: &EventKind) -> Value {
    serde_json::to_value(body).unwrap()
}

const V3_KINDS: &[&str] = &[
    "wealth.minted",
    "wealth.spent",
    "wealth.paid",
    "wealth.taxed",
    "wealth.fined",
    "wealth.inherited",
    "loan.made",
    "loan.due",
    "loan.repaid",
    "pact.proposed",
    "pact.accepted",
    "act.proposed",
    "act.passed",
    "act.rejected",
    "neighbours.shown",
    "budget.share",
    "envoy.agreed",
    "envoy.sent",
    "envoy.arrived",
    "envoy.returned",
    "envoy.lapsed",
    "petition.filed",
    "petition.admitted",
    "petition.lapsed",
    "persona.departed",
    "persona.arrived",
    "founding.proposed",
    "founding.joined",
    "founding.lapsed",
    "room.founded",
];

#[test]
fn every_v3_kind_roundtrips() {
    let all = samples::all();
    for name in V3_KINDS {
        let body = all
            .iter()
            .find(|b| b.name() == *name)
            .unwrap_or_else(|| panic!("no sample for {name}"));
        let v = value_of(body);
        assert_eq!(v["kind"], *name);
        let back: EventKind = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(&back, body, "{name}");
        assert_eq!(value_of(&back), v, "{name}");
        // Strict: an extra payload field is refused.
        let mut extra = v.clone();
        extra["payload"]["bogus"] = json!(1);
        assert!(
            serde_json::from_value::<EventKind>(extra).is_err(),
            "{name}"
        );
    }
}

fn find(name: &str) -> EventKind {
    samples::all()
        .into_iter()
        .find(|b| b.name() == name)
        .unwrap()
}

#[test]
fn documented_json_shapes() {
    // Account: "treasury" | {"persona": id}; side `both` is not written.
    let paid = value_of(&find("wealth.paid"));
    assert_eq!(paid["payload"]["from"], json!("treasury"));
    assert_eq!(paid["payload"]["to"], json!({"persona": "moderator"}));
    assert!(paid["payload"].get("side").is_none());
    let mut debit = paid.clone();
    debit["payload"]["side"] = json!("debit");
    let EventKind::WealthPaid(d) = serde_json::from_value(debit.clone()).unwrap() else {
        panic!()
    };
    assert_eq!(d.side, PaySide::Debit);
    assert_eq!(value_of(&EventKind::WealthPaid(d)), debit);

    // Act::Tax is internally tagged by `act`.
    let act = value_of(&find("act.proposed"));
    assert_eq!(
        act["payload"]["act"],
        json!({"act": "tax", "rate": 0.5, "from": "income", "to": "treasury"})
    );
    for (act, want) in [
        (
            Act::SendEnvoy {
                persona: "a".into_persona(),
                to_room: room_core::id::RoomId::new("room_2"),
            },
            json!({"act": "send_envoy", "persona": "a", "to_room": "room_2"}),
        ),
        (
            Act::Admit {
                petition: "petition_0001".into(),
            },
            json!({"act": "admit", "petition": "petition_0001"}),
        ),
        (
            Act::Fine {
                persona: "a".into_persona(),
                amount: 3,
                reason: "r".into(),
            },
            json!({"act": "fine", "persona": "a", "amount": 3, "reason": "r"}),
        ),
        (
            Act::SpendTreasury {
                to: "a".into_persona(),
                amount: 3,
                reason: "r".into(),
            },
            json!({"act": "spend_treasury", "to": "a", "amount": 3, "reason": "r"}),
        ),
    ] {
        assert_eq!(serde_json::to_value(&act).unwrap(), want);
        assert_eq!(serde_json::from_value::<Act>(want).unwrap(), act);
    }

    // Absent optionals are never serialised.
    let minted = value_of(&find("wealth.minted"));
    assert_eq!(
        minted["payload"],
        json!({"to": {"persona": "skeptic"}, "amount": 10, "why": "seed"})
    );
    let arrived = value_of(&find("persona.arrived"));
    for absent in ["model", "model_origin", "genotype", "expressed", "parents"] {
        assert!(arrived["payload"].get(absent).is_none(), "{absent}");
    }

    // `room.started` carries `founding` only for a founded room.
    let started = value_of(&samples::all()[0]);
    assert!(started["payload"].get("founding").is_none());
    let mut founded = started.clone();
    founded["payload"]["founding"] = json!({"founding_id": "found_0001", "from_room": "room_1", "name": "The Annex", "pitch": "p"});
    let EventKind::RoomStarted(s) = serde_json::from_value(founded.clone()).unwrap() else {
        panic!()
    };
    assert_eq!(s.founding.unwrap().name, "The Annex");
    assert_eq!(
        value_of(&EventKind::RoomStarted(RoomStarted {
            founding: None,
            ..s
        })),
        started
    );

    // StopReason gains `empty`, last.
    assert_eq!(
        serde_json::to_value(StopReason::Empty).unwrap(),
        json!("empty")
    );
    // retire-room: and `retired`, after it.
    assert_eq!(
        serde_json::to_value(StopReason::Retired).unwrap(),
        json!("retired")
    );
}

trait IntoPersona {
    fn into_persona(self) -> room_core::id::PersonaId;
}
impl IntoPersona for &str {
    fn into_persona(self) -> room_core::id::PersonaId {
        room_core::id::PersonaId::new(self)
    }
}

#[test]
fn id_prefixes() {
    use room_core::id::prefix::*;
    assert_eq!(
        [MOVE, ENVOY, PETITION, FOUNDING, LOAN, PACT, TRANSFER],
        ["move", "envoy", "petition", "found", "loan", "pact", "xfer"]
    );
}
