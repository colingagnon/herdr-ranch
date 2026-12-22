//! Preflight checks: commands that must pass before a program starts.
//!
//! A program declares its checks (`preflight`), and ranch knows nothing
//! about what they test. `ranch run` runs them in the pane, in order,
//! before it starts the program:
//! - A check passes on exit status 0. A check that runs longer than
//!   [`CHECK_TIMEOUT`] fails.
//! - When a check fails and has a `repair`, the pane runs the repair in
//!   the foreground (for example an interactive login), then the check
//!   again.
//! - When the check still fails, or has no repair, the program is
//!   blocked: `ranch run` prints the reason and exits to the shell.
//!
//! Many panes can start at the same time, for example at `ranch boot`.
//! One lock file per check makes them take turns. While one pane runs a
//! repair, the others wait on the lock, with no timer, and then use its
//! result: one repair serves all of them. A pane that the user closes
//! during a repair leaves a "did not finish" result, so the waiting
//! panes stay blocked and do not start a second repair.
//!
//! Nothing retries by itself. `ranch run` in the pane retries; so does
//! the next focus of the workspace, because a blocked pane gives up its
//! claim for the server run.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::Check;
use crate::paths;
use crate::shell::quote;

/// The longest time a check may run. A check that hangs fails.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// How often a running check is looked at, to apply [`CHECK_TIMEOUT`].
const CHECK_TICK: Duration = Duration::from_millis(20);

/// At most this many lines of a failed check's output go into the reason.
const REASON_LINES: usize = 5;

/// The result of the preflight checks of one program.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every check passed.
    Ready,
    /// A check failed. The reason names the check and its output.
    Blocked(String),
}

/// The last result of one check, shared by the panes of a session.
#[derive(Debug, Serialize, Deserialize)]
struct Shared {
    /// When the result was written, in nanoseconds since the Unix epoch.
    at: u128,
    /// Whether the check passed.
    ok: bool,
    /// Why it failed.
    #[serde(default)]
    reason: String,
}

/// How to run checks and repairs.
pub struct Runner<'a> {
    /// The path of `argv[0]`.
    pub resolve: &'a dyn Fn(&str) -> Result<PathBuf>,
    /// Env to add: the program's own, so that a check sees what the
    /// program sees.
    pub env: &'a BTreeMap<String, String>,
}

impl Runner<'_> {
    /// A command for `argv`, with the env added.
    fn command(&self, argv: &[String]) -> Result<Command> {
        let (program, args) = argv.split_first().context("empty command")?;
        let mut cmd = Command::new((self.resolve)(program)?);
        cmd.args(args).envs(self.env);
        Ok(cmd)
    }
}

/// Run `checks` in order for the program of pane `pane_id`. Stops at the
/// first check that stays failed. Messages go to stderr.
pub fn run(session: &str, pane_id: &str, checks: &[Check], r: &Runner) -> Result<Outcome> {
    let dir = paths::session_dir(session)?.join("preflight");
    std::fs::create_dir_all(&dir)?;
    for check in checks {
        if let Outcome::Blocked(reason) = run_one(&dir, pane_id, check, r)? {
            return Ok(Outcome::Blocked(reason));
        }
    }
    Ok(Outcome::Ready)
}

