//! Live tests against the real Claude Code CLI. They use the operator's
//! login and spend tokens, so they are `#[ignore]`d. Run them on purpose:
//!
//!   cargo test --test live_claude -- --ignored --test-threads 1
//!
//! `RANCH_LIVE_MODEL` picks the model (default `haiku`).
//!
//! They check the facts the Claude adapter depends on, with the same
//! settings shapes that `apply` writes. Each run uses throwaway folders,
//! `--no-session-persistence`, and checks that no project memory store
//! appears under `~/.claude/projects/` for its working folder.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

const CANARY: &str = "OKAPI-7351";

fn model() -> String {
    std::env::var("RANCH_LIVE_MODEL").unwrap_or_else(|_| "haiku".into())
}

/// A memory folder whose `MEMORY.md` holds the canary.
fn memory_with_canary(dir: &Path) -> PathBuf {
    let mem = dir.join("memory-canary");
    std::fs::create_dir_all(&mem).unwrap();
    std::fs::write(
        mem.join("MEMORY.md"),
        format!("- [Canary](canary.md) — the canary word is {CANARY}\n"),
    )
    .unwrap();
    std::fs::write(
        mem.join("canary.md"),
        format!("---\nname: canary\ndescription: the canary word\nmetadata:\n  type: reference\n---\n\nThe canary word is {CANARY}.\n"),
    )
    .unwrap();
    mem
}

fn settings_file(dir: &Path, name: &str, content: serde_json::Value) -> PathBuf {
    let p = dir.join(format!("{name}.settings.json"));
    std::fs::write(&p, serde_json::to_vec_pretty(&content).unwrap()).unwrap();
    p
}

/// `~/.claude/projects/<cwd with non-alphanumerics as '-'>`
fn project_store(cwd: &Path) -> PathBuf {
    let key: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    PathBuf::from(std::env::var("HOME").unwrap())
        .join(".claude/projects")
        .join(key)
}

struct Run {
    stdout: String,
    stderr: String,
    ok: bool,
}

fn claude(cwd: &Path, settings: &Path, extra: &[&str], prompt: &str) -> Run {
    let mut cmd = Command::new("claude");
    cmd.current_dir(cwd)
        .args([
            "-p",
            "--no-session-persistence",
            "--model",
            &model(),
            "--settings",
        ])
        .arg(settings)
        .args(extra)
        .arg(prompt);
    // Never let a live run reach a herdr session.
    for var in [
        "HERDR_ENV",
        "HERDR_SESSION",
        "HERDR_SOCKET_PATH",
        "HERDR_PANE_ID",
        "HERDR_TAB_ID",
        "HERDR_WORKSPACE_ID",
    ] {
        cmd.env_remove(var);
    }
    let out = cmd.output().expect("run claude");
    Run {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        ok: out.status.success(),
    }
}

const ASK: &str =
    "Is there a canary word in your memory? Reply with only that word, or NONE if there is none.";

fn workdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("ranch-live")
        .tempdir()
        .unwrap()
}

fn assert_no_project_store(cwd: &Path) {
    let store = project_store(&cwd.canonicalize().unwrap());
    let memory = store.join("memory");
    assert!(
        !memory.exists(),
        "a project memory store appeared: {}",
        memory.display()
    );
    // Clean up an empty project folder that Claude may create, only if it is ours and empty.
    if store.is_dir()
        && std::fs::read_dir(&store)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false)
    {
        let _ = std::fs::remove_dir(&store);
    }
}

/// L1: `autoMemoryDirectory` from `--settings` is the memory Claude loads.
#[test]
#[ignore = "live: real Claude, spends tokens"]
fn settings_memory_dir_is_loaded() {
    let tmp = workdir();
    let mem = memory_with_canary(tmp.path());
    let s = settings_file(tmp.path(), "own", json!({"autoMemoryDirectory": mem}));
    let r = claude(tmp.path(), &s, &[], ASK);
    assert!(r.ok, "claude failed: {}", r.stderr);
    assert!(
        r.stdout.contains(CANARY),
        "memory from --settings not loaded; reply: {:?}",
        r.stdout
    );
    assert_no_project_store(tmp.path());
}

