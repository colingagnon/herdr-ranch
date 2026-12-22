//! Check a config and resolve it into herdr requests.
//!
//! The whole file is checked before the first change to herdr, so a bad
//! file changes nothing. That includes every token in commands, env values
//! and `.env.local` templates.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent::{self, AgentFiles, AgentRef};
use crate::agents_md;
use crate::config::{
    self, AgentKind, AgentsMd, Check, Config, Direction, Memory, Node, Preset, Repo, RepoUse,
    Start, Workspace,
};
use crate::paths;
use crate::ports::Registry;
use crate::repo::{self, Checkout};
use crate::tokens::{self, Tokens};

/// A checked config, ready to apply.
#[derive(Debug)]
pub struct Plan {
    /// The checked workspaces, in file order.
    pub workspaces: Vec<PlannedWorkspace>,
    /// Files the agent adapters need. `apply` writes them.
    pub agent_files: AgentFiles,
    /// The repos as declared (for state and `export`).
    pub repos: Vec<Repo>,
    /// The port registry with this plan's ports assigned. `apply` saves it.
    pub ports: Registry,
    /// Ports that this plan assigns for the first time: key and port.
    pub new_ports: Vec<(String, u16)>,
    /// The folder of the ranch file.
    pub base: PathBuf,
}

/// A checked workspace.
#[derive(Debug)]
pub struct PlannedWorkspace {
    /// Sidebar label.
    pub label: String,
    /// ranch's id for the workspace (agent ids, port keys).
    pub id: String,
    /// Absolute folder.
    pub cwd: PathBuf,
    /// Whether `apply` must create the folder (a workspace with repos on a
    /// fresh machine).
    pub create_cwd: bool,
    /// The workspace's checkouts.
    pub checkouts: Vec<Checkout>,
    /// The workspace's token values.
    pub tokens: Tokens,
    /// The `AGENTS.md` text for the folder, when `agents_md` is on.
    pub agents_md: Option<String>,
    /// What the file declares at workspace level (for state and `export`).
    pub declared: WorkspaceDecl,
    /// The tabs, in file order.
    pub tabs: Vec<PlannedTab>,
}

/// Workspace-level keys as the file declares them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDecl {
    /// `id`, when set in the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// `repos`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<RepoUse>,
    /// `vars`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
    /// `env`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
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

/// A pane's program, as the ranch file declares it (tokens unresolved).
/// ranch records it in its state; `ranch run` resolves tokens and adds
/// agent flags ([`agent::launch`]) when it starts the program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    /// argv, as declared.
    pub command: Vec<String>,
    /// argv used when herdr holds an agent session, as declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Vec<String>>,
    /// Env of the program (inherited from the workspace, the tab and
    /// splits).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// When the program starts.
    pub start: Start,
    /// The declared agent, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentRef>,
    /// Checks to pass before the program starts, as declared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preflight: Vec<Check>,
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

