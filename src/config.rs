//! The ranch file: TOML types, loading, and where the file is found.
//!
//! Unknown keys are an error, so a typo fails loudly. The types mirror the
//! file; [`crate::plan`] checks the values and resolves them.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

/// The file name ranch looks for in the current folder and the default
/// location.
pub const FILE_NAME: &str = "ranch.toml";

/// A whole ranch file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The workspaces, in sidebar order.
    #[serde(rename = "workspace", default)]
    pub workspaces: Vec<Workspace>,
    /// Git repos that workspaces can use.
    #[serde(rename = "repo", default)]
    pub repos: Vec<Repo>,
    /// An `AGENTS.md` for each workspace folder. Off when absent.
    #[serde(default)]
    pub agents_md: Option<AgentsMd>,
    /// Program presets by name, for `program = "<name>"` on a tab or pane.
    #[serde(rename = "program", default)]
    pub programs: BTreeMap<String, Preset>,
}

/// A program preset: how a program runs, declared once and used by name.
///
/// It holds no `agent`, `label`, `cwd` or `repo`: a preset says how a
/// program runs, the tab or pane says who and where. A key on the tab or
/// pane wins over the preset's key; `env` merges key by key.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    /// See [`Node::env`].
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// See [`Node::command`].
    pub command: Option<Vec<String>>,
    /// See [`Node::start`].
    pub start: Option<Start>,
    /// See [`Node::resume`].
    pub resume: Option<Vec<String>>,
    /// See [`Node::kind`]. Used only by a pane that declares an `agent`.
    pub kind: Option<AgentKind>,
    /// See [`Node::memory`]. Used only by a pane that declares an `agent`.
    pub memory: Option<Memory>,
    /// See [`Node::preflight`].
    pub preflight: Option<Vec<Check>>,
}

/// A check that must pass before a program starts. See
/// [`Node::preflight`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    /// argv. Exit status 0 means ready. Not run through a shell.
    pub check: Vec<String>,
    /// argv that `ranch run` runs in the pane, in the foreground, when
    /// `check` fails. Without it, ranch only reports the failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<Vec<String>>,
}

/// The `agents_md` key: `true` for ranch's template, or a template path
/// (relative to the ranch file, or `~/...`). `false` is the same as absent.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum AgentsMd {
    /// `true` or `false`.
    Builtin(bool),
    /// The path of a template file.
    Template(String),
}

/// A git repo, defined once for any workspace to use.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    /// Slug, unique in the file. Also the folder name in `env/` and
    /// `checkouts/`.
    pub name: String,
    /// Anything `git clone` accepts. `./` or `../` is relative to the ranch
    /// file's folder.
    pub url: String,
    /// Branch, tag or commit for new checkouts. Default: the remote's
    /// default branch.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// Named port ranges: `name = [from, to]`. Each workspace that uses the
    /// repo gets one port per name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ports: BTreeMap<String, [u16; 2]>,
}

/// A workspace's use of a repo: its name, or a name and a path.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum RepoUse {
    /// The repo name; the checkout path is the name.
    Name(String),
    /// The repo name and a checkout path.
    Full {
        /// The repo name.
        name: String,
        /// Checkout path, relative to the workspace cwd. Default: the name.
        path: Option<String>,
    },
}

impl RepoUse {
    /// The repo name.
    pub fn name(&self) -> &str {
        match self {
            RepoUse::Name(name) | RepoUse::Full { name, .. } => name,
        }
    }

    /// The checkout path, relative to the workspace cwd.
    pub fn path(&self) -> &str {
        match self {
            RepoUse::Name(name) | RepoUse::Full { name, path: None } => name,
            RepoUse::Full {
                path: Some(path), ..
            } => path,
        }
    }
}

/// A herdr workspace.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    /// Sidebar label. Unique in the file.
    pub label: String,
    /// Slug for agent ids (`<id>/<agent>`). Default: the label, if it is a
    /// slug.
    pub id: Option<String>,
    /// Relative paths start at the ranch file's folder. `~` is HOME.
    /// Created by `apply` when the workspace has repos.
    pub cwd: String,
    /// The repos this workspace checks out.
    #[serde(default)]
    pub repos: Vec<RepoUse>,
    /// Extra tokens: `{var.<name>}`.
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    /// Env inherited by every tab and pane of the workspace.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The tabs, in order.
    #[serde(rename = "tab", default)]
    pub tabs: Vec<Tab>,
}

/// A tab: its root node plus a tab label.
///
/// The node fields are spelled out here instead of `#[serde(flatten)]`,
/// because serde ignores `deny_unknown_fields` on flattened structs.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    /// Tab label. Unique in its workspace.
    pub label: String,
    /// Relative paths start at the workspace cwd.
    pub cwd: Option<String>,
    /// See [`Node::repo`].
    pub repo: Option<String>,
    /// Env for the programs in this tab.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// See [`Node::program`].
    pub program: Option<String>,
    /// See [`Node::command`].
    pub command: Option<Vec<String>>,
    /// See [`Node::start`].
    pub start: Option<Start>,
    /// See [`Node::resume`].
    pub resume: Option<Vec<String>>,
    /// See [`Node::agent`].
    pub agent: Option<String>,
    /// See [`Node::kind`].
    pub kind: Option<AgentKind>,
    /// See [`Node::memory`].
    pub memory: Option<Memory>,
    /// See [`Node::preflight`].
    pub preflight: Option<Vec<Check>>,
    /// See [`Node::split`].
    pub split: Option<Direction>,
    /// See [`Node::ratio`].
    pub ratio: Option<f64>,
    /// See [`Node::panes`].
    #[serde(default)]
    pub panes: Vec<Node>,
}

