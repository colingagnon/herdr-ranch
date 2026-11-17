//! `ranch run`: typed into a pane by a hook, it becomes the pane's
//! program.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde_json::json;

use crate::agent;
use crate::herdr::Client;
use crate::state::State;

/// The argv and env of this pane's program (`HERDR_PANE_ID`). Uses
/// `resume` when herdr holds an agent session for the pane.
pub fn target(client: &Client) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    let pane_id = std::env::var("HERDR_PANE_ID").context("`ranch run` runs inside a herdr pane")?;
    let state = State::load(client.session())?;
    let pane = state
        .panes
        .get(&pane_id)
        .with_context(|| format!("pane {pane_id} has no ranch program"))?;
    let info = client.call("pane.get", json!({ "pane_id": pane_id }))?;
    let info = info.get("pane").unwrap_or(&info);
    let session = info["agent_session"]["value"].as_str();
    let argv = match (&pane.program.resume, session) {
        (Some(resume), Some(id)) => resume
            .iter()
            .map(|a| a.replace("{session_id}", id))
            .collect(),
        _ => pane.program.command.clone(),
    };
    let env = pane.program.env.clone();
    match &pane.program.agent {
        Some(agent) => agent::launch(agent, argv, env),
        None => Ok((argv, env)),
    }
}

/// `ranch run`: replace this process with the pane's program. Returns only
/// on error.
pub fn exec() -> Result<()> {
    use std::os::unix::process::CommandExt;
    let (argv, env) = target(&Client::new(None)?)?;
    let (program, args) = argv.split_first().context("empty command")?;
    let err = std::process::Command::new(program)
        .args(args)
        .envs(env)
        .exec();
    Err(err).with_context(|| format!("run {program}"))
}