/// What the tree walk of one workspace needs.
struct NodeCtx<'a> {
    /// HOME, for `~` paths.
    home: Option<&'a Path>,
    /// The workspace's checkouts, by repo name.
    repos: &'a BTreeMap<String, PathBuf>,
    /// The workspace's tokens, to check and resolve.
    tokens: &'a Tokens,
}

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
    check_repos(&config.repos)?;
    let mut ports = Registry::load()?;
    let mut new_ports = Vec::new();
    let mut labels = BTreeSet::new();
    let mut agent_ids = BTreeSet::new();
    let mut agent_files = AgentFiles::default();
    let mut workspaces = Vec::new();
    let agents_template = agents_template(config, base, home.as_deref())?;
    for name in config.programs.keys() {
        ensure!(
            is_slug(name),
            "program {name:?}: the name is not a slug ([a-z][a-z0-9-]*, at most 32)"
        );
    }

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
        let ws_id = ws.id.clone().unwrap_or_else(|| ws.label.clone());
        let need_slug = |what: &str| -> Result<()> {
            ensure!(
                is_slug(&ws_id),
                "{ctx}: workspace id {ws_id:?} is not a slug ([a-z][a-z0-9-]*); set `id` on the workspace (needed for {what})"
            );
            Ok(())
        };

        let (cwd, create_cwd) = if ws.repos.is_empty() {
            (resolve(base, &ws.cwd, home.as_deref(), &ctx)?, false)
        } else {
            let cwd = absolute(base, &ws.cwd, home.as_deref(), &ctx)?;
            ensure!(
                !cwd.exists() || cwd.is_dir(),
                "{ctx}: cwd {} is not a folder",
                cwd.display()
            );
            let missing = !cwd.exists();
            (cwd, missing)
        };

        let checkouts = checkouts(ws, &config.repos, base, &cwd, &ctx)?;
        let mut tokens = Tokens::new();
        tokens.insert("workspace.id".into(), ws_id.clone());
        tokens.insert("workspace.label".into(), ws.label.clone());
        tokens.insert("workspace.cwd".into(), cwd.display().to_string());
        for (name, value) in &ws.vars {
            tokens.insert(format!("var.{name}"), value.clone());
        }
        for checkout in &checkouts {
            tokens.insert(
                format!("repo.{}.path", checkout.repo),
                checkout.path.display().to_string(),
            );
            let repo = config
                .repos
                .iter()
                .find(|r| r.name == checkout.repo)
                .context("checked above")?;
            for (name, range) in &repo.ports {
                need_slug("ports")?;
                let key = format!("{ws_id}/{name}");
                let (port, new) = ports.assign(&key, *range, &repo.name)?;
                if new {
                    new_ports.push((key, port));
                }
                tokens.insert(format!("port.{name}"), port.to_string());
            }
        }
        for checkout in &checkouts {
            checkout
                .render_env_local(&tokens)
                .with_context(|| ctx.clone())?;
        }
        let agents_md = agents_template
            .as_ref()
            .map(|(source, text)| -> Result<String> {
                let body = tokens::render(text, &tokens)
                    .with_context(|| format!("{ctx}: agents_md template {source}"))?;
                Ok(agents_md::with_marker(source, &body))
            })
            .transpose()?;
        let repo_paths: BTreeMap<String, PathBuf> = checkouts
            .iter()
            .map(|c| (c.repo.clone(), c.path.clone()))
            .collect();
        let node_ctx = NodeCtx {
            home: home.as_deref(),
            repos: &repo_paths,
            tokens: &tokens,
        };

        let mut tab_labels = BTreeSet::new();
        let mut tabs = Vec::new();
        for tab in &ws.tabs {
            let ctx = format!("{ctx}, tab {:?}", tab.label);
            ensure!(
                tab_labels.insert(tab.label.as_str()),
                "{ctx}: label is used twice in this workspace"
            );
            // The workspace env reaches every tab; the tab's own keys win.
            let mut root = expand(&tab.root(), &config.programs, &ctx)?;
            let mut env = ws.env.clone();
            env.append(&mut root.env);
            root.env = env;
            let mut leaves = Vec::new();
            let layout = node(&root, &cwd, &node_ctx, &ctx, &mut leaves)?;
            let mut programs = Vec::with_capacity(leaves.len());
            for leaf in leaves {
                programs.push(match leaf {
                    None => None,
                    Some((program, None)) => Some(program),
                    Some((mut program, Some(decl))) => {
                        need_slug("agents")?;
                        let agent_id = format!("{ws_id}/{}", decl.slug);
                        ensure!(
                            agent_ids.insert(agent_id.clone()),
                            "{ctx}: agent {agent_id:?} is declared twice"
                        );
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
                root: layout,
                programs,
            });
        }
        workspaces.push(PlannedWorkspace {
            label: ws.label.clone(),
            id: ws_id.clone(),
            cwd,
            create_cwd,
            checkouts,
            tokens,
            agents_md,
            declared: WorkspaceDecl {
                id: ws.id.clone(),
                repos: ws.repos.clone(),
                vars: ws.vars.clone(),
                env: ws.env.clone(),
            },
            tabs,
        });
    }
    Ok(Plan {
        workspaces,
        agent_files,
        repos: config.repos.clone(),
        ports,
        new_ports,
        base: base.to_path_buf(),
    })
}

