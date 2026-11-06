//! Final review I2 (ruling D40): the code-built rolling day summary.
//!
//! Ways it can fail, each covered below:
//! - An empty day yields a non-empty summary (a stray heading).
//! - Entries are out of order, multi-line, or uncapped.
//! - Over the total cap it keeps the oldest entries instead of the most
//!   recent, cuts an entry in half, or does not say entries were left out.
//! - It is not deterministic.

use room_engine::turn::{DAY_SUMMARY_CAP, summarize_day};

fn turn(round: u32, who: &str, text: &str) -> (u32, String, String) {
    (round, who.to_owned(), text.to_owned())
}

#[test]
fn empty_day_is_empty() {
    assert_eq!(summarize_day(&[]), "");
}

#[test]
fn one_capped_line_per_turn_oldest_first() {
    let long = "x".repeat(2000);
    let s = summarize_day(&[
        turn(1, "innovator", "Hello.\nSecond line."),
        turn(1, "moderator", &long),
        turn(2, "skeptic", "No."),
    ]);
    let lines: Vec<&str> = s.lines().collect();
    assert_eq!(lines.len(), 3, "{s}");
    assert_eq!(lines[0], "- round 1, innovator: Hello. Second line.");
    assert!(lines[1].starts_with("- round 1, moderator: xxx"));
    assert!(lines[1].ends_with('…'), "each entry is capped");
    assert!(lines[1].chars().count() < 600);
    assert_eq!(lines[2], "- round 2, skeptic: No.");
    assert_eq!(
        s,
        summarize_day(&[
            turn(1, "innovator", "Hello.\nSecond line."),
            turn(1, "moderator", &long),
            turn(2, "skeptic", "No."),
        ])
    );
}

#[test]
fn over_the_cap_keeps_the_most_recent_whole_entries() {
    let turns: Vec<_> = (1..=40)
        .map(|r| turn(r, "innovator", &format!("turn {r} {}", "y".repeat(300))))
        .collect();
    let s = summarize_day(&turns);
    assert!(
        s.chars().count() <= DAY_SUMMARY_CAP,
        "{}",
        s.chars().count()
    );
    let lines: Vec<&str> = s.lines().collect();
    assert!(
        lines[0].starts_with("- (") && lines[0].contains("earlier turns"),
        "{}",
        lines[0]
    );
    assert!(
        lines
            .last()
            .unwrap()
            .starts_with("- round 40, innovator: turn 40 ")
    );
    for l in &lines[1..] {
        assert!(l.starts_with("- round "), "{l}");
        assert!(l.ends_with('y'), "an entry was cut: {l}");
    }
    let kept = lines.len() - 1;
    let omitted: usize = lines[0]
        .trim_start_matches("- (")
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(kept + omitted, 40);
}