/// Run one check, under its lock.
fn run_one(dir: &Path, pane_id: &str, check: &Check, r: &Runner) -> Result<Outcome> {
    let key = key(check);
    let since = now();
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(format!("{key}.lock")))?;
    let owner_file = dir.join(format!("{key}.owner"));
    let result_file = dir.join(format!("{key}.json"));
    if lock.try_lock().is_err() {
        let owner = std::fs::read_to_string(&owner_file).unwrap_or_default();
        eprintln!(
            "ranch: waiting for `{}`{}",
            show(&check.check),
            match owner.trim() {
                "" => String::new(),
                o => format!(" (its repair runs in pane {o})"),
            }
        );
        lock.lock().context("wait for the preflight lock")?;
    }
    // A result written while this pane waited is fresh: use it.
    if let Some(shared) = read(&result_file).filter(|s| s.at > since) {
        return Ok(if shared.ok {
            Outcome::Ready
        } else {
            Outcome::Blocked(shared.reason)
        });
    }
    let mut outcome = attempt(&check.check, r);
    if let (Outcome::Blocked(reason), Some(repair)) = (&outcome, &check.repair) {
        eprintln!("ranch: {reason}");
        eprintln!("ranch: running the repair: {}", show(repair));
        std::fs::write(&owner_file, pane_id)?;
        write(
            &result_file,
            false,
            &format!(
                "the repair `{}` in pane {pane_id} did not finish",
                show(repair)
            ),
        )?;
        outcome = match foreground(repair, r) {
            Ok(()) => attempt(&check.check, r),
            Err(e) => Outcome::Blocked(format!("the repair `{}` failed: {e:#}", show(repair))),
        };
        let _ = std::fs::remove_file(&owner_file);
    }
    match &outcome {
        Outcome::Ready => write(&result_file, true, "")?,
        Outcome::Blocked(reason) => write(&result_file, false, reason)?,
    }
    Ok(outcome)
}

/// Run `argv` once, with its output captured and a time limit.
fn attempt(argv: &[String], r: &Runner) -> Outcome {
    match capture(argv, r) {
        Ok((true, _)) => Outcome::Ready,
        Ok((false, output)) => {
            let lines: Vec<&str> = output.lines().filter(|l| !l.trim().is_empty()).collect();
            let tail = lines[lines.len().saturating_sub(REASON_LINES)..].join("\n");
            Outcome::Blocked(if tail.is_empty() {
                format!("the check `{}` failed", show(argv))
            } else {
                format!("the check `{}` failed:\n{tail}", show(argv))
            })
        }
        Err(e) => Outcome::Blocked(format!("the check `{}` failed: {e:#}", show(argv))),
    }
}

/// Run `argv` with no input. Returns whether it exited 0, and its stdout
/// and stderr. Kills it after [`CHECK_TIMEOUT`].
fn capture(argv: &[String], r: &Runner) -> Result<(bool, String)> {
    let mut child = r
        .command(argv)?
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("run {}", argv[0]))?;
    let readers = [
        drain(
            child
                .stdout
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
        ),
        drain(
            child
                .stderr
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
        ),
    ];
    let deadline = Instant::now() + CHECK_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("no result after {}s", CHECK_TIMEOUT.as_secs());
        }
        std::thread::sleep(CHECK_TICK);
    };
    let output: String = readers
        .into_iter()
        .map(|r| r.join().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    Ok((status.success(), output))
}

/// Read a pipe to its end on a thread, so that a full pipe never stops
/// the child.
fn drain(pipe: Option<Box<dyn Read + Send>>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    })
}

/// Run `argv` in the foreground, with the pane's terminal.
fn foreground(argv: &[String], r: &Runner) -> Result<()> {
    let status = r
        .command(argv)?
        .status()
        .with_context(|| format!("run {}", argv[0]))?;
    anyhow::ensure!(status.success(), "{status}");
    Ok(())
}

