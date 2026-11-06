//! v0 Task 14: the Linux VPS deploy kit (`deploy/`, `docs/deploy.md`).
//!
//! Nothing here provisions, reaches a server or the network: the files are
//! read as text and `backup.sh` runs against a temp data dir through its
//! test-only overrides (`ROOM_ENV_FILE`, `ROOM_ENV_OWNER`, `ROOM_DATA_DIR`,
//! `ROOM_BACKUP_DIR`).
//!
//! Ways it can fail, each covered below:
//! - A secret value lands in the unit or the env template, or the template
//!   names a var room.toml.example does not (or misses one).
//! - The unit restarts around `stop-all` (exit 4) or a room that has ended
//!   (exit 5), runs `room start` (crash loop, D4) or `room resume` (would
//!   release stop-all, D21), or reads keys from anywhere but the env file.
//! - `backup.sh` runs with a secrets file readable by others, or owned by
//!   someone else, and writes anything; or it copies `room.db` unsafely
//!   under WAL, drops `exports/`, or keeps backups forever.
//! - The script has shellcheck findings.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;

use room_core::id::SeqIdGen;
use room_core::time::SystemClock;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// `(?i)(sk-|key\s*=\s*\S{8,})` without a regex crate.
fn looks_secret(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    if l.contains("sk-") {
        return true;
    }
    let mut rest = l.as_str();
    while let Some(i) = rest.find("key") {
        let after = rest[i + 3..].trim_start();
        if let Some(v) = after.strip_prefix('=') {
            let v = v.trim_start();
            let token: String = v.chars().take_while(|c| !c.is_whitespace()).collect();
            if token.chars().count() >= 8 {
                return true;
            }
        }
        rest = &rest[i + 3..];
    }
    false
}

#[test]
fn the_secret_matcher_matches_what_it_must() {
    assert!(looks_secret("ANTHROPIC_API_KEY=sk-ant-123"));
    assert!(looks_secret("api_key = abcdefgh"));
    assert!(looks_secret("BRAVE_API_KEY=BSAxxxxxxxxx"));
    assert!(!looks_secret("BRAVE_API_KEY="));
    assert!(!looks_secret("EnvironmentFile=/etc/room/room.env"));
}

/// The env var names room.toml.example reads keys from (v1 Task 8: every
/// `*_env` key, so `[smtp]`'s too).
fn example_env_names() -> BTreeSet<String> {
    read("room.toml.example")
        .lines()
        .filter_map(|l| {
            let l = l.split('#').next()?.trim();
            let (k, v) = l.split_once('=')?;
            k.trim()
                .ends_with("_env")
                .then(|| v.trim().trim_matches('"').to_owned())
        })
        .collect()
}

#[test]
fn unit_and_env_template_hold_no_secret_values() {
    for file in [
        "deploy/room.service",
        "deploy/room.env.template",
        "deploy/room-backup.service",
        "deploy/room-backup.timer",
        "deploy/backup.sh",
    ] {
        for line in read(file).lines() {
            assert!(!looks_secret(line), "{file}: {line}");
        }
    }
    let names = example_env_names();
    assert!(names.len() >= 4, "{names:?}");
    let mut template = BTreeSet::new();
    for line in read("deploy/room.env.template").lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let name = t
            .strip_suffix('=')
            .unwrap_or_else(|| panic!("not a bare NAME= line: {line:?}"));
        assert!(
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'),
            "{line:?}"
        );
        template.insert(name.to_owned());
    }
    assert_eq!(
        template, names,
        "the template names exactly room.toml.example's key vars"
    );
}

fn directives(unit: &str) -> Vec<(String, String)> {
    unit.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.starts_with('#') || l.starts_with('[') {
                return None;
            }
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect()
}

fn get<'a>(d: &'a [(String, String)], key: &str) -> Vec<&'a str> {
    d.iter()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .collect()
}

