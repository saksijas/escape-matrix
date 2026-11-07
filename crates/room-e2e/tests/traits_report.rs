//! What Mustafa sees of the genes, and what the personas never see (v2.2
//! Task 5; design v2.2 G15, G16).
//!
//! Scenarios, each in a room with the trait library: a real day with a
//! chosen child (the `inherit_chosen` cast); two generations of forced
//! child births (a grandchild expressing what its parent carried hidden);
//! the same with every birth mutated; a mixed newcomer.
//!
//! Ways it can fail, each covered below:
//! - The `## Traits` section is missing from a library room's written
//!   report, or appears in a room without genes (so older reports drift).
//! - The section reads the clock, the live tables or a later log, so the
//!   file written at the day's end and a later render differ.
//! - A strength change is reported that netted to nothing, or one that
//!   moved is missing; a step is shown without its atom's text and source.
//! - Living carriers count the retired, or hidden carriers are counted as
//!   expressed (or not at all).
//! - A resurfaced recessive is missed, or named with the wrong parent or
//!   grandparent; a founder's own draw is called a resurfacing.
//! - A mutation of the window is missing.
//! - The web view shows no traits, does not mark the hidden allele, shows
//!   no strength, or writes atom text unescaped.
//! - (G15) An atom id, a kind used as a label, a strength, or a source
//!   name reaches a model request.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use room_core::config::OuterConfig;
use room_core::event::{Actor, By, ByKind, Event, Provenance};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::json::Finite;
use room_core::kinds::{BirthKind, EventKind, RuleApplied, VitalityComputed};
use room_core::traits::{SourceKind, TraitKind, TraitLibrary};
use room_e2e::{Harness, NoSearch};
use room_engine::birth;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::report;
use serde_json::{Value, json};
use tower::ServiceExt as _;

const ROOM: &str = "room-traits";
/// As in inheritance.rs: with seed 9 the grandchild expresses alleles its
/// parent carried hidden.
const SEED: u64 = 9;

fn library() -> Arc<TraitLibrary> {
    Arc::new(TraitLibrary::load(&room_e2e::traits_dir()).unwrap())
}

fn cfg() -> OuterConfig {
    room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 4\n[persona]\nmutation_rate = 0.0\n",
    ))
}

fn start(h: &Harness) -> Engine {
    let cfg = cfg();
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("inheritance")), kill.clone(), None);
    Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: SEED,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn force_rule(engine: &mut Engine, rule: &str, value: Value) {
    let (from, _) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, rule)
        .unwrap()
        .unwrap();
    let body = EventKind::RuleApplied(RuleApplied {
        rule: rule.into(),
        from_version: Some(from),
        to_version: from + 1,
        value,
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "test".into(),
                via: "test".into(),
            },
            reason: "test".into(),
            evidence: vec![],
        },
    });
    engine
        .append(engine.event(Actor::system("test"), body))
        .unwrap();
}

fn vitality(engine: &mut Engine, id: &PersonaId, delta: f64) {
    let body = EventKind::VitalityComputed(VitalityComputed {
        persona_id: id.clone(),
        rewrite_delta: Finite::new(delta).unwrap(),
        memory_novelty: Finite::new(0.5).unwrap(),
        relational_shift: Finite::new(0.0).unwrap(),
    });
    engine
        .append(engine.event_now(Actor::system("test"), body))
        .unwrap();
}

fn living(engine: &Engine) -> Vec<PersonaId> {
    engine
        .store
        .lock()
        .living_personas(&engine.room_id)
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id)
        .collect()
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

/// inheritance.rs's scenario: a child of founders 0 and 1 on day 1, then
/// a grandchild of that child and founder 2, at `mutation_rate` `rate`.
async fn two_generations(h: &Harness, rate: f64) -> (PersonaId, PersonaId) {
    let mut engine = start(h);
    force_rule(
        &mut engine,
        "birth",
        json!({"child": 1.0, "clone": 0.0, "immigrant": 0.0}),
    );
    force_rule(&mut engine, "mutation_rate", json!(rate));
    let founders = living(&engine);
    vitality(&mut engine, &founders[0], 0.5);
    vitality(&mut engine, &founders[1], 0.4);
    let (child, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Child);
    vitality(&mut engine, &child, 0.9);
    vitality(&mut engine, &founders[2], 0.8);
    let (grand, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Child);
    (child, grand)
}

/// One mixed newcomer.
async fn newcomer(h: &Harness) -> PersonaId {
    let mut engine = start(h);
    force_rule(
        &mut engine,
        "birth",
        json!({"child": 0.0, "clone": 0.0, "immigrant": 1.0}),
    );
    let (id, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Immigrant);
    id
}