/// File-wide repo checks: unique slug names, a URL, valid and uniquely
/// named port ranges.
fn check_repos(repos: &[Repo]) -> Result<()> {
    let mut names = BTreeSet::new();
    let mut port_names = BTreeMap::new();
    for repo in repos {
        let ctx = format!("repo {:?}", repo.name);
        ensure!(
            is_slug(&repo.name),
            "{ctx}: name is not a slug ([a-z][a-z0-9-]*, at most 32)"
        );
        ensure!(
            names.insert(repo.name.as_str()),
            "{ctx}: name is used twice"
        );
        ensure!(!repo.url.trim().is_empty(), "{ctx}: `url` is empty");
        for (name, [from, to]) in &repo.ports {
            ensure!(
                *from > 0 && from <= to,
                "{ctx}: port {name:?}: range [{from}, {to}] needs 0 < from <= to"
            );
            if let Some(other) = port_names.insert(name.as_str(), repo.name.as_str()) {
                bail!(
                    "{ctx}: port name {name:?} is also used by repo {other:?}; port names are unique across repos"
                );
            }
        }
    }
    Ok(())
}

/// The workspace's checkouts: defined repos, each once, at unique paths.
fn checkouts(
    ws: &Workspace,
    repos: &[Repo],
    base: &Path,
    cwd: &Path,
    ctx: &str,
) -> Result<Vec<Checkout>> {
    let (mut names, mut paths) = (BTreeSet::new(), BTreeSet::new());
    let mut out = Vec::new();
    for use_ in &ws.repos {
        let name = use_.name();
        let repo = repos
            .iter()
            .find(|r| r.name == name)
            .with_context(|| format!("{ctx}: uses unknown repo {name:?}"))?;
        ensure!(names.insert(name), "{ctx}: uses repo {name:?} twice");
        let path = cwd.join(use_.path());
        ensure!(
            paths.insert(path.clone()),
            "{ctx}: two repos check out into {}",
            path.display()
        );
        out.push(Checkout {
            repo: name.to_owned(),
            url: repo::resolve_url(&repo.url, base),
            git_ref: repo.git_ref.clone(),
            path,
            cache: base
                .join(repo::RANCH_DIR)
                .join(repo::CHECKOUTS_DIR)
                .join(name),
            env_dir: base.join(repo::RANCH_DIR).join(repo::ENV_DIR).join(name),
        });
    }
    Ok(out)
}

/// A slug: `[a-z][a-z0-9-]*`, at most 32 characters.
pub fn is_slug(s: &str) -> bool {
    let mut bytes = s.bytes();
    s.len() <= 32
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `path` made absolute against `parent` (or HOME for `~`), in the same
/// form herdr reports: the longest existing part canonicalized, and `.`
/// and `..` removed from the rest. The path may not exist yet.
fn absolute(parent: &Path, path: &str, home: Option<&Path>, ctx: &str) -> Result<PathBuf> {
    let joined = if path == "~" || path.starts_with("~/") {
        let home = home.with_context(|| format!("{ctx}: `~` used but HOME is not set"))?;
        home.join(path.trim_start_matches('~').trim_start_matches('/'))
    } else {
        parent.join(path)
    };
    Ok(canonical_prefix(&normalize(&joined)))
}

/// The `agents_md` template: its name for the marker line, and its text.
fn agents_template(
    config: &Config,
    base: &Path,
    home: Option<&Path>,
) -> Result<Option<(String, String)>> {
    Ok(match &config.agents_md {
        None | Some(AgentsMd::Builtin(false)) => None,
        Some(AgentsMd::Builtin(true)) => Some((
            "ranch's built-in template".to_owned(),
            agents_md::DEFAULT_TEMPLATE.to_owned(),
        )),
        Some(AgentsMd::Template(path)) => {
            let file = absolute(base, path, home, "agents_md")?;
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("agents_md: read template {}", file.display()))?;
            Some((format!("`{path}`"), text))
        }
    })
}