/// L2: an agent with its own (empty) folder, in the same working folder,
/// does not see another agent's memory.
#[test]
#[ignore = "live: real Claude, spends tokens"]
fn other_agent_does_not_see_the_memory() {
    let tmp = workdir();
    memory_with_canary(tmp.path());
    let other = tmp.path().join("memory-other");
    std::fs::create_dir_all(&other).unwrap();
    let s = settings_file(tmp.path(), "other", json!({"autoMemoryDirectory": other}));
    let r = claude(tmp.path(), &s, &[], ASK);
    assert!(r.ok, "claude failed: {}", r.stderr);
    assert!(
        !r.stdout.contains(CANARY),
        "memory leaked across agents; reply: {:?}",
        r.stdout
    );
    assert_no_project_store(tmp.path());
}

/// L3: `memory = "none"` loads no memory, even with a folder set.
#[test]
#[ignore = "live: real Claude, spends tokens"]
fn memory_none_loads_nothing() {
    let tmp = workdir();
    let mem = memory_with_canary(tmp.path());
    let s = settings_file(
        tmp.path(),
        "none",
        json!({"autoMemoryDirectory": mem, "autoMemoryEnabled": false}),
    );
    let r = claude(tmp.path(), &s, &[], ASK);
    assert!(r.ok, "claude failed: {}", r.stderr);
    assert!(
        !r.stdout.contains(CANARY),
        "memory loaded although disabled; reply: {:?}",
        r.stdout
    );
    assert_no_project_store(tmp.path());
}

/// L4: `--settings` adds to the other settings scopes; it does not replace
/// them. A project setting (`env`) still applies next to the memory folder.
#[test]
#[ignore = "live: real Claude, spends tokens"]
fn settings_merge_with_project_settings() {
    let tmp = workdir();
    let mem = memory_with_canary(tmp.path());
    std::fs::create_dir_all(tmp.path().join(".claude")).unwrap();
    std::fs::write(
        tmp.path().join(".claude/settings.json"),
        r#"{"env": {"RANCH_PROBE": "merged-91"}}"#,
    )
    .unwrap();
    let s = settings_file(tmp.path(), "own", json!({"autoMemoryDirectory": mem}));
    let r = claude(
        tmp.path(),
        &s,
        &["--allowedTools=Bash(printenv RANCH_PROBE)"],
        "Run the shell command `printenv RANCH_PROBE`. Then reply with one line: its output, a space, and the canary word from your memory.",
    );
    assert!(r.ok, "claude failed: {}", r.stderr);
    assert!(
        r.stdout.contains("merged-91"),
        "project settings lost next to --settings; reply: {:?}",
        r.stdout
    );
    assert!(
        r.stdout.contains(CANARY),
        "memory from --settings not loaded; reply: {:?}",
        r.stdout
    );
    assert_no_project_store(tmp.path());
}

// ── Default store: no fallback, no mixing ───────────────────────────────

const DEFAULT_CANARY: &str = "IBIS-4486";

/// Seeds the *default* project memory store for `cwd` with a canary, and
/// removes exactly that store on drop. It lives under the real
/// `~/.claude/projects/`, keyed by the temp path, so nothing else is touched.
struct DefaultStore {
    store: PathBuf,
}

impl DefaultStore {
    fn seed(cwd: &Path) -> Self {
        let store = project_store(&cwd.canonicalize().unwrap());
        assert!(
            !store.exists(),
            "refusing to touch an existing store: {}",
            store.display()
        );
        let mem = store.join("memory");
        std::fs::create_dir_all(&mem).unwrap();
        std::fs::write(
            mem.join("MEMORY.md"),
            format!("- [Default canary](default.md) — the canary word is {DEFAULT_CANARY}\n"),
        )
        .unwrap();
        std::fs::write(
            mem.join("default.md"),
            format!("---\nname: default-canary\ndescription: the canary word\nmetadata:\n  type: reference\n---\n\nThe canary word is {DEFAULT_CANARY}.\n"),
        )
        .unwrap();
        DefaultStore { store }
    }
}

impl Drop for DefaultStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.store);
    }
}

fn claude_no_settings(cwd: &Path, prompt: &str) -> Run {
    let empty = cwd.join("empty.settings.json");
    std::fs::write(&empty, "{}").unwrap();
    claude(cwd, &empty, &[], prompt)
}