/// inheritance.rs's `chosen_child_inherits` room: one real day (turns,
/// reflection, the evolution tick, a chosen child, the report).
async fn chosen_day(h: &Harness) {
    let cfg = room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nmutation_rate = 0.0\nbond_min = -1.0\nparent_cooldown_days = 0\nbond_days = 1\n",
    ));
    let kill = h.kill_switch();
    let router =
        room_e2e::mock_router(&cfg, Arc::new(h.mock("inherit_chosen")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(
        engine.run(Some(1)).await.unwrap(),
        room_engine::day::DayOutcome::Completed
    );
}

/// `## <title>`'s or `### <title>`'s lines, up to the next heading.
fn section<'a>(report: &'a str, heading: &str) -> &'a str {
    let at = report
        .find(&format!("\n{heading}\n"))
        .unwrap_or_else(|| panic!("no {heading:?} in\n{report}"))
        + heading.len()
        + 2;
    let end = report[at..].find("\n#").map_or(report.len(), |e| at + e);
    &report[at..end]
}

#[tokio::test]
async fn report_has_traits_section() {
    let mut h = Harness::new("traits_report");
    chosen_day(&h).await;
    let room = RoomId::new(ROOM);
    // The file the day's end wrote, with the engine's library.
    let path = h
        .dir
        .path()
        .join(format!("exports/{ROOM}/reports/day-1.md"));
    let written = std::fs::read_to_string(&path).unwrap();
    // Without a library attached, the report has no section (and so is
    // what it was before v2.2).
    let plain = report::render(&h.store, &room, 1).unwrap();
    assert!(!plain.contains("## Traits"), "{plain}");
    // A later render with the library gives the same bytes as the file.
    h.store.set_traits(Some(library()));
    let text = report::render(&h.store, &room, 1).unwrap();
    assert_eq!(text, written, "rendering again gives the same bytes");

    let traits = text.find("\n## Traits\n").expect("a Traits section");
    let born = text.find("\n## Born\n").unwrap();
    let rules = text.find("\n## Rule patches\n").unwrap();
    assert!(born < traits && traits < rules, "after Born, before rules");
    // Without it the rest is unchanged: the section is the only drift.
    let end = rules;
    assert_eq!(
        format!("{}{}", &text[..traits], &text[end..]),
        plain,
        "only the section was added"
    );

    let alive = section(&text, "## Traits").trim_start();
    assert!(alive.starts_with("Atoms alive: "), "{alive}");
    assert!(alive.contains("expressed,") && alive.contains("only hidden"));
    assert!(alive.contains("in 5 living personas with genes"), "{alive}");
    // The chosen child's parents carried atoms that rose (+0.05 each).
    let steps = section(&text, "### Strength changes");
    assert!(steps.contains(" → "), "{steps}");
    for l in steps.lines().filter(|l| l.starts_with("- ")) {
        let (_, nums) = l.rsplit_once(": ").unwrap();
        let (f, t) = nums.split_once(" → ").unwrap();
        assert_ne!(f, t, "a net change: {l}");
        assert!(l.starts_with("- \""), "named by its text: {l}");
    }
    let spread = section(&text, "### Most spread");
    assert_eq!(spread.lines().filter(|l| l.starts_with("- ")).count(), 5);
    assert!(spread.contains(" expressed, ") && spread.contains(" hidden)"));
    let sources = section(&text, "### Sources by living share");
    assert!(
        sources.contains("Share of the 40 expressed traits of the living"),
        "5 personas × 8 kinds: {sources}"
    );
    assert!(section(&text, "### Mutations").contains("- none"));
    room_e2e::assert_text_artifact("traits_report.day-1.md", &text);
    h.assert_replay_equal();
}

