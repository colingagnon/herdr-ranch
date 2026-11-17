//! Check a config and resolve it into herdr requests.
//!
//! The whole file is checked before the first change to herdr, so a bad
//! file changes nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent::{self, AgentFiles, AgentRef};
use crate::config::{self, AgentKind, Config, Direction, Memory, Node, Start};
use crate::paths;

/// A checked config, ready to apply.
#[derive(Debug)]
pub struct Plan {
    /// The checked workspaces, in file order.
    pub workspaces: Vec<PlannedWorkspace>,
    /// Files the agent adapters need. `apply` writes them.
    pub agent_files: AgentFiles,
}

/// A checked workspace.
#[derive(Debug)]
pub struct PlannedWorkspace {
    /// Sidebar label.
    pub label: String,
    /// Absolute, existing folder.
    pub cwd: PathBuf,
    /// The tabs, in file order.
    pub tabs: Vec<PlannedTab>,
}

/// A checked tab.
#[derive(Debug)]
pub struct PlannedTab {
    /// Tab label.
    pub label: String,
    /// The `root` of a herdr `layout.apply` request.
    pub root: Value,
    /// One entry per pane, in layout order (depth first).
    pub programs: Vec<Option<Program>>,
}

/// A pane's program, as the ranch file declares it. ranch records it in
/// its state and starts it later; agent flags are added at start time
/// ([`agent::launch`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    /// argv, as declared.
    pub command: Vec<String>,
    /// argv used when herdr holds an agent session, as declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Vec<String>>,
    /// Env of the program (inherited from splits and the tab).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// When the program starts.
    pub start: Start,
    /// The declared agent, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentRef>,
}

/// An agent declared on a pane, before its id is known.
#[derive(Debug)]
struct AgentDecl {
    /// Agent slug, unique in the workspace.
    slug: String,
    /// The adapter, if any.
    kind: Option<AgentKind>,
    /// Memory setting (default: own).
    memory: Memory,
}

/// A pane's program and agent, as collected from the tree.
type Leaf = Option<(Program, Option<AgentDecl>)>;

/// Find, parse and check the ranch file (see [`config::find`]).
///
/// Names the file on stderr, so that stdout stays clean for output that
/// other programs read.
pub fn load(flag: Option<&Path>) -> Result<Plan> {
    let (path, source) = config::find(flag, &std::env::current_dir()?, &paths::config_dir()?)?;
    eprintln!("ranch: config {} ({source})", path.display());
    let (config, base) = Config::load(&path)?;
    plan(&config, &base)
}

/// Check `config` and resolve it. `base` is the ranch file's folder.
pub fn plan(config: &Config, base: &Path) -> Result<Plan> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut labels = BTreeSet::new();
    let mut agent_ids = BTreeSet::new();
    let mut agent_files = AgentFiles::default();
    let mut workspaces = Vec::new();

    for ws in &config.workspaces {
        let ctx = format!("workspace {:?}", ws.label);
        ensure!(
            !ws.label.trim().is_empty(),
            "a workspace has an empty label"
        );
        ensure!(
            labels.insert(ws.label.as_str()),
            "{ctx}: label is used twice"
        );
        ensure!(!ws.tabs.is_empty(), "{ctx}: needs at least one tab");
        let ws_id = ws.id.as_deref().unwrap_or(&ws.label);
        let cwd = resolve(base, &ws.cwd, home.as_deref(), &ctx)?;

        let mut tab_labels = BTreeSet::new();
        let mut tabs = Vec::new();
        for tab in &ws.tabs {
            let ctx = format!("{ctx}, tab {:?}", tab.label);
            ensure!(
                tab_labels.insert(tab.label.as_str()),
                "{ctx}: label is used twice in this workspace"
            );
            let mut leaves = Vec::new();
            let root = node(&tab.root(), &cwd, home.as_deref(), &ctx, &mut leaves)?;
            let mut programs = Vec::with_capacity(leaves.len());
            for leaf in leaves {
                programs.push(match leaf {
                    None => None,
                    Some((program, None)) => Some(program),
                    Some((mut program, Some(decl))) => {
                        ensure!(
                            is_slug(ws_id),
                            "{ctx}: workspace id {ws_id:?} is not a slug ([a-z][a-z0-9-]*); set `id` on the workspace"
                        );
                        let agent_id = format!("{ws_id}/{}", decl.slug);
                        ensure!(agent_ids.insert(agent_id.clone()), "{ctx}: agent {agent_id:?} is declared twice");
                        let agent = AgentRef {
                            id: agent_id,
                            kind: decl.kind,
                            memory: decl.memory,
                        };
                        agent::prepare(&agent, home.as_deref(), &mut agent_files)?;
                        program.agent = Some(agent);
                        Some(program)
                    }
                });
            }
            tabs.push(PlannedTab {
                label: tab.label.clone(),
                root,
                programs,
            });
        }
        workspaces.push(PlannedWorkspace {
            label: ws.label.clone(),
            cwd,
            tabs,
        });
    }
    Ok(Plan {
        workspaces,
        agent_files,
    })
}