#[test]
fn unit_has_restart_and_envfile() {
    let unit = read("deploy/room.service");
    let d = directives(&unit);
    assert_eq!(get(&d, "Restart"), ["on-failure"]);
    // Final review I1 (ruling D39): the router retries short outages
    // itself; the unit's start limit only catches a real, lasting failure
    // (20 starts an hour, a minute apart), not a few minutes of 429s.
    assert_eq!(get(&d, "RestartSec"), ["60"]);
    assert_eq!(get(&d, "StartLimitIntervalSec"), ["3600"]);
    assert_eq!(get(&d, "StartLimitBurst"), ["20"]);
    assert_eq!(get(&d, "User"), ["room"]);
    assert_eq!(get(&d, "WorkingDirectory"), ["/var/lib/room"]);
    assert_eq!(get(&d, "EnvironmentFile"), ["/etc/room/room.env"]);
    // Ruling D21: `room run`, never `start` (D4 crash loop) or `resume`
    // (it would release stop-all).
    assert_eq!(
        get(&d, "ExecStart"),
        ["/usr/local/bin/room run --config /var/lib/room/room.toml"]
    );
    // Fix round 1 (ruling D23): no ExecStop. systemd stops the process
    // with its normal signal, a restart or reboot continues the room via
    // `room run`, and only an explicit `room stop-all` holds it down.
    assert!(get(&d, "ExecStop").is_empty(), "{:?}", get(&d, "ExecStop"));
    assert!(
        !unit.contains("ExecStop"),
        "no ExecStop, not even commented"
    );
    let prevent: BTreeSet<&str> = get(&d, "RestartPreventExitStatus")
        .iter()
        .flat_map(|v| v.split_whitespace())
        .collect();
    for code in ["3", "4", "5"] {
        assert!(
            prevent.contains(code),
            "exit {code} must not be restarted: {prevent:?}"
        );
    }
    // No command of the unit releases stop-all.
    for (k, v) in &d {
        if k.starts_with("Exec") {
            assert!(!v.contains("resume") && !v.contains(" start "), "{k}={v}");
        }
    }
    let timer = read("deploy/room-backup.timer");
    assert!(timer.contains("OnCalendar="), "{timer}");
    let backup = directives(&read("deploy/room-backup.service"));
    assert_eq!(get(&backup, "ExecStart"), ["/usr/local/bin/room-backup.sh"]);
    // Fix round 1: SQLite opens a WAL room.db read-write (it must create
    // -wal/-shm after a clean exit removed them), so the data dir must be
    // writable for the backup; the secrets dir stays read-only.
    let rw: Vec<&str> = get(&backup, "ReadWritePaths")
        .iter()
        .flat_map(|v| v.split_whitespace())
        .collect();
    assert!(rw.contains(&"/var/lib/room"), "{rw:?}");
    assert!(rw.contains(&"/var/backups/room"), "{rw:?}");
    assert!(!rw.contains(&"/etc/room"), "{rw:?}");
    let ro: Vec<&str> = get(&backup, "ReadOnlyPaths")
        .iter()
        .flat_map(|v| v.split_whitespace())
        .collect();
    assert!(!ro.contains(&"/var/lib/room"), "{ro:?}");
    assert!(ro.contains(&"/etc/room"), "{ro:?}");
}

