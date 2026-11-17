//! Compare a plan with the live server. `ranch plan` shows the result;
//! `ranch apply` executes it.
//!
//! Matching is by label: the workspace label, then the tab label in that
//! workspace. ranch only adds; anything on the server that is not in the
//! file is reported as extra and left as it is.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::json;

use crate::herdr::Client;
use crate::plan::Plan;

/// One difference between the file and the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Change {
    /// A workspace in the file that is not on the server.
    CreateWorkspace {
        /// Workspace label.
        workspace: String,
    },
    /// A tab in the file that is not on the server.
    CreateTab {
        /// Workspace label.
        workspace: String,
        /// Tab label.
        tab: String,
    },
    /// A tab that exists on both sides.
    KeepTab {
        /// Workspace label.
        workspace: String,
        /// Tab label.
        tab: String,
    },
    /// A workspace on the server that is not in the file.
    ExtraWorkspace {
        /// Workspace label.
        workspace: String,
    },
    /// A tab on the server that is not in the file.
    ExtraTab {
        /// Workspace label.
        workspace: String,
        /// Tab label.
        tab: String,
    },
    /// A checkout that `apply` clones.
    CloneRepo {
        /// Workspace label.
        workspace: String,
        /// Repo name.
        repo: String,
        /// Checkout path.
        path: String,
    },
    /// A checkout that exists. ranch never changes it.
    KeepRepo {
        /// Workspace label.
        workspace: String,
        /// Repo name.
        repo: String,
        /// Checkout path.
        path: String,
    },
    /// A port that this apply assigns for the first time.
    AllocatePort {
        /// `<workspace id>/<name>`
        key: String,
        /// The port.
        port: u16,
    },
}

impl Change {
    /// Whether `apply` changes the server for this item.
    pub fn is_pending(&self) -> bool {
        matches!(
            self,
            Change::CreateWorkspace { .. }
                | Change::CreateTab { .. }
                | Change::CloneRepo { .. }
                | Change::AllocatePort { .. }
        )
    }

    /// One report line. `done`: past tense, for `apply`.
    pub fn line(&self, done: bool) -> String {
        let (create, keep, clone, allocate) = if done {
            ("created", "kept   ", "cloned ", "allocated")
        } else {
            ("create ", "keep   ", "clone  ", "allocate")
        };
        match self {
            Change::CreateWorkspace { workspace } => format!("{create} workspace {workspace:?}"),
            Change::CreateTab { workspace, tab } => format!("{create} tab {workspace:?} / {tab:?}"),
            Change::KeepTab { workspace, tab } => format!("{keep} tab {workspace:?} / {tab:?}"),
            Change::ExtraWorkspace { workspace } => {
                format!("extra   workspace {workspace:?} (not in the file; left as is)")
            }
            Change::ExtraTab { workspace, tab } => {
                format!("extra   tab {workspace:?} / {tab:?} (not in the file; left as is)")
            }
            Change::CloneRepo {
                workspace,
                repo,
                path,
            } => format!("{clone} repo {workspace:?} / {repo:?} into {path}"),
            Change::KeepRepo {
                workspace,
                repo,
                path,
            } => format!("{keep} repo {workspace:?} / {repo:?} at {path}"),
            Change::AllocatePort { key, port } => format!("{allocate} port {key} = {port}"),
        }
    }
}

/// A live workspace that matches a planned one.
#[derive(Debug, Clone)]
pub struct LiveWorkspace {
    /// herdr workspace id.
    pub id: String,
    /// Its tab labels.
    pub tabs: Vec<String>,
}

/// The differences, plus what `apply` needs to act on them.
#[derive(Debug, Default)]
pub struct Diff {
    /// The differences, in report order.
    pub changes: Vec<Change>,
    /// Matching live workspace, per planned workspace (same order as the
    /// plan). `None`: the workspace must be created.
    pub live: Vec<Option<LiveWorkspace>>,
}

impl Diff {
    /// Whether `apply` would change the server.
    pub fn is_pending(&self) -> bool {
        self.changes.iter().any(Change::is_pending)
    }

    /// The report as JSON: `{ "session", "pending", "changes": [...] }`.
    pub fn to_json(&self, session: &str) -> serde_json::Value {
        json!({ "session": session, "pending": self.is_pending(), "changes": self.changes })
    }
}