impl Tab {
    /// The tab as a node, without its tab label.
    pub fn root(&self) -> Node {
        Node {
            label: None,
            cwd: self.cwd.clone(),
            repo: self.repo.clone(),
            env: self.env.clone(),
            program: self.program.clone(),
            command: self.command.clone(),
            start: self.start,
            resume: self.resume.clone(),
            agent: self.agent.clone(),
            kind: self.kind,
            memory: self.memory,
            preflight: self.preflight.clone(),
            split: self.split,
            ratio: self.ratio,
            panes: self.panes.clone(),
        }
    }
}

/// A pane, or a split of two or more nodes in one direction.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// Pane label.
    pub label: Option<String>,
    /// Relative paths start at the parent's cwd.
    pub cwd: Option<String>,
    /// Run in this workspace's checkout of a repo (instead of `cwd`).
    pub repo: Option<String>,
    /// Env for the program. A split's env reaches its children.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Name of a program preset (`[program.<name>]`) for this pane.
    pub program: Option<String>,
    /// argv of the pane's program. Not run through a shell.
    pub command: Option<Vec<String>>,
    /// When `command` starts. Default: [`Start::Focus`].
    pub start: Option<Start>,
    /// argv used instead of `command` when herdr holds an agent session for
    /// the pane. `{session_id}` is replaced with its id.
    pub resume: Option<Vec<String>>,
    /// Agent slug in this workspace.
    pub agent: Option<String>,
    /// Agent kind, for the memory adapter.
    pub kind: Option<AgentKind>,
    /// Agent memory. Default: [`Memory::Default`].
    pub memory: Option<Memory>,
    /// Checks that `ranch run` runs, in order, before it starts `command`.
    /// A failed check blocks the program: see [`crate::preflight`].
    pub preflight: Option<Vec<Check>>,
    /// Makes this node a split.
    pub split: Option<Direction>,
    /// Size of the first child of a split, between 0 and 1.
    pub ratio: Option<f64>,
    /// Children of a split, in order.
    #[serde(default)]
    pub panes: Vec<Node>,
}

/// When a pane's program starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Start {
    /// When its workspace gets focus.
    Focus,
    /// At once, and again after each server start.
    Eager,
}

/// Agent memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Memory {
    /// Claude's own default: memory per working folder. ranch changes nothing.
    #[default]
    Default,
    /// Its own memory folder.
    Own,
    /// No memory.
    None,
}

/// Agent kinds that have an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    /// Claude Code.
    Claude,
}

/// Split direction, in herdr's terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Side by side.
    Right,
    /// Stacked.
    Down,
}

impl Direction {
    /// The name herdr uses in layout requests.
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Right => "right",
            Direction::Down => "down",
        }
    }
}

impl Config {
    /// Parse a ranch file. Returns the config and the folder that relative
    /// paths start from.
    pub fn load(path: &Path) -> Result<(Self, PathBuf)> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let config = toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        let base = path
            .canonicalize()
            .with_context(|| format!("resolve {}", path.display()))?
            .parent()
            .context("a file has a parent folder")?
            .to_owned();
        Ok((config, base))
    }
}

/// Where the ranch file came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `--config <path>`
    Flag,
    /// `./ranch.toml` in the current folder
    CurrentDir,
    /// The plugin config folder
    Default,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Source::Flag => "--config",
            Source::CurrentDir => "./ranch.toml",
            Source::Default => "default location",
        })
    }
}

/// Find the ranch file. First match wins: `flag`, then `cwd/ranch.toml`,
/// then `default_dir/ranch.toml`.
pub fn find(flag: Option<&Path>, cwd: &Path, default_dir: &Path) -> Result<(PathBuf, Source)> {
    if let Some(path) = flag {
        ensure!(path.is_file(), "--config {}: no such file", path.display());
        return Ok((path.to_owned(), Source::Flag));
    }
    let local = cwd.join(FILE_NAME);
    if local.is_file() {
        return Ok((local, Source::CurrentDir));
    }
    let default = default_dir.join(FILE_NAME);
    if default.is_file() {
        return Ok((default, Source::Default));
    }
    bail!(
        "no ranch file: pass --config <path>, or create {} or {}",
        local.display(),
        default.display()
    )
}

#[cfg(test)]
mod tests {
    use super::{Source, find};

    #[test]
    fn lookup_order() {
        let tmp = tempfile::tempdir().unwrap();
        let (cwd, default) = (tmp.path().join("cwd"), tmp.path().join("default"));
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&default).unwrap();
        let flag = tmp.path().join("other.toml");
        std::fs::write(&flag, "").unwrap();

        assert!(
            find(None, &cwd, &default).is_err(),
            "nothing found is an error"
        );
        std::fs::write(default.join("ranch.toml"), "").unwrap();
        assert_eq!(
            find(None, &cwd, &default).unwrap(),
            (default.join("ranch.toml"), Source::Default)
        );
        std::fs::write(cwd.join("ranch.toml"), "").unwrap();
        assert_eq!(
            find(None, &cwd, &default).unwrap(),
            (cwd.join("ranch.toml"), Source::CurrentDir)
        );
        assert_eq!(
            find(Some(&flag), &cwd, &default).unwrap(),
            (flag.clone(), Source::Flag)
        );
        assert!(find(Some(&tmp.path().join("missing.toml")), &cwd, &default).is_err());
    }
}