/// Remove `.` and `..` components without touching the disk.
fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Canonicalize the longest existing ancestor of `path` (resolving
/// symlinks, as herdr does), and keep the rest as it is.
fn canonical_prefix(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut rest = Vec::new();
    while !existing.exists() {
        match (
            existing.file_name().map(ToOwned::to_owned),
            existing.parent(),
        ) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
    let mut out = existing.canonicalize().unwrap_or(existing);
    out.extend(rest.iter().rev());
    out
}

/// Resolve `path` against `parent` (or HOME for `~`). It must be a folder.
fn resolve(parent: &Path, path: &str, home: Option<&Path>, ctx: &str) -> Result<PathBuf> {
    let joined = absolute(parent, path, home, ctx)?;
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
    nctx: &NodeCtx,
    ctx: &str,
    leaves: &mut Vec<Leaf>,
) -> Result<Value> {
    let cwd =
        match (&n.repo, &n.cwd) {
            (Some(_), Some(_)) => bail!("{ctx}: set `repo` or `cwd`, not both"),
            // A checkout may not exist before `apply` clones it.
            (Some(name), None) => nctx.repos.get(name).cloned().with_context(|| {
                format!("{ctx}: repo {name:?} is not in this workspace's `repos`")
            })?,
            (None, Some(c)) => resolve(parent_cwd, c, nctx.home, ctx)?,
            (None, None) => parent_cwd.to_owned(),
        };
    let Some(direction) = n.split else {
        return pane(n, &cwd, nctx, ctx, leaves);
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
        children.push(node(&child, &cwd, nctx, ctx, leaves)?);
    }
    Ok(chain(direction, n.ratio, children))
}

/// Expand `program = "<name>"` in `n` and in its panes. The preset fills
/// the keys that the node does not set; `env` merges, the node's keys win.
/// The preset's `kind` and `memory` apply only to a node with an `agent`.
fn expand(n: &Node, programs: &BTreeMap<String, Preset>, ctx: &str) -> Result<Node> {
    let mut out = n.clone();
    out.panes = n
        .panes
        .iter()
        .map(|child| expand(child, programs, ctx))
        .collect::<Result<_>>()?;
    let Some(name) = out.program.take() else {
        return Ok(out);
    };
    ensure!(
        n.split.is_none(),
        "{ctx}: a split has no `program`; put it on its panes"
    );
    let preset = programs
        .get(&name)
        .with_context(|| format!("{ctx}: program {name:?} is not declared ([program.{name}])"))?;
    let mut env = preset.env.clone();
    env.append(&mut out.env);
    out.env = env;
    out.command = out.command.or_else(|| preset.command.clone());
    out.start = out.start.or(preset.start);
    out.resume = out.resume.or_else(|| preset.resume.clone());
    out.preflight = out.preflight.or_else(|| preset.preflight.clone());
    if out.agent.is_some() {
        out.kind = out.kind.or(preset.kind);
        out.memory = out.memory.or(preset.memory);
    }
    Ok(out)
}

/// A pane node: its layout request, and its program into `leaves`.
fn pane(n: &Node, cwd: &Path, nctx: &NodeCtx, ctx: &str, leaves: &mut Vec<Leaf>) -> Result<Value> {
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
        n.command.is_some() || n.preflight.is_none(),
        "{ctx}: `preflight` needs `command`"
    );
    for c in n.preflight.iter().flatten() {
        ensure!(!c.check.is_empty(), "{ctx}: a preflight `check` is empty");
        ensure!(
            c.repair.as_ref().is_none_or(|r| !r.is_empty()),
            "{ctx}: a preflight `repair` is empty"
        );
    }
    ensure!(
        n.agent.is_some() || (n.kind.is_none() && n.memory.is_none()),
        "{ctx}: `kind` and `memory` need `agent`"
    );

    let env = tokens::render_env(&n.env, nctx.tokens).with_context(|| format!("{ctx}: env"))?;
    let mut layout = json!({ "type": "pane", "cwd": cwd });
    if let Some(label) = &n.label {
        layout["label"] = json!(label);
    }
    if !env.is_empty() {
        // The shell gets the resolved env when herdr creates it.
        layout["env"] = json!(env);
    }
    let Some(command) = &n.command else {
        leaves.push(None);
        return Ok(layout);
    };
    ensure!(!command.is_empty(), "{ctx}: `command` is empty");
    tokens::render_all(command, nctx.tokens).with_context(|| format!("{ctx}: command"))?;
    if let Some(resume) = &n.resume {
        ensure!(!resume.is_empty(), "{ctx}: `resume` is empty");
        tokens::render_all(resume, nctx.tokens).with_context(|| format!("{ctx}: resume"))?;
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
                memory: n.memory.unwrap_or_default(),
            })
        }
    };
    let program = Program {
        command: command.clone(),
        resume: n.resume.clone(),
        env: n.env.clone(),
        start,
        agent: None,
        preflight: n.preflight.clone().unwrap_or_default(),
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

    /// One preset, `p`, with every key set.
    fn presets() -> std::collections::BTreeMap<String, super::Preset> {
        let preset: super::Preset = toml::from_str(
            r#"
            command = ["claude"]
            resume = ["claude", "--resume", "{session_id}"]
            start = "eager"
            kind = "claude"
            memory = "own"
            env = { A = "preset", B = "preset" }
            "#,
        )
        .unwrap();
        [("p".to_owned(), preset)].into()
    }

    /// A node from TOML.
    fn node(text: &str) -> super::Node {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn program_fills_what_the_node_does_not_set() {
        let n = node(
            r#"program = "p"
agent = "a"
memory = "none"
command = ["own"]
env = { B = "node" }"#,
        );
        let out = super::expand(&n, &presets(), "test").unwrap();
        assert_eq!(out.program, None);
        assert_eq!(out.command, Some(vec!["own".to_owned()]));
        assert_eq!(out.resume.unwrap()[0], "claude");
        assert_eq!(out.start, Some(super::Start::Eager));
        assert_eq!(out.kind, Some(super::AgentKind::Claude));
        assert_eq!(out.memory, Some(super::Memory::None));
        assert_eq!(out.env["A"], "preset");
        assert_eq!(out.env["B"], "node");
    }

    #[test]
    fn program_agent_keys_need_an_agent() {
        let out = super::expand(&node(r#"program = "p""#), &presets(), "test").unwrap();
        assert_eq!(out.kind, None);
        assert_eq!(out.memory, None);
        assert!(out.command.is_some());
    }

    #[test]
    fn program_reaches_panes_of_a_split_but_not_the_split() {
        let split = node(
            r#"split = "right"
panes = [{ program = "p" }, {}]"#,
        );
        let out = super::expand(&split, &presets(), "test").unwrap();
        assert!(out.panes[0].command.is_some());
        assert!(out.panes[1].command.is_none());
        let bad = node(
            r#"split = "right"
program = "p"
panes = [{}, {}]"#,
        );
        let err = super::expand(&bad, &presets(), "test").unwrap_err();
        assert!(err.to_string().contains("a split has no `program`"));
    }

    #[test]
    fn paths_lose_dots_and_resolve_existing_parts() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("setup");
        std::fs::create_dir_all(&base).unwrap();
        let got = super::absolute(&base, "../work/./shop", None, "test").unwrap();
        assert_eq!(got, tmp.path().canonicalize().unwrap().join("work/shop"));
    }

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