/// The file name of a check: a stable hash of its argv (FNV-1a).
fn key(check: &Check) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for arg in &check.check {
        for byte in arg.bytes().chain([0]) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// Now, in nanoseconds since the Unix epoch.
fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

/// Read a shared result. A missing or broken file is no result.
fn read(path: &Path) -> Option<Shared> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Write a shared result, stamped now. Write and rename, so that a reader
/// never sees half a file.
fn write(path: &Path, ok: bool, reason: &str) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = File::create(&tmp)?;
    file.write_all(&serde_json::to_vec(&Shared {
        at: now(),
        ok,
        reason: reason.to_owned(),
    })?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// argv as one line, for messages.
fn show(argv: &[String]) -> String {
    argv.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::{Outcome, Runner, attempt, key, run_one};
    use crate::config::Check;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn sh(script: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script.into()]
    }

    fn resolve(name: &str) -> anyhow::Result<PathBuf> {
        Ok(name.into())
    }

    /// Run a check with `env` added.
    fn check(argv: &[String], env: &[(&str, &str)]) -> Outcome {
        let env: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        attempt(
            argv,
            &Runner {
                resolve: &resolve,
                env: &env,
            },
        )
    }

    #[test]
    fn check_sees_the_program_env() {
        let argv = sh(r#"test "$RANCH_TEST_VAR" = yes"#);
        assert_eq!(check(&argv, &[("RANCH_TEST_VAR", "yes")]), Outcome::Ready);
        assert!(matches!(check(&argv, &[]), Outcome::Blocked(_)));
    }

    #[test]
    fn exit_zero_is_ready() {
        assert_eq!(check(&sh("exit 0"), &[]), Outcome::Ready);
    }

    #[test]
    fn failure_reason_holds_the_last_lines() {
        let Outcome::Blocked(reason) = check(&sh("seq 1 9; echo gone >&2; exit 3"), &[]) else {
            panic!("the check passed");
        };
        assert!(reason.contains("gone"), "{reason}");
        assert!(!reason.contains("\n4\n"), "{reason}");
    }

    #[test]
    fn missing_program_blocks() {
        let argv = vec!["/nonexistent/check".to_owned()];
        assert!(matches!(check(&argv, &[]), Outcome::Blocked(_)));
    }

    #[test]
    fn key_depends_on_argv_only() {
        let a = Check {
            check: sh("true"),
            repair: None,
        };
        let b = Check {
            check: sh("true"),
            repair: Some(sh("echo")),
        };
        let c = Check {
            check: vec!["sh -c".into(), "true".into()],
            repair: None,
        };
        assert_eq!(key(&a), key(&b));
        assert_ne!(key(&a), key(&c));
    }

    /// Run one check of `dir` as pane `pane`, with no env.
    fn start(dir: &std::path::Path, pane: &str, c: &Check) -> Outcome {
        let env = BTreeMap::new();
        let runner = Runner {
            resolve: &resolve,
            env: &env,
        };
        run_one(dir, pane, c, &runner).unwrap()
    }

    #[test]
    fn panes_that_start_together_share_one_repair() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().display().to_string();
        let c = Check {
            check: sh(&format!("test -f {root}/ready")),
            // A second run fails at mkdir.
            repair: Some(sh(&format!(
                "sleep 0.5; mkdir {root}/once && touch {root}/ready"
            ))),
        };
        let dir = tmp.path().join("preflight");
        std::fs::create_dir(&dir).unwrap();
        let first = {
            let (dir, c) = (dir.clone(), c.clone());
            std::thread::spawn(move || start(&dir, "w1:p1", &c))
        };
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert_eq!(start(&dir, "w1:p2", &c), Outcome::Ready);
        assert_eq!(first.join().unwrap(), Outcome::Ready);
    }

    #[test]
    fn a_failed_repair_blocks_the_waiting_panes_too() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().display().to_string();
        let c = Check {
            check: sh("exit 1"),
            repair: Some(sh(&format!("sleep 0.5; mkdir {root}/once; exit 1"))),
        };
        let dir = tmp.path().join("preflight");
        std::fs::create_dir(&dir).unwrap();
        let first = {
            let (dir, c) = (dir.clone(), c.clone());
            std::thread::spawn(move || start(&dir, "w1:p1", &c))
        };
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(matches!(start(&dir, "w1:p2", &c), Outcome::Blocked(_)));
        assert!(matches!(first.join().unwrap(), Outcome::Blocked(_)));
        // The second pane did not run a repair of its own.
        assert!(tmp.path().join("once").is_dir());
    }

    #[test]
    fn a_check_that_hangs_fails() {
        let started = std::time::Instant::now();
        assert!(matches!(check(&sh("sleep 30"), &[]), Outcome::Blocked(_)));
        assert!(started.elapsed() < std::time::Duration::from_secs(15));
    }
}
