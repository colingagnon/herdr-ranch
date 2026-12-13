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
use crate::state::State;

/// The env var that Claude Code sets for the commands that it runs.
const NESTED_VAR: &str = "CLAUDECODE";

/// What the wrapper does for one start.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// A declared agent: add its settings and name.
    Agent {
        /// The agent id.
        agent_id: String,
        /// The agent's generated settings file.
        settings: PathBuf,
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
    let agent = |id: &str| -> Result<Decision> {
        Ok(Decision::Agent {
            agent_id: id.to_owned(),
            settings: settings_path(id)?,
        })
    };
    if let Ok(id) = std::env::var(AGENT_ID_VAR)
        && state
            .panes
            .values()
            .any(|p| p.agent_id() == Some(id.as_str()))
    {
        return agent(&id);
    }
    let pane_id = std::env::var("HERDR_PANE_ID").unwrap_or_default();
    if let Some(id) = state.panes.get(&pane_id).and_then(|p| p.agent_id()) {
        return agent(id);
    }
    let workspace_id = std::env::var("HERDR_WORKSPACE_ID").unwrap_or_default();
    if state.uses_own_memory(&workspace_id) {
        return Ok(Decision::Quarantine {
            settings: quarantine_settings()?,
        });
    }
    Ok(Decision::PassThrough)
}

/// The args for the real `claude`. Flags that the caller passed win.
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
        Decision::Agent { agent_id, settings } => {
            if !has(&["--settings"]) {
                out.extend(["--settings".to_owned(), settings.display().to_string()]);
            }
            if !has(&["--name", "-n"]) {
                out.extend(["--name".to_owned(), agent_id.clone()]);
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
    use super::{Decision, args};
    use std::path::PathBuf;

    /// `&str`s as owned args.
    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn agent_gets_settings_and_name() {
        let d = Decision::Agent {
            agent_id: "web/reviewer".into(),
            settings: PathBuf::from("/s.json"),
        };
        assert_eq!(
            args(&d, &strings(&["hi"])),
            strings(&["--settings", "/s.json", "--name", "web/reviewer", "hi"])
        );
    }

    #[test]
    fn caller_flags_win() {
        let d = Decision::Agent {
            agent_id: "web/reviewer".into(),
            settings: PathBuf::from("/s.json"),
        };
        let caller = strings(&["--settings=/mine.json", "-n", "mine"]);
        assert_eq!(args(&d, &caller), caller);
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