/// A slug: `[a-z][a-z0-9-]*`, at most 32 characters.
pub fn is_slug(s: &str) -> bool {
    let mut bytes = s.bytes();
    s.len() <= 32
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Resolve `path` against `parent` (or HOME for `~`). It must be a folder.
fn resolve(parent: &Path, path: &str, home: Option<&Path>, ctx: &str) -> Result<PathBuf> {
    let joined = if path == "~" || path.starts_with("~/") {
        let home = home.with_context(|| format!("{ctx}: `~` used but HOME is not set"))?;
        home.join(path.trim_start_matches('~').trim_start_matches('/'))
    } else {
        parent.join(path)
    };
    let resolved = joined
        .canonicalize()
        .with_context(|| format!("{ctx}: cwd {:?} does not exist", joined.display()))?;
    ensure!(
        resolved.is_dir(),
        "{ctx}: cwd {} is not a folder",
        resolved.display()
    );
    Ok(resolved)
}

/// Turn a config node into a herdr `LayoutNode`, and collect each pane's
/// program in layout order. herdr splits are binary, so a split of n panes
/// becomes a chain: `(a, (b, c))`.
fn node(
    n: &Node,
    parent_cwd: &Path,
    home: Option<&Path>,
    ctx: &str,
    leaves: &mut Vec<Leaf>,
) -> Result<Value> {
    let cwd = match &n.cwd {
        Some(c) => resolve(parent_cwd, c, home, ctx)?,
        None => parent_cwd.to_owned(),
    };
    let Some(direction) = n.split else {
        return pane(n, &cwd, ctx, leaves);
    };
    ensure!(n.panes.len() >= 2, "{ctx}: a split needs at least 2 panes");
    ensure!(
        n.label.is_none()
            && n.command.is_none()
            && n.start.is_none()
            && n.resume.is_none()
            && n.agent.is_none(),
        "{ctx}: a split has no `label`, `command`, `start`, `resume` or `agent`; put them on its panes"
    );
    if let Some(r) = n.ratio {
        ensure!(r > 0.0 && r < 1.0, "{ctx}: `ratio` must be between 0 and 1");
    }
    let mut children = Vec::with_capacity(n.panes.len());
    for child in &n.panes {
        // Children inherit the split's env; their own keys win.
        let mut child = child.clone();
        let mut env = n.env.clone();
        env.append(&mut child.env);
        child.env = env;
        children.push(node(&child, &cwd, home, ctx, leaves)?);
    }
    Ok(chain(direction, n.ratio, children))
}

/// A pane node: its layout request, and its program into `leaves`.
fn pane(n: &Node, cwd: &Path, ctx: &str, leaves: &mut Vec<Leaf>) -> Result<Value> {
    ensure!(
        n.panes.is_empty(),
        "{ctx}: `panes` needs `split = \"right\"` or `\"down\"`"
    );
    ensure!(n.ratio.is_none(), "{ctx}: `ratio` needs `split`");
    ensure!(
        n.command.is_some() || (n.start.is_none() && n.resume.is_none()),
        "{ctx}: `start` and `resume` need `command`"
    );
    ensure!(
        n.command.is_some() || n.agent.is_none(),
        "{ctx}: `agent` needs `command`"
    );
    ensure!(
        n.agent.is_some() || (n.kind.is_none() && n.memory.is_none()),
        "{ctx}: `kind` and `memory` need `agent`"
    );

    let mut layout = json!({ "type": "pane", "cwd": cwd });
    if let Some(label) = &n.label {
        layout["label"] = json!(label);
    }
    if !n.env.is_empty() {
        layout["env"] = json!(n.env);
    }
    let Some(command) = &n.command else {
        leaves.push(None);
        return Ok(layout);
    };
    ensure!(!command.is_empty(), "{ctx}: `command` is empty");
    if let Some(resume) = &n.resume {
        ensure!(!resume.is_empty(), "{ctx}: `resume` is empty");
    }
    // Every program starts through `ranch run` in the pane's shell, so the
    // shell stays underneath. `layout.apply` only creates the shell.
    let start = n.start.unwrap_or(Start::Focus);
    let decl = match &n.agent {
        None => None,
        Some(slug) => {
            ensure!(
                is_slug(slug),
                "{ctx}: agent {slug:?} is not a slug ([a-z][a-z0-9-]*, at most 32)"
            );
            Some(AgentDecl {
                slug: slug.clone(),
                kind: n.kind,
                memory: n.memory.unwrap_or(Memory::Own),
            })
        }
    };
    let program = Program {
        command: command.clone(),
        resume: n.resume.clone(),
        env: n.env.clone(),
        start,
        agent: None,
    };
    leaves.push(Some((program, decl)));
    Ok(layout)
}

/// Nest n nodes into binary splits: `(a, (b, c))`. Without a `ratio`, the
/// sizes are equal.
fn chain(direction: Direction, ratio: Option<f64>, mut nodes: Vec<Value>) -> Value {
    if nodes.len() == 1 {
        return nodes.remove(0);
    }
    let ratio = ratio.unwrap_or(1.0 / nodes.len() as f64);
    let first = nodes.remove(0);
    json!({
        "type": "split",
        "direction": direction.as_str(),
        "ratio": ratio,
        "first": first,
        "second": chain(direction, None, nodes),
    })
}

#[cfg(test)]
mod tests {
    use super::{Direction, chain, is_slug};
    use serde_json::json;

    #[test]
    fn slugs() {
        assert!(is_slug("maintainer"));
        assert!(is_slug("builder-2"));
        assert!(!is_slug("Maintainer"));
        assert!(!is_slug("2nd"));
        assert!(!is_slug("my team"));
        assert!(!is_slug(""));
        assert!(!is_slug(&"a".repeat(33)));
    }

    #[test]
    fn three_panes_become_a_chain_with_equal_sizes() {
        let tree = chain(
            Direction::Right,
            None,
            vec![json!("a"), json!("b"), json!("c")],
        );
        assert_eq!(tree["direction"], "right");
        assert_eq!(tree["first"], "a");
        assert!((tree["ratio"].as_f64().unwrap() - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(tree["second"]["first"], "b");
        assert_eq!(tree["second"]["second"], "c");
        assert!((tree["second"]["ratio"].as_f64().unwrap() - 0.5).abs() < 1e-9);
    }
}
