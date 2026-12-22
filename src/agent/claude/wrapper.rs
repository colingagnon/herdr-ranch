//! The `claude` wrapper.
//!
//! When the ranch binary runs under the name `claude` (a link in a folder
//! before the real `claude` on PATH), it gives a hand-typed `claude` the
//! right agent identity, then runs the real `claude`. It never blocks a
//! start: on any error in the identity lookup, it runs `claude` unchanged.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result};

use super::{BINARY, quarantine_settings, settings_path};
use crate::agent::AGENT_ID_VAR;
use crate::paths;
use crate::state::ManagedPane;
use crate::state::State;
use crate::tokens;

/// The env var that Claude Code sets for the commands that it runs.
const NESTED_VAR: &str = "CLAUDECODE";

/// What the wrapper does for one start.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// A declared agent: add its settings, its name and its declared
    /// flags.
    Agent {
        /// The agent id.
        agent_id: String,
        /// The agent's generated settings file.
        settings: PathBuf,
        /// The flags of the agent's declared `command` (see [`profile`]).
        profile: Vec<String>,
    },
    /// A pane with no agent, in a workspace where an agent has its own
    /// memory: memory to quarantine.
    Quarantine {
        /// The quarantine settings file.
        settings: PathBuf,
    },
    /// Not ranch's business: outside herdr, a workspace ranch does not
    /// manage, or a `claude` that another Claude Code runs.
    PassThrough,
}

/// The wrapper's entry point: decide, then replace this process with the
/// real `claude`. Returns only on error.
pub fn run() -> Result<()> {
    let caller: Vec<String> = std::env::args().skip(1).collect();
    let decision = decide().unwrap_or_else(|e| {
        eprintln!("ranch: identity lookup failed ({e:#}); starting {BINARY} unchanged");
        Decision::PassThrough
    });
    let mut cmd = Command::new(real_binary()?);
    cmd.arg0(BINARY).args(args(&decision, &caller));
    match &decision {
        Decision::Agent { agent_id, .. } => {
            cmd.env(AGENT_ID_VAR, agent_id);
        }
        Decision::Quarantine { .. } => {
            eprintln!(
                "ranch: this pane has no agent identity, so memory goes to quarantine. Declare an agent for it in the ranch file."
            );
            cmd.env("CLAUDE_REMOTE_CONTROL_SESSION_NAME_PREFIX", "unassigned");
        }
        Decision::PassThrough => {}
    }
    Err(cmd.exec()).with_context(|| format!("run the real {BINARY}"))
}

/// Decide from the environment and ranch state.
///
/// Identity: `RANCH_AGENT_ID`, else this pane (`HERDR_PANE_ID`) in ranch
/// state. herdr drops pane env on a cold restart, but pane ids survive, so
/// the lookup still works after a restart.
///
/// A `claude` that an agent runs from its own shell inherits both variables,
/// but it is not that agent: it must not get the agent's name or memory.
pub fn decide() -> Result<Decision> {
    if std::env::var_os("HERDR_ENV").is_none() || std::env::var_os(NESTED_VAR).is_some() {
        return Ok(Decision::PassThrough);
    }
    let state = State::load(&paths::session_name(None))?;
    let agent = |pane: &ManagedPane| -> Result<Decision> {
        let id = pane.agent_id().context("the pane has an agent")?;
        // A token that no longer resolves costs the flags, not the start.
        let command = tokens::render_all(&pane.program.command, &state.tokens(&pane.workspace_id))
            .unwrap_or_default();
        Ok(Decision::Agent {
            agent_id: id.to_owned(),
            settings: settings_path(id)?,
            profile: profile(&command),
        })
    };
    if let Ok(id) = std::env::var(AGENT_ID_VAR)
        && let Some(pane) = state
            .panes
            .values()
            .find(|p| p.agent_id() == Some(id.as_str()))
    {
        return agent(pane);
    }
    let pane_id = std::env::var("HERDR_PANE_ID").unwrap_or_default();
    if let Some(pane) = state.panes.get(&pane_id).filter(|p| p.agent_id().is_some()) {
        return agent(pane);
    }
    let workspace_id = std::env::var("HERDR_WORKSPACE_ID").unwrap_or_default();
    if state.uses_own_memory(&workspace_id) {
        return Ok(Decision::Quarantine {
            settings: quarantine_settings()?,
        });
    }
    Ok(Decision::PassThrough)
}

/// The flags of a declared `command`, without `argv[0]`: each flag with
/// the words that follow it, up to the next flag. Words before the first
/// flag (for example a prompt) are not flags and are left out.
pub fn profile(command: &[String]) -> Vec<String> {
    command
        .iter()
        .skip(1)
        .skip_while(|a| !a.starts_with('-'))
        .cloned()
        .collect()
}

/// Whether `caller` runs a subcommand (`claude auth login`) and not a
/// session. A first word with no space and no leading `-` counts as a
/// subcommand. A one-word prompt counts too, which costs it only the
/// declared flags.
fn runs_subcommand(caller: &[String]) -> bool {
    caller
        .first()
        .is_some_and(|a| !a.is_empty() && !a.starts_with('-') && !a.contains(char::is_whitespace))
}

