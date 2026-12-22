//! Compare a plan with the live server. `ranch plan` shows the result;
//! `ranch apply` executes it.
//!
//! Matching is by label: the workspace label, then the tab label in that
//! workspace. ranch only adds; anything on the server that is not in the
//! file is reported as extra and left as it is.
//!
//! The programs of a tab that exists are compared with ranch state. A
//! changed program is an update of the state only: the pane and its running
//! process stay as they are, and the new program runs at its next start.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::json;

use crate::apply::collect_pane_ids;
use crate::herdr::{self, Client};
use crate::plan::{Plan, Program};
use crate::state::State;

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
    /// A tab that exists on both sides, with a changed program. `apply`
    /// records the new program; it runs at the pane's next start.
    UpdateTab {
        /// Workspace label.
        workspace: String,
        /// Tab label.
        tab: String,
        /// The panes whose program changes.
        panes: Vec<String>,
    },
    /// A tab that exists on both sides, with programs that `apply` cannot
    /// match to its panes. It stays as it is.
    UnmatchedTab {
        /// Workspace label.
        workspace: String,
        /// Tab label.
        tab: String,
        /// Why.
        reason: String,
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
    /// A pane in ranch state that is not on the server any more. `apply`
    /// removes its record.
    ForgetPane {
        /// Workspace label, from state.
        workspace: String,
        /// Tab label, from state.
        tab: String,
        /// herdr pane id.
        pane: String,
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
    /// Whether `apply` changes the server or ranch state for this item.
    pub fn is_pending(&self) -> bool {
        matches!(
            self,
            Change::CreateWorkspace { .. }
                | Change::CreateTab { .. }
                | Change::UpdateTab { .. }
                | Change::ForgetPane { .. }
                | Change::CloneRepo { .. }
                | Change::AllocatePort { .. }
        )
    }

    /// One report line. `done`: past tense, for `apply`.
    pub fn line(&self, done: bool) -> String {
        let (create, keep, update, forget, clone, allocate) = if done {
            (
                "created",
                "kept   ",
                "updated",
                "forgot ",
                "cloned ",
                "allocated",
            )
        } else {
            (
                "create ", "keep   ", "update ", "forget ", "clone  ", "allocate",
            )
        };
        match self {
            Change::CreateWorkspace { workspace } => format!("{create} workspace {workspace:?}"),
            Change::CreateTab { workspace, tab } => format!("{create} tab {workspace:?} / {tab:?}"),
            Change::KeepTab { workspace, tab } => format!("{keep} tab {workspace:?} / {tab:?}"),
            Change::UpdateTab {
                workspace,
                tab,
                panes,
            } => format!(
                "{update} tab {workspace:?} / {tab:?} (new program at the next start of {})",
                panes.join(", ")
            ),
            Change::UnmatchedTab {
                workspace,
                tab,
                reason,
            } => format!("differs tab {workspace:?} / {tab:?} ({reason}; left as is)"),
            Change::ExtraWorkspace { workspace } => {
                format!("extra   workspace {workspace:?} (not in the file; left as is)")
            }
            Change::ExtraTab { workspace, tab } => {
                format!("extra   tab {workspace:?} / {tab:?} (not in the file; left as is)")
            }
            Change::ForgetPane {
                workspace,
                tab,
                pane,
            } => format!("{forget} pane {pane} of {workspace:?} / {tab:?} (closed in herdr)"),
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
    /// The programs that change in its kept tabs.
    pub updates: Vec<ProgramUpdate>,
}

/// A pane of a kept tab whose program in ranch state must change.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgramUpdate {
    /// Tab label.
    pub tab: String,
    /// herdr pane id.
    pub pane_id: String,
    /// The new program. `None`: the file declares no program for the pane.
    pub program: Option<Program>,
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
    let state = State::load(client.session())?;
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
        let mut tab_ids = Vec::new();
        let mut matched = match live.iter().find(|(label, _)| *label == ws.label) {
            Some((_, id)) => {
                tab_ids = live_tabs(client, id)?;
                Some(LiveWorkspace {
                    id: id.clone(),
                    tabs: tab_ids.iter().map(|(label, _)| label.clone()).collect(),
                    updates: Vec::new(),
                })
            }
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
        let mut updates = Vec::new();
        for planned in &ws.tabs {
            let (workspace, tab) = (ws.label.clone(), planned.label.clone());
            if !live_tabs.contains(&tab) {
                diff.changes.push(Change::CreateTab { workspace, tab });
                continue;
            }
            let ids = tab_ids.iter().filter(|(label, _)| *label == tab);
            let panes = managed_tab(client, &state, ids.map(|(_, id)| id.as_str()))?;
            diff.changes
                .push(match match_programs(&panes, &planned.programs) {
                    Ok(changed) if changed.is_empty() => Change::KeepTab { workspace, tab },
                    Ok(changed) => {
                        let panes = changed.keys().cloned().collect();
                        updates.extend(changed.into_iter().map(|(pane_id, program)| {
                            ProgramUpdate {
                                tab: tab.clone(),
                                pane_id,
                                program,
                            }
                        }));
                        Change::UpdateTab {
                            workspace,
                            tab,
                            panes,
                        }
                    }
                    Err(reason) => Change::UnmatchedTab {
                        workspace,
                        tab,
                        reason,
                    },
                });
        }
        if let Some(matched) = &mut matched {
            matched.updates = updates;
        }
        diff.live.push(matched);
    }
    let panes = live_panes(client)?;
    for (id, pane) in state.panes.iter().filter(|(id, _)| !panes.contains(*id)) {
        diff.changes.push(Change::ForgetPane {
            workspace: pane.workspace.clone(),
            tab: pane.tab.clone(),
            pane: id.clone(),
        });
    }
    for (key, port) in &plan.new_ports {
        diff.changes.push(Change::AllocatePort {
            key: key.clone(),
            port: *port,
        });
    }
    Ok(diff)
}

/// The ids of every live pane.
fn live_panes(client: &Client) -> Result<BTreeSet<String>> {
    let list = client.call("pane.list", json!({}))?;
    list["panes"]
        .as_array()
        .context("pane.list: no list")?
        .iter()
        .map(|p| herdr::field(&p["pane_id"], "pane_id"))
        .collect()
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

/// `(label, tab id)` of every tab of a live workspace.
fn live_tabs(client: &Client, workspace_id: &str) -> Result<Vec<(String, String)>> {
    let tabs = client.call("tab.list", json!({ "workspace_id": workspace_id }))?;
    tabs["tabs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["label"].as_str().map(|label| (label, &t["tab_id"])))
        .map(|(label, id)| Ok((label.to_owned(), herdr::field(id, "tab_id")?)))
        .collect()
}

/// A live pane, and its program in ranch state.
type LivePane = (String, Option<Program>);

/// The panes of a live tab, in layout order. `tab_ids`: the tabs with the
/// planned label. Labels are not unique in herdr, so a tab that ranch
/// manages wins over one made by hand.
fn managed_tab<'a>(
    client: &Client,
    state: &State,
    tab_ids: impl Iterator<Item = &'a str>,
) -> Result<Vec<LivePane>> {
    let mut first = None;
    for tab_id in tab_ids {
        let out = client.call("layout.export", json!({ "tab_id": tab_id }))?;
        let mut ids = Vec::new();
        collect_pane_ids(&out["layout"]["root"], &mut ids)?;
        let panes: Vec<LivePane> = ids
            .into_iter()
            .map(|id| {
                let program = state.panes.get(&id).map(|p| p.program.clone());
                (id, program)
            })
            .collect();
        if panes.iter().any(|(_, program)| program.is_some()) {
            return Ok(panes);
        }
        first.get_or_insert(panes);
    }
    Ok(first.unwrap_or_default())
}

/// Match the planned programs of a kept tab to its live panes, and return
/// the panes whose program changes. An error is the reason why the tab
/// must stay as it is.
///
/// The user may have moved, closed or added panes, so position is the last
/// resort. An agent keeps its pane wherever the pane is now: a match by
/// position would give one agent the conversation of another. An unchanged
/// program also keeps its pane. The rest match by position, and only when
/// the tab still has the planned number of panes.
fn match_programs(
    live: &[LivePane],
    planned: &[Option<Program>],
) -> Result<BTreeMap<String, Option<Program>>, String> {
    let agent =
        |p: &Option<Program>| -> Option<String> { Some(p.as_ref()?.agent.as_ref()?.id.clone()) };
    let mut changed = BTreeMap::new();
    let mut live: Vec<&LivePane> = live.iter().collect();
    let mut planned: Vec<&Option<Program>> = planned.iter().collect();
    if planned.iter().all(|p| p.is_none()) && live.iter().all(|(_, p)| p.is_none()) {
        return Ok(changed);
    }
    if live.iter().all(|(_, p)| p.is_none()) {
        return Err("ranch does not manage its panes".to_owned());
    }
    let same_count = live.len() == planned.len();
    planned.retain(|want| {
        let Some(id) = agent(want) else { return true };
        let Some(i) = live
            .iter()
            .position(|(_, p)| agent(p).as_ref() == Some(&id))
        else {
            return true;
        };
        let (pane_id, have) = live.remove(i);
        if have != *want {
            changed.insert(pane_id.clone(), (*want).clone());
        }
        false
    });
    planned.retain(|want| {
        let same = |(_, have): &&LivePane| want.is_some() && have == *want;
        match live.iter().position(same) {
            Some(i) => {
                live.remove(i);
                false
            }
            None => true,
        }
    });
    if planned.iter().all(|p| p.is_none()) && live.iter().all(|(_, p)| p.is_none()) {
        return Ok(changed); // only plain shells are left
    }
    if !same_count {
        return Err("its panes do not match the file".to_owned());
    }
    for ((pane_id, have), want) in live.into_iter().zip(planned) {
        if have != want {
            changed.insert(pane_id.clone(), want.clone());
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::{Change, Diff, LivePane, match_programs};
    use crate::agent::AgentRef;
    use crate::config::{Memory, Start};
    use crate::plan::Program;

    /// A program with one argument, and an agent when `agent` is not empty.
    fn program(command: &str, agent: &str) -> Option<Program> {
        Some(Program {
            command: vec![command.into()],
            resume: None,
            env: Default::default(),
            start: Start::Focus,
            agent: (!agent.is_empty()).then(|| AgentRef {
                id: agent.into(),
                kind: None,
                memory: Memory::Default,
            }),
            preflight: Vec::new(),
        })
    }

    /// Live panes `p0`, `p1`, … with these programs in state.
    fn live(programs: Vec<Option<Program>>) -> Vec<LivePane> {
        programs
            .into_iter()
            .enumerate()
            .map(|(i, p)| (format!("p{i}"), p))
            .collect()
    }

    #[test]
    fn a_changed_program_updates_its_pane() {
        let panes = live(vec![program("old", "w/a"), None]);
        let got = match_programs(&panes, &[program("new", "w/a"), None]).unwrap();
        assert_eq!(got, [("p0".to_owned(), program("new", "w/a"))].into());
        assert!(
            match_programs(&panes, &[program("old", "w/a"), None])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn agents_keep_their_panes_when_the_user_swaps_them() {
        let panes = live(vec![program("x", "w/b"), program("x", "w/a")]);
        let same = [program("x", "w/a"), program("x", "w/b")];
        assert!(match_programs(&panes, &same).unwrap().is_empty());
        let got = match_programs(&panes, &[program("y", "w/a"), program("x", "w/b")]).unwrap();
        assert_eq!(got, [("p1".to_owned(), program("y", "w/a"))].into());
    }

    #[test]
    fn a_removed_and_an_added_program_match_by_position() {
        let panes = live(vec![program("a", ""), None, program("c", "")]);
        let got = match_programs(&panes, &[program("a", ""), program("b", ""), None]).unwrap();
        let want = [("p1".to_owned(), program("b", "")), ("p2".to_owned(), None)];
        assert_eq!(got, want.into());
    }

    #[test]
    fn a_different_pane_count_updates_agents_only() {
        // The user added a shell pane: the agent still matches by id.
        let panes = live(vec![None, program("old", "w/a")]);
        let got = match_programs(&panes, &[program("new", "w/a")]).unwrap();
        assert_eq!(got, [("p1".to_owned(), program("new", "w/a"))].into());
        // A program with no agent has no safe match.
        let panes = live(vec![None, program("old", "")]);
        assert!(match_programs(&panes, &[program("new", "")]).is_err());
    }

    #[test]
    fn a_tab_made_by_hand_is_not_adopted() {
        let err = match_programs(&live(vec![None]), &[program("x", "")]).unwrap_err();
        assert!(err.contains("does not manage"), "{err}");
        assert!(
            match_programs(&live(vec![None]), &[None])
                .unwrap()
                .is_empty()
        );
    }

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
