//! Ruling D41: no committed golden may hold a machine-specific path.
//!
//! Ways it can fail, each covered below:
//! - `room.started.config` (or any event) records this checkout's absolute
//!   path, so the goldens pass only where they were written and fail in
//!   another checkout, a harness or CI.
//! - A home-directory path (`/Users/…`, `/home/…`) from any machine slips
//!   into an artifact.

use std::path::Path;

#[test]
fn no_golden_holds_a_machine_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let checkout = root
        .canonicalize()
        .expect("workspace root")
        .display()
        .to_string();
    let artifacts = root.join("tests/e2e/artifacts");
    let mut bad = vec![];
    let mut checked = 0;
    for entry in std::fs::read_dir(&artifacts).expect("artifacts dir") {
        let path = entry.unwrap().path();
        if !path.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        checked += 1;
        for needle in [checkout.as_str(), "/Users/", "/home/"] {
            if text.contains(needle) {
                bad.push(format!("{} contains {needle:?}", path.display()));
            }
        }
    }
    assert!(checked > 10, "only {checked} artifacts found");
    assert!(
        bad.is_empty(),
        "machine paths in goldens:\n{}",
        bad.join("\n")
    );
}