struct Rig {
    dir: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let rig = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let data = rig.path("data");
        std::fs::create_dir_all(data.join("exports/room-x")).unwrap();
        std::fs::write(data.join("exports/room-x/room.json"), "{}\n").unwrap();
        // A real WAL room.db with a row in it.
        let clock = Arc::new(SystemClock);
        let store = room_store::Store::open(data.join("room.db"), clock, Arc::new(SeqIdGen::new()))
            .unwrap();
        drop(store);
        std::fs::write(rig.path("room.env"), "ANTHROPIC_API_KEY=\n").unwrap();
        rig
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn chmod(&self, rel: &str, mode: u32) {
        std::fs::set_permissions(self.path(rel), std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn backup(&self, owner: &str) -> Output {
        Command::new("bash")
            .arg(repo().join("deploy/backup.sh"))
            .env("ROOM_ENV_FILE", self.path("room.env"))
            .env("ROOM_ENV_OWNER", owner)
            .env("ROOM_DATA_DIR", self.path("data"))
            .env("ROOM_BACKUP_DIR", self.path("backups"))
            .output()
            .unwrap()
    }

    fn backups(&self) -> Vec<String> {
        match std::fs::read_dir(self.path("backups")) {
            Err(_) => vec![],
            Ok(rd) => {
                let mut v: Vec<_> = rd
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                v.sort();
                v
            }
        }
    }
}

fn me() -> String {
    let out = Command::new("id").arg("-un").output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn backup_refuses_loose_env_permissions() {
    let rig = Rig::new();
    for mode in [0o644, 0o640, 0o604, 0o700] {
        rig.chmod("room.env", mode);
        let out = rig.backup(&me());
        assert!(!out.status.success(), "mode {mode:o} accepted");
        assert!(stderr(&out).contains("0600"), "{}", stderr(&out));
        assert!(
            rig.backups().is_empty(),
            "mode {mode:o}: {:?}",
            rig.backups()
        );
    }
}

#[test]
fn backup_refuses_an_env_file_owned_by_someone_else() {
    let rig = Rig::new();
    rig.chmod("room.env", 0o600);
    let out = rig.backup("room-nobody-owns-this");
    assert!(!out.status.success());
    assert!(stderr(&out).contains("owned by"), "{}", stderr(&out));
    assert!(rig.backups().is_empty());
}

fn have(tool: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {tool}"))
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn backup_copies_the_db_and_exports_and_keeps_fourteen_days() {
    if !have("sqlite3") {
        eprintln!("note: sqlite3 is not on PATH; backup_copies_the_db… checks nothing here");
        return;
    }
    let rig = Rig::new();
    rig.chmod("room.env", 0o600);
    // Fix round 1: a WAL room.db after a clean exit (no -wal / -shm).
    let data = rig.path("data");
    assert!(!data.join("room.db-wal").exists() && !data.join("room.db-shm").exists());
    std::fs::create_dir_all(rig.path("backups")).unwrap();
    // One backup 20 days old, one 3 days old: only the old one goes.
    for (name, days) in [
        ("room-20000101T000000Z.db", 20),
        ("room-20000102T000000Z.db", 3),
    ] {
        std::fs::write(rig.path(&format!("backups/{name}")), "old").unwrap();
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
        let f = std::fs::File::options()
            .write(true)
            .open(rig.path(&format!("backups/{name}")))
            .unwrap();
        f.set_modified(t).unwrap();
    }
    let out = rig.backup(&me());
    assert!(out.status.success(), "{}", stderr(&out));
    let files = rig.backups();
    assert!(
        !files.contains(&"room-20000101T000000Z.db".to_owned()),
        "{files:?}"
    );
    assert!(
        files.contains(&"room-20000102T000000Z.db".to_owned()),
        "{files:?}"
    );
    let db = files
        .iter()
        .find(|f| f.starts_with("room-") && f.ends_with(".db") && !f.starts_with("room-2000"))
        .expect("a new db backup");
    let tar = files
        .iter()
        .find(|f| f.starts_with("exports-") && f.ends_with(".tar.gz"))
        .expect("an exports tarball");
    // The copy is a whole SQLite DB with the schema.
    let check = Command::new("sqlite3")
        .arg(rig.path(&format!("backups/{db}")))
        .arg("SELECT count(*) FROM sqlite_master WHERE name = 'events';")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&check.stdout).trim(), "1");
    let list = Command::new("tar")
        .arg("-tzf")
        .arg(rig.path(&format!("backups/{tar}")))
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&list.stdout).contains("exports/room-x/room.json"),
        "{}",
        String::from_utf8_lossy(&list.stdout)
    );
    // Backups hold the room's whole history: readable by the owner only.
    let mode = std::fs::metadata(rig.path(&format!("backups/{db}")))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "{mode:o}");
}

#[test]
fn shellcheck_clean() {
    if !have("shellcheck") {
        eprintln!("note: shellcheck is not on PATH; deploy/backup.sh was not linted");
        return;
    }
    let out = Command::new("shellcheck")
        .arg(repo().join("deploy/backup.sh"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out)
    );
}

#[test]
fn deploy_guide_covers_the_operator_steps() {
    let doc = read("docs/deploy.md");
    for needle in [
        "x86_64-unknown-linux-gnu",
        "room run",
        "room stop-all",
        "room resume",
        "RestartPreventExitStatus",
        "weekly_usd_cap",
        "prepaid",
        "restore",
        "seeds/prices.json",
        "D17",
        "https://",
        "chmod 0600",
        "ca-certificates",
        "StartLimitBurst=20",
    ] {
        assert!(
            doc.contains(needle),
            "docs/deploy.md does not mention {needle:?}"
        );
    }
}

// Fix round 1: the `.backup` dot-command quotes its target in single
// quotes; a backup dir containing one is refused before anything runs.
#[test]
fn backup_refuses_a_single_quote_in_the_backup_dir() {
    let rig = Rig::new();
    rig.chmod("room.env", 0o600);
    let out = Command::new("bash")
        .arg(repo().join("deploy/backup.sh"))
        .env("ROOM_ENV_FILE", rig.path("room.env"))
        .env("ROOM_ENV_OWNER", me())
        .env("ROOM_DATA_DIR", rig.path("data"))
        .env("ROOM_BACKUP_DIR", rig.path("it's"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("single quote"), "{}", stderr(&out));
    assert!(!rig.path("it's").exists(), "nothing written");
}