#[tokio::test]
async fn resurfaced_trait_is_reported() {
    let mut h = Harness::new("traits_resurfaced");
    let (child, grand) = two_generations(&h, 0.0).await;
    let lib = library();
    h.store.set_traits(Some(lib.clone()));
    let room = RoomId::new(ROOM);
    let text = report::render(&h.store, &room, 1).unwrap();
    let back = section(&text, "### Resurfaced");
    let found = room_engine::genotype::resurfaced(&events(&h), &grand);
    assert!(!found.is_empty(), "seed {SEED}: a recessive came back");
    let lines: Vec<&str> = back.lines().filter(|l| l.starts_with("- ")).collect();
    assert_eq!(lines.len(), found.len(), "{back}");
    let name = |id: &PersonaId| h.store.persona_row(&room, id).unwrap().unwrap().name;
    for (line, r) in lines.iter().zip(&found) {
        assert_eq!(r.parent, child);
        let atom = lib.get(&r.atom).unwrap();
        let want = format!(
            "- {}'s {} came back in {} ({grand}) from grandparent {} ({}), hidden in parent {} ({child}): \"",
            atom.source.name,
            r.kind.as_str(),
            name(&grand),
            name(&r.grandparent),
            r.grandparent,
            name(&child),
        );
        assert!(line.starts_with(&want), "{line}\nwanted {want}");
    }
    // The child's own alleles came from founders: nothing resurfaced there.
    assert!(room_engine::genotype::resurfaced(&events(&h), &child).is_empty());
    assert!(section(&text, "### Mutations").contains("- none"));
    room_e2e::assert_text_artifact("traits_resurfaced.day-1.md", &text);

    // Every birth mutated: both are listed.
    let mut m = Harness::new("traits_mutated");
    let (c, g) = two_generations(&m, 1.0).await;
    m.store.set_traits(Some(lib.clone()));
    let text = report::render(&m.store, &room, 1).unwrap();
    let muts = section(&text, "### Mutations");
    for id in [&c, &g] {
        assert!(muts.contains(&format!("({id}): \"")), "{id} in {muts}");
    }
    assert_eq!(muts.lines().filter(|l| l.contains(" → ")).count(), 2);
    h.assert_replay_equal();
}

async fn get(app: &axum::Router, path: &str) -> String {
    let res = app
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK, "GET {path}");
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 24)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn web_shows_traits() {
    let h = Harness::new("traits_web");
    let (_, grand) = two_generations(&h, 0.0).await;
    let lib = library();
    let room = RoomId::new(ROOM);
    let web = room_web::Web::open(&h.dir.path().join("room.db"), Duration::from_millis(10))
        .unwrap()
        .with_traits(Some(lib.clone()));
    let app = room_web::router(web);
    let genes = h.store.persona_genotype(&room, &grand).unwrap().unwrap();
    let strengths = h.store.trait_strengths(&room, &lib).unwrap();
    let esc = room_web::html::escape;
    let persona = get(&app, &format!("/rooms/{ROOM}/personas/{grand}")).await;
    let lineage = get(&app, &format!("/rooms/{ROOM}/lineage")).await;
    for page in [&persona, &lineage] {
        assert!(page.contains("<h2>Traits</h2>"));
        for (kind, alleles) in &genes.genotype {
            let shown = &genes.expressed[kind];
            let a = lib.get(shown).unwrap();
            assert!(page.contains(&esc(&a.text)), "{shown}: its text, escaped");
            assert!(page.contains(&esc(&a.source.name)), "{shown}: its source");
            assert!(page.contains(&format!("{:.2}", strengths[shown])));
            for hidden in alleles.iter().filter(|x| *x != shown) {
                let t = esc(&lib.get(hidden).unwrap().text);
                assert!(
                    page.contains(&format!("<td class=\"hidden\">(hidden) {t}</td>")),
                    "{hidden} marked hidden"
                );
            }
        }
    }
    // Atom texts with an apostrophe are written as entities, never raw.
    let raw = lib
        .atoms()
        .iter()
        .find(|a| genes.genotype.values().flatten().any(|x| x == &a.id) && a.text.contains('\''));
    if let Some(a) = raw {
        assert!(!persona.contains(&a.text) && persona.contains(&esc(&a.text)));
    }
    // A room without genes (none here) or a view without the library:
    // no text to name, so the ids stand in.
    let bare = room_web::router(
        room_web::Web::open(&h.dir.path().join("room.db"), Duration::from_millis(10)).unwrap(),
    );
    let page = get(&bare, &format!("/rooms/{ROOM}/personas/{grand}")).await;
    assert!(page.contains(&esc(&genes.expressed[&TraitKind::Belief])));
}

