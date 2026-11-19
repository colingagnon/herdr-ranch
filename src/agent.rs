//! Agents: identity, and adapters per agent kind.
//!
//! This module is agent-neutral. Each kind's specifics live in a submodule
//! ([`claude`]). An adapter acts at two points:
//! - plan time ([`prepare`]): collect the files the agent needs, which
//!   `apply` writes;
//! - start time ([`launch`]): add the agent's flags and env when `ranch run`
//!   starts it.
//!
//! The state stores only what the ranch file declares ([`AgentRef`]), so
//! `export` can write it back unchanged.

pub mod claude;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{AgentKind, Memory};

/// The env var that carries the agent id into the agent's process.
pub const AGENT_ID_VAR: &str = "RANCH_AGENT_ID";

/// A declared agent, as stored with its pane's program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRef {
    /// `<workspace id>/<agent>`
    pub id: String,
    /// The adapter to use. `None`: identity only, no adapter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<AgentKind>,
    /// Whether the agent gets its own memory.
    pub memory: Memory,
}

impl AgentRef {
    /// The agent slug: the part of the id after the workspace id.
    pub fn slug(&self) -> &str {
        self.id
            .rsplit_once('/')
            .map_or(self.id.as_str(), |(_, slug)| slug)
    }
}

/// Files and folders that the adapters need. `apply` writes them.
#[derive(Debug, Default)]
pub struct AgentFiles {
    /// Generated JSON files, by path. A path added twice is written once.
    pub files: BTreeMap<PathBuf, Value>,
    /// Folders to create when missing. Never deleted, never emptied.
    pub dirs: BTreeSet<PathBuf>,
}

impl AgentFiles {
    /// Write every file and create every folder. Existing folder contents
    /// (for example agent memory) are never touched.
    pub fn write(&self) -> Result<()> {
        for (path, content) in &self.files {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(path, serde_json::to_vec_pretty(content)?)?;
        }
        for dir in &self.dirs {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// Plan time: collect the files that `agent` needs into `files`.
pub fn prepare(agent: &AgentRef, home: Option<&Path>, files: &mut AgentFiles) -> Result<()> {
    match agent.kind {
        None => Ok(()),
        Some(AgentKind::Claude) => claude::prepare(agent, home, files),
    }
}

/// Start time: the final argv and env of an agent's program.
///
/// Every agent gets [`AGENT_ID_VAR`]; the kind's adapter may add flags.
pub fn launch(
    agent: &AgentRef,
    argv: Vec<String>,
    mut env: BTreeMap<String, String>,
) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    env.insert(AGENT_ID_VAR.to_owned(), agent.id.clone());
    let argv = match agent.kind {
        None => argv,
        Some(AgentKind::Claude) => claude::launch_argv(agent, argv)?,
    };
    Ok((argv, env))
}

/// Whether the agent can resume session `id`. An agent kind without an
/// adapter, or without a way to tell, always can.
pub fn can_resume(agent: Option<&AgentRef>, id: &str) -> bool {
    match agent.and_then(|a| a.kind) {
        Some(AgentKind::Claude) => claude::session_saved(id),
        None => true,
    }
}

/// Where the agent's memory is, in a few words, for the agents file.
pub fn memory_note(agent: &AgentRef) -> String {
    match agent.kind {
        Some(AgentKind::Claude) => claude::memory_note(agent),
        None => "not managed (no `kind`)".to_owned(),
    }
}

/// The binary names that have a wrapper.
const WRAPPED: [&str; 1] = [claude::BINARY];

/// Make `bin` hold one link per wrapped binary name, each to the ranch
/// binary `ranch`. Links that point elsewhere are replaced.
pub fn link_wrappers(bin: &Path, ranch: &Path) -> Result<()> {
    std::fs::create_dir_all(bin)?;
    for name in WRAPPED {
        let link = bin.join(name);
        if std::fs::read_link(&link).ok().as_deref() != Some(ranch) {
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(ranch, &link)
                .with_context(|| format!("link {}", link.display()))?;
        }
    }
    Ok(())
}

/// A wrapper entry point: runs in place of an agent's own binary.
pub type Wrapper = fn() -> Result<()>;

/// If this process runs under the name of an agent binary (a link such as
/// `claude` -> `ranch`), the wrapper for that agent.
pub fn wrapper_for_this_process() -> Option<Wrapper> {
    let argv0 = std::env::args_os().next()?;
    let name = Path::new(&argv0).file_name()?;
    (name == claude::BINARY).then_some(claude::wrapper::run as Wrapper)
}

#[cfg(test)]
mod tests {
    use super::{AgentRef, launch};
    use crate::config::Memory;
    use std::collections::BTreeMap;

    #[test]
    fn slug_is_the_part_after_the_workspace() {
        let a = AgentRef {
            id: "web/reviewer".into(),
            kind: None,
            memory: Memory::Own,
        };
        assert_eq!(a.slug(), "reviewer");
    }

    #[test]
    fn agent_without_kind_gets_only_the_env() {
        let a = AgentRef {
            id: "web/helper".into(),
            kind: None,
            memory: Memory::Own,
        };
        let (argv, env) = launch(&a, vec!["sh".into()], BTreeMap::new()).unwrap();
        assert_eq!(argv, ["sh"]);
        assert_eq!(env["RANCH_AGENT_ID"], "web/helper");
    }
}