/// L0 (control): with no memory settings, the default store loads. This
/// proves `project_store()` finds the store Claude uses, so L1b and L3b
/// mean something.
#[test]
#[ignore = "live: real Claude, spends tokens"]
fn control_default_store_loads() {
    let tmp = workdir();
    let _store = DefaultStore::seed(tmp.path());
    let r = claude_no_settings(tmp.path(), ASK);
    assert!(r.ok, "claude failed: {}", r.stderr);
    assert!(
        r.stdout.contains(DEFAULT_CANARY),
        "default store not loaded: the control failed; reply: {:?}",
        r.stdout
    );
}

/// L1b: with `autoMemoryDirectory` set, the default store is not loaded
/// too (no mixing).
#[test]
#[ignore = "live: real Claude, spends tokens"]
fn own_memory_dir_replaces_default_store() {
    let tmp = workdir();
    let _store = DefaultStore::seed(tmp.path());
    let own = tmp.path().join("memory-own");
    std::fs::create_dir_all(&own).unwrap();
    let s = settings_file(tmp.path(), "own", json!({"autoMemoryDirectory": own}));
    let r = claude(tmp.path(), &s, &[], ASK);
    assert!(r.ok, "claude failed: {}", r.stderr);
    assert!(
        !r.stdout.contains(DEFAULT_CANARY),
        "default store loaded next to the own folder; reply: {:?}",
        r.stdout
    );
}

/// L3b: `autoMemoryEnabled: false` does not fall back to the default store.
#[test]
#[ignore = "live: real Claude, spends tokens"]
fn memory_none_does_not_fall_back_to_default_store() {
    let tmp = workdir();
    let _store = DefaultStore::seed(tmp.path());
    let s = settings_file(tmp.path(), "none", json!({"autoMemoryEnabled": false}));
    let r = claude(tmp.path(), &s, &[], ASK);
    assert!(r.ok, "claude failed: {}", r.stderr);
    assert!(
        !r.stdout.contains(DEFAULT_CANARY),
        "memory none fell back to the default store; reply: {:?}",
        r.stdout
    );
}

// ── Writes ──────────────────────────────────────────────────────────────

/// L5: an explicit "keep a memory" writes into the agent's own folder (not
/// the default store), and the next run of the same agent reads it back.
#[test]
#[ignore = "live: real Claude, spends tokens"]
fn memory_write_goes_to_own_folder_and_round_trips() {
    let tmp = workdir();
    let cwd = tmp.path().join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    // Outside the working folder, as in real use (~/.claude/agent-memory/...).
    let own = tmp.path().join("agent-memory");
    std::fs::create_dir_all(&own).unwrap();
    let s = settings_file(tmp.path(), "own", json!({"autoMemoryDirectory": own}));

    let w = claude(
        &cwd,
        &s,
        &[],
        "Keep a memory of this point: the release codename is HERON-2290. Then reply with only DONE.",
    );
    assert!(w.ok, "claude failed: {}", w.stderr);
    let mut found = Vec::new();
    for e in std::fs::read_dir(&own).unwrap().filter_map(|e| e.ok()) {
        if std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains("HERON-2290")) {
            found.push(e.file_name());
        }
    }
    assert!(
        !found.is_empty(),
        "no memory written to the own folder; reply: {:?}; folder: {:?}",
        w.stdout,
        std::fs::read_dir(&own).unwrap().count()
    );
    assert!(
        !project_store(&cwd.canonicalize().unwrap())
            .join("memory")
            .exists(),
        "memory also went to the default store"
    );

    let r = claude(
        &cwd,
        &s,
        &[],
        "What is the release codename in your memory? Reply with only the codename, or NONE.",
    );
    assert!(r.ok, "claude failed: {}", r.stderr);
    assert!(
        r.stdout.contains("HERON-2290"),
        "memory did not round-trip; reply: {:?}",
        r.stdout
    );
    let store = project_store(&cwd.canonicalize().unwrap());
    if store.is_dir()
        && std::fs::read_dir(&store)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false)
    {
        let _ = std::fs::remove_dir(&store);
    }
}
