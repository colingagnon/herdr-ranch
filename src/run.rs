//! `ranch run`: typed into a pane by a hook, it becomes the pane's
//! program.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde_json::json;

use crate::agent;
use crate::herdr::Client;
use crate::state::State;
use crate::tokens::{self, SESSION_ID};

/// The argv and env of this pane's program (`HERDR_PANE_ID`), with tokens
/// resolved. Uses `resume` when herdr holds an agent session for the pane
/// that the agent can resume.
pub fn target(client: &Client) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    let pane_id = std::env::var("HERDR_PANE_ID").context("`ranch run` runs inside a herdr pane")?;
    let state = State::load(client.session())?;
    let pane = state
        .panes
        .get(&pane_id)
        .with_context(|| format!("pane {pane_id} has no ranch program"))?;
    let info = client.call("pane.get", json!({ "pane_id": pane_id }))?;
    let info = info.get("pane").unwrap_or(&info);
    let session = info["agent_session"]["value"]
        .as_str()
        .filter(|id| agent::can_resume(pane.program.agent.as_ref(), id));
    let values = state.tokens(&pane.workspace_id);
    let argv = match (&pane.program.resume, session) {
        (Some(resume), Some(id)) => tokens::render_all(resume, &values)?
            .into_iter()
            .map(|a| a.replace(SESSION_ID, id))
            .collect(),
        _ => tokens::render_all(&pane.program.command, &values)?,
    };
    let env = tokens::render_env(&pane.program.env, &values)?;
    match &pane.program.agent {
        Some(agent) => agent::launch(agent, argv, env),
        None => Ok((argv, env)),
    }
}

/// The program to exec for `name`: a path as it is, or else the first
/// match on PATH outside the wrapper folder. The declared program runs as
/// declared; the wrappers are for what the user types in the shell. The
/// program keeps the full PATH, so `ranch` and the wrappers stay usable
/// from inside it.
fn resolve(name: &str) -> Result<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if name.contains('/') {
        return Ok(name.into());
    }
    let bin = crate::paths::state_dir()?.join("bin");
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|d| *d != bin)
        .map(|d| d.join(name))
        .find(|c| {
            std::fs::metadata(c).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
        .with_context(|| format!("`{name}` is not on PATH"))
}

/// `ranch run`: replace this process with the pane's program. Returns only
/// on error.
pub fn exec() -> Result<()> {
    use std::os::unix::process::CommandExt;
    let (argv, env) = target(&Client::new(None)?)?;
    let (program, args) = argv.split_first().context("empty command")?;
    let err = std::process::Command::new(resolve(program)?)
        .arg0(program)
        .args(args)
        .envs(env)
        .exec();
    Err(err).with_context(|| format!("run {program}"))
}