impl Diff {
    /// Print the report: JSON, or one line per change. `done`: past tense,
    /// for `apply`.
    pub fn print(&self, session: &str, json: bool, done: bool) -> Result<()> {
        if json {
            println!("{}", serde_json::to_string_pretty(&self.to_json(session))?);
            return Ok(());
        }
        for change in &self.changes {
            println!("{}", change.line(done));
        }
        if !done && !self.is_pending() {
            println!("nothing to do");
        }
        Ok(())
    }
}

/// Compare `plan` with the live server. Reads only.
pub fn diff(client: &Client, plan: &Plan) -> Result<Diff> {
    let live = live_workspaces(client)?;
    let wanted: BTreeSet<&str> = plan.workspaces.iter().map(|w| w.label.as_str()).collect();
    let mut diff = Diff::default();
    for (label, _) in &live {
        if !wanted.contains(label.as_str()) {
            diff.changes.push(Change::ExtraWorkspace {
                workspace: label.clone(),
            });
        }
    }
    for ws in &plan.workspaces {
        let matched = match live.iter().find(|(label, _)| *label == ws.label) {
            Some((_, id)) => Some(LiveWorkspace {
                id: id.clone(),
                tabs: tab_labels(client, id)?,
            }),
            None => {
                diff.changes.push(Change::CreateWorkspace {
                    workspace: ws.label.clone(),
                });
                None
            }
        };
        for checkout in &ws.checkouts {
            let (workspace, repo, path) = (
                ws.label.clone(),
                checkout.repo.clone(),
                checkout.path.display().to_string(),
            );
            diff.changes.push(if checkout.exists() {
                Change::KeepRepo {
                    workspace,
                    repo,
                    path,
                }
            } else {
                Change::CloneRepo {
                    workspace,
                    repo,
                    path,
                }
            });
        }
        let live_tabs = matched
            .as_ref()
            .map(|m| m.tabs.as_slice())
            .unwrap_or_default();
        let wanted_tabs: BTreeSet<&str> = ws.tabs.iter().map(|t| t.label.as_str()).collect();
        for tab in live_tabs {
            if !wanted_tabs.contains(tab.as_str()) {
                diff.changes.push(Change::ExtraTab {
                    workspace: ws.label.clone(),
                    tab: tab.clone(),
                });
            }
        }
        for tab in &ws.tabs {
            let (workspace, tab) = (ws.label.clone(), tab.label.clone());
            diff.changes.push(if live_tabs.contains(&tab) {
                Change::KeepTab { workspace, tab }
            } else {
                Change::CreateTab { workspace, tab }
            });
        }
        diff.live.push(matched);
    }
    for (key, port) in &plan.new_ports {
        diff.changes.push(Change::AllocatePort {
            key: key.clone(),
            port: *port,
        });
    }
    Ok(diff)
}

/// `(label, workspace_id)` of every live workspace, in sidebar order.
pub fn live_workspaces(client: &Client) -> Result<Vec<(String, String)>> {
    let list = client.call("workspace.list", json!({}))?;
    let list = list["workspaces"]
        .as_array()
        .context("workspace.list: no list")?;
    Ok(list
        .iter()
        .filter_map(|w| {
            Some((
                w["label"].as_str()?.to_owned(),
                w["workspace_id"].as_str()?.to_owned(),
            ))
        })
        .collect())
}

/// The tab labels of a live workspace.
fn tab_labels(client: &Client, workspace_id: &str) -> Result<Vec<String>> {
    let tabs = client.call("tab.list", json!({ "workspace_id": workspace_id }))?;
    Ok(tabs["tabs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["label"].as_str().map(str::to_owned))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{Change, Diff};

    #[test]
    fn lines_for_plan_and_apply() {
        let c = Change::CreateTab {
            workspace: "web".into(),
            tab: "dev".into(),
        };
        assert_eq!(c.line(false), r#"create  tab "web" / "dev""#);
        assert_eq!(c.line(true), r#"created tab "web" / "dev""#);
        let k = Change::KeepTab {
            workspace: "web".into(),
            tab: "dev".into(),
        };
        assert_eq!(k.line(true), r#"kept    tab "web" / "dev""#);
    }

    #[test]
    fn only_creates_are_pending() {
        let mut d = Diff::default();
        d.changes.push(Change::KeepTab {
            workspace: "a".into(),
            tab: "b".into(),
        });
        d.changes.push(Change::ExtraWorkspace {
            workspace: "x".into(),
        });
        assert!(!d.is_pending());
        d.changes.push(Change::CreateWorkspace {
            workspace: "c".into(),
        });
        assert!(d.is_pending());
        let json = d.to_json("s");
        assert_eq!(json["changes"][0]["action"], "keep_tab");
        assert_eq!(json["pending"], true);
    }
}
