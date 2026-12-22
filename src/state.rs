//! ranch state: which live pane runs which program.
//!
//! One file per herdr session, keyed by pane id. Pane ids survive a cold
//! server restart but are unique only within one session. Pane env does
//! not survive a restart, which is why the program and its env live here.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::Repo;
use crate::paths;
use crate::plan::{Program, WorkspaceDecl};
use crate::repo::Checkout;
use crate::tokens::Tokens;

/// The state of one herdr session.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// Managed panes, by herdr pane id.
    pub panes: BTreeMap<String, ManagedPane>,
    /// Managed workspaces, by herdr workspace id.
    #[serde(default)]
    pub workspaces: BTreeMap<String, ManagedWorkspace>,
    /// The repos as the file declares them, by name.
    #[serde(default)]
    pub repos: BTreeMap<String, Repo>,
}

/// A workspace that ranch applied: what its programs and files need.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ManagedWorkspace {
    /// Workspace label.
    pub label: String,
    /// The workspace's token values, for `ranch run`.
    #[serde(default)]
    pub tokens: Tokens,
    /// The workspace's checkouts.
    #[serde(default)]
    pub checkouts: Vec<Checkout>,
    /// Workspace-level keys as declared, for `export`.
    #[serde(default)]
    pub declared: WorkspaceDecl,
}

/// A pane that ranch created and that has a program.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedPane {
    /// herdr workspace id.
    pub workspace_id: String,
    /// Workspace label.
    pub workspace: String,
    /// Tab label.
    pub tab: String,
    /// The pane's program, as declared.
    #[serde(flatten)]
    pub program: Program,
}

impl ManagedPane {
    /// The agent id, when the pane declares an agent.
    pub fn agent_id(&self) -> Option<&str> {
        self.program.agent.as_ref().map(|a| a.id.as_str())
    }
}

impl State {
    /// The state file of a session.
    pub fn path(session: &str) -> Result<PathBuf> {
        Ok(paths::session_dir(session)?.join("state.json"))
    }

    /// Load the state of a herdr session. A missing file is an empty state.
    pub fn load(session: &str) -> Result<Self> {
        let path = Self::path(session)?;
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
        }
    }

    /// Save atomically: write a temp file, then rename it.
    pub fn save(&self, session: &str) -> Result<()> {
        let path = Self::path(session)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &path).with_context(|| format!("save {}", path.display()))?;
        Ok(())
    }

    /// Whether ranch manages this workspace (or any pane in it).
    pub fn manages_workspace(&self, workspace_id: &str) -> bool {
        self.workspaces.contains_key(workspace_id)
            || self.panes.values().any(|p| p.workspace_id == workspace_id)
    }

    /// Whether an agent in this workspace has `memory = "own"`. Only then
    /// does a start with no identity risk the shared per-folder memory.
    pub fn uses_own_memory(&self, workspace_id: &str) -> bool {
        self.panes.values().any(|p| {
            p.workspace_id == workspace_id
                && p.program
                    .agent
                    .as_ref()
                    .is_some_and(|a| a.memory == crate::config::Memory::Own)
        })
    }

    /// The token values of a workspace (empty when unknown).
    pub fn tokens(&self, workspace_id: &str) -> Tokens {
        self.workspaces
            .get(workspace_id)
            .map(|w| w.tokens.clone())
            .unwrap_or_default()
    }
}

/// The sessions that have ranch state, by folder name.
pub fn sessions() -> Result<Vec<String>> {
    let dir = paths::state_dir()?.join("sessions");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("state.json").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    Ok(names)
}