/// The args for the real `claude`. Flags that the caller passed win.
///
/// Settings and name go first. The declared flags go after the caller's
/// args (before a `--`): a flag with an optional value, such as
/// `--remote-control [name]`, would take the caller's next word as its
/// value. A subcommand gets no declared flags: they are flags of a session.
pub fn args(decision: &Decision, caller: &[String]) -> Vec<String> {
    let has = |flags: &[&str]| {
        caller.iter().any(|a| {
            flags
                .iter()
                .any(|f| a == f || a.strip_prefix(f).is_some_and(|rest| rest.starts_with('=')))
        })
    };
    let mut out = Vec::new();
    match decision {
        Decision::Agent {
            agent_id,
            settings,
            profile,
        } => {
            if !has(&["--settings"]) {
                out.extend(["--settings".to_owned(), settings.display().to_string()]);
            }
            if !has(&["--name", "-n"]) {
                out.extend(["--name".to_owned(), agent_id.clone()]);
            }
            if !runs_subcommand(caller) {
                let end = caller
                    .iter()
                    .position(|a| a == "--")
                    .unwrap_or(caller.len());
                out.extend(caller[..end].iter().cloned());
                for group in flag_groups(profile) {
                    let flag = group[0].split('=').next().unwrap_or_default();
                    if !has(&[flag]) {
                        out.extend(group.iter().cloned());
                    }
                }
                out.extend(caller[end..].iter().cloned());
                return out;
            }
        }
        Decision::Quarantine { settings } => {
            if !has(&["--settings"]) {
                out.extend(["--settings".to_owned(), settings.display().to_string()]);
            }
        }
        Decision::PassThrough => {}
    }
    out.extend(caller.iter().cloned());
    out
}

/// Split flags into groups: each flag with the words that follow it.
fn flag_groups(flags: &[String]) -> Vec<&[String]> {
    let mut groups = Vec::new();
    let mut start = 0;
    for i in 1..=flags.len() {
        if i == flags.len() || flags[i].starts_with('-') {
            groups.push(&flags[start..i]);
            start = i;
        }
    }
    groups.retain(|g| !g.is_empty());
    groups
}

/// The real `claude`: `RANCH_REAL_CLAUDE`, else the first `claude` on PATH
/// that is not this binary.
pub fn real_binary() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("RANCH_REAL_CLAUDE") {
        return Ok(path.into());
    }
    let me = std::env::current_exe()?.canonicalize()?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(BINARY))
        .find(|c| c.is_file() && c.canonicalize().is_ok_and(|c| c != me))
        .with_context(|| format!("no real `{BINARY}` on PATH after the ranch wrapper"))
}

#[cfg(test)]
mod tests {
    use super::{Decision, args, profile};
    use std::path::PathBuf;

    /// `&str`s as owned args.
    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn agent_gets_settings_and_name() {
        let d = agent(&[]);
        assert_eq!(
            args(&d, &strings(&["hi there"])),
            strings(&[
                "--settings",
                "/s.json",
                "--name",
                "web/reviewer",
                "hi there"
            ])
        );
    }

    #[test]
    fn caller_flags_win() {
        let d = agent(&["--remote-control", "--model", "opus"]);
        let caller = strings(&["--settings=/mine.json", "-n", "mine", "--model=haiku"]);
        let mut want = caller.clone();
        want.push("--remote-control".into());
        assert_eq!(args(&d, &caller), want);
    }

    /// An agent decision with declared flags `profile`.
    fn agent(profile: &[&str]) -> Decision {
        Decision::Agent {
            agent_id: "web/reviewer".into(),
            settings: PathBuf::from("/s.json"),
            profile: strings(profile),
        }
    }

    #[test]
    fn declared_flags_follow_the_callers_args() {
        let d = agent(&["--remote-control"]);
        assert_eq!(
            args(&d, &strings(&["-r"])),
            strings(&[
                "--settings",
                "/s.json",
                "--name",
                "web/reviewer",
                "-r",
                "--remote-control"
            ])
        );
        assert_eq!(
            args(&d, &strings(&["fix the bug", "--", "x"]))[4..],
            strings(&["fix the bug", "--remote-control", "--", "x"])
        );
    }

    #[test]
    fn subcommand_gets_no_declared_flags() {
        let d = agent(&["--remote-control"]);
        assert_eq!(
            args(&d, &strings(&["auth", "login"]))[4..],
            strings(&["auth", "login"])
        );
    }

    #[test]
    fn profile_is_the_flags_of_the_command() {
        let command = strings(&["claude", "a prompt", "--remote-control", "--model", "opus"]);
        assert_eq!(
            profile(&command),
            strings(&["--remote-control", "--model", "opus"])
        );
        assert!(profile(&strings(&["claude"])).is_empty());
    }

    #[test]
    fn quarantine_gets_settings_only() {
        let d = Decision::Quarantine {
            settings: PathBuf::from("/q.json"),
        };
        assert_eq!(
            args(&d, &strings(&["hi"])),
            strings(&["--settings", "/q.json", "hi"])
        );
    }

    #[test]
    fn pass_through_changes_nothing() {
        assert_eq!(
            args(&Decision::PassThrough, &strings(&["-p", "x"])),
            strings(&["-p", "x"])
        );
    }
}