/// G15: in `ev`, no model request carries an atom id, a kind word used as
/// a label (`belief:`), a strength value, or a historical or archetype
/// source name. (The word "strength" itself is ordinary English: seed
/// philosophies use it, so it is not grepped.)
///
/// Exclusions from the source-name grep, and why:
/// - seed source names (`Innovator`, `Moderator`, …): they are the seed
///   personas' own names, which every turn prompt shows as the speaker,
///   and a child's compose prompt names its parents on purpose;
/// - names of the room's personas (a newborn may be named like a source).
///
/// Strength values are checked as `0.NN` strings of every atom a persona
/// carries whose strength left its base (a drifted value is the only one a
/// prompt could have learned from the fold); bases are the library's own
/// numbers, so a prompt quoting one would also have to name the atom.
fn assert_no_trait_in_prompts(h: &Harness, lib: &TraitLibrary) -> usize {
    let ev = h.store.events(None).unwrap();
    let mut allowed: Vec<String> = lib
        .atoms()
        .iter()
        .filter(|a| a.source.kind == SourceKind::Seed)
        .map(|a| a.source.name.clone())
        .collect();
    let mut drifted: BTreeMap<String, f64> = BTreeMap::new();
    for room in h.store.room_ids().unwrap() {
        let mut stmt = h
            .store
            .conn()
            .prepare("SELECT DISTINCT name FROM personas WHERE session_id = ?1")
            .unwrap();
        allowed.extend(
            stmt.query_map([room.as_str()], |r| r.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap),
        );
        for (id, s) in h.store.trait_strengths(&room, lib).unwrap() {
            let base = lib.get(&id).unwrap().base_strength;
            if (s - base).abs() > 1e-9 {
                drifted.insert(id, s);
            }
        }
    }
    let mut scanned = 0;
    for e in &ev {
        let EventKind::ModelRequest(r) = &e.body else {
            continue;
        };
        let text = r.body.to_string();
        let lower = text.to_lowercase();
        let at = || format!("{:?} request of {} (seq {})", r.purpose, e.actor.id, e.seq);
        for a in lib.atoms() {
            assert!(!text.contains(&a.id), "atom id {} in the {}", a.id, at());
            if a.source.kind != SourceKind::Seed && !allowed.contains(&a.source.name) {
                assert!(
                    !room_core::traits::contains_word(&text, &a.source.name),
                    "source {:?} in the {}",
                    a.source.name,
                    at()
                );
            }
        }
        for kind in TraitKind::ALL {
            let label = format!("{}:", kind.as_str());
            assert!(
                !labelled(&lower, &label),
                "kind label {label:?} in the {}",
                at()
            );
        }
        for (id, s) in &drifted {
            assert!(
                !text.contains(&format!("{s:.2}")),
                "{id}'s strength {s:.2} in the {}",
                at()
            );
        }
        scanned += 1;
    }
    scanned
}

/// `label` (`belief:`) in `text` as a word of its own: not the tail of a
/// longer name such as the mutation operator `drop_belief:`.
fn labelled(text: &str, label: &str) -> bool {
    text.match_indices(label).any(|(i, _)| {
        !text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

#[tokio::test]
async fn no_trait_id_in_any_prompt() {
    let lib = library();
    let mut scanned = 0;
    // Every scenario of this file that calls a model: births with compose
    // calls (two generations, mutated, a newcomer) and a whole day.
    let h = Harness::new("traits_prompts_children");
    two_generations(&h, 0.0).await;
    scanned += assert_no_trait_in_prompts(&h, &lib);
    let h = Harness::new("traits_prompts_mutated");
    two_generations(&h, 1.0).await;
    scanned += assert_no_trait_in_prompts(&h, &lib);
    let h = Harness::new("traits_prompts_newcomer");
    newcomer(&h).await;
    scanned += assert_no_trait_in_prompts(&h, &lib);
    let h = Harness::new("traits_prompts_day");
    chosen_day(&h).await;
    let day = assert_no_trait_in_prompts(&h, &lib);
    assert!(day >= 5, "a whole day of turns, reflections and a compose");
    scanned += day;
    // v2.2 Task 5b (G17–G19): the new prompt text (a persona's want line,
    // the speaking allowance and give_floor) is scanned too, and is there.
    let h = Harness::new("traits_prompts_allowance");
    allowance_days(&h).await;
    let days = assert_no_trait_in_prompts(&h, &lib);
    let bodies: Vec<String> = h
        .store
        .events(None)
        .unwrap()
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => Some(r.body.to_string()),
            _ => None,
        })
        .collect();
    assert!(
        bodies
            .iter()
            .any(|b| b.contains("left today). Silence costs nothing."))
    );
    assert!(bodies.iter().any(|b| b.contains("\"give_floor\"")));
    // Each want as it reads inside a JSON body (escaped, unquoted).
    let wants: Vec<String> = lib
        .atoms()
        .iter()
        .filter(|a| a.kind == TraitKind::Wants)
        .map(|a| {
            let j = serde_json::to_string(a.text.trim()).unwrap();
            j[1..j.len() - 1].to_owned()
        })
        .collect();
    assert!(
        bodies
            .iter()
            .any(|b| wants.iter().any(|w| b.contains(w.as_str()))),
        "a want line reached a prompt"
    );
    scanned += days;
    assert!(scanned >= 10, "only {scanned} requests");
}

// v2.2 Task 5b
/// wants_allowance.rs's `allowance` room: two days of the speaking
/// allowance, a gift and voiceless personas.
async fn allowance_days(h: &Harness) {
    let cfg = room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 5\nspeak_beats = 2\n\
         [persona]\nmutation_rate = 0.0\n",
    ));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("allowance")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(
        engine.run(Some(2)).await.unwrap(),
        room_engine::day::DayOutcome::Completed
    );
}
