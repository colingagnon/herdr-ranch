//! `ranch apply`: make the server match the file, by adding only.

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::config::Start;
use crate::diff::{self, Change, Diff};
use crate::herdr::{self, Client};
use crate::hooks;
use crate::plan::Plan;
use crate::state::{ManagedPane, ManagedWorkspace, State};

/// Apply `plan` to the server and return what it did (see [`diff::diff`]).
///
/// Creates what is missing, keeps what exists, and never closes or moves
/// anything. A changed program of an existing tab goes into ranch state: it
/// runs at the pane's next start, and a running process is not touched.
/// The records of closed panes are removed. Running it twice changes nothing
/// the second time.
///
/// After apply, the workspace that had focus keeps it (on an empty server:
/// the first new workspace). `eager` programs and the focused workspace's
/// programs start.
pub fn apply(client: &Client, plan: &Plan) -> Result<Diff> {
    let diff = diff::diff(client, plan)?;
    plan.agent_files.write()?;
    let session = client.session();
    let mut state = State::load(session)?;
    let focused_before = client.focused_workspace()?;
    let mut first_new = None;

    for (ws, live) in plan.workspaces.iter().zip(&diff.live) {
        // Folder, checkouts and env files first: tabs may run inside them.
        if ws.create_cwd {
            std::fs::create_dir_all(&ws.cwd)
                .with_context(|| format!("create {}", ws.cwd.display()))?;
        }
        if let Some(text) = &ws.agents_md {
            let outcome = crate::agents_md::write(&ws.cwd, text)
                .with_context(|| format!("workspace {:?}", ws.label))?;
            if let Some(note) = outcome.note() {
                eprintln!("ranch: {note}");
            }
        }
        for checkout in &ws.checkouts {
            checkout
                .ensure()
                .with_context(|| format!("workspace {:?}, repo {:?}", ws.label, checkout.repo))?;
            for note in checkout.write_env_files(&ws.tokens)? {
                eprintln!("ranch: {note}");
            }
        }
        let (ws_id, root_tab, live_tabs) = match live {
            Some(live) => (live.id.clone(), None, live.tabs.as_slice()),
            None => {
                let created = client.call(
                    "workspace.create",
                    json!({ "cwd": ws.cwd, "label": ws.label, "focus": false }),
                )?;
                let ws_id = herdr::field(&created["workspace"]["workspace_id"], "workspace_id")?;
                first_new.get_or_insert_with(|| ws_id.clone());
                // herdr makes a root tab with each workspace. ranch's tabs
                // come from `layout.apply`, so the root tab closes after them.
                let root_tab = herdr::field(&created["tab"]["tab_id"], "tab_id")?;
                (ws_id, Some(root_tab), &[][..])
            }
        };
        for update in live.iter().flat_map(|l| &l.updates) {
            match &update.program {
                Some(program) => {
                    let pane = ManagedPane {
                        workspace_id: ws_id.clone(),
                        workspace: ws.label.clone(),
                        tab: update.tab.clone(),
                        program: program.clone(),
                    };
                    state.panes.insert(update.pane_id.clone(), pane);
                }
                None => {
                    state.panes.remove(&update.pane_id);
                }
            }
        }
        for tab in ws.tabs.iter().filter(|t| !live_tabs.contains(&t.label)) {
            let out = client.call(
                "layout.apply",
                json!({ "workspace_id": ws_id, "tab_label": tab.label, "focus": false, "root": tab.root }),
            )?;
            let mut pane_ids = Vec::new();
            collect_pane_ids(&out["layout"]["root"], &mut pane_ids)?;
            ensure!(
                pane_ids.len() == tab.programs.len(),
                "herdr made {} panes for tab {:?}, the plan has {}",
                pane_ids.len(),
                tab.label,
                tab.programs.len()
            );
            for (pane_id, program) in pane_ids.into_iter().zip(&tab.programs) {
                if let Some(program) = program {
                    let pane = ManagedPane {
                        workspace_id: ws_id.clone(),
                        workspace: ws.label.clone(),
                        tab: tab.label.clone(),
                        program: program.clone(),
                    };
                    state.panes.insert(pane_id, pane);
                }
            }
        }
        if let Some(root_tab) = root_tab {
            client.call("tab.close", json!({ "tab_id": root_tab }))?;
        }
        state.workspaces.insert(
            ws_id,
            ManagedWorkspace {
                label: ws.label.clone(),
                tokens: ws.tokens.clone(),
                checkouts: ws.checkouts.clone(),
                declared: ws.declared.clone(),
            },
        );
    }
    for change in &diff.changes {
        if let Change::ForgetPane { pane, .. } = change {
            state.panes.remove(pane);
        }
    }
    for repo in &plan.repos {
        state.repos.insert(repo.name.clone(), repo.clone());
    }
    plan.ports.save()?;
    state.save(session)?;

    let focused = focused_before.or(first_new);
    if let Some(ws) = &focused {
        client.call("workspace.focus", json!({ "workspace_id": ws }))?;
    }
    // Start `eager` programs, and the focused workspace's programs, here. A
    // focus event may not come: herdr sends none when the focus does not
    // change, and the events from workspace creation fire before the state
    // above was saved. Claims keep this from starting anything twice.
    hooks::start_where(client, &mut std::io::sink(), |p| {
        p.program.start == Start::Eager || Some(&p.workspace_id) == focused.as_ref()
    })?;
    Ok(diff)
}

/// Pane ids of a herdr layout tree, depth first.
pub(crate) fn collect_pane_ids(node: &Value, out: &mut Vec<String>) -> Result<()> {
    match node["type"].as_str() {
        Some("pane") => out.push(herdr::field(&node["pane_id"], "pane_id")?),
        Some("split") => {
            collect_pane_ids(&node["first"], out)?;
            collect_pane_ids(&node["second"], out)?;
        }
        _ => anyhow::bail!("unknown layout node: {node}"),
    }
    Ok(())
}
