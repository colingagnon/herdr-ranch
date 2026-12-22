//! `ranch export`: write a ranch file from the live server. Reads only.
//!
//! Panes that ranch manages are written exactly, from ranch state. For
//! other panes, the program that runs or the agent that herdr sees is
//! written as a comment with a suggestion, never as an active key: applying
//! an export never starts something by surprise.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Value, json};
use toml::{Table, Value as Toml};

use crate::config::RepoUse;
use crate::config::{Memory, Start};
use crate::diff;
use crate::herdr::Client;
use crate::plan::WorkspaceDecl;
use crate::plan::is_slug;
use crate::state::{ManagedPane, State};

/// Build a ranch file from `client`'s session.
pub fn export(client: &Client) -> Result<String> {
    let state = State::load(client.session())?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut out = String::new();
    writeln!(
        out,
        "# Exported from herdr session {:?} by ranch {}.\n\
         # Panes that ranch manages are exact. For other panes, comments show\n\
         # what runs there; copy a suggestion into the pane to manage it.\n",
        client.session(),
        env!("CARGO_PKG_VERSION")
    )?;

    for repo in state.repos.values() {
        // A relative url is relative to the original ranch file; the export
        // may live elsewhere, so it gets the resolved url from a checkout.
        let relative = repo.url.starts_with("./") || repo.url.starts_with("../");
        let resolved = state
            .workspaces
            .values()
            .flat_map(|w| &w.checkouts)
            .find(|c| c.repo == repo.name)
            .map(|c| c.url.as_str());
        let url = if relative {
            resolved.unwrap_or(&repo.url)
        } else {
            &repo.url
        };
        writeln!(
            out,
            "[[repo]]\nname = {}\nurl = {}",
            Toml::from(repo.name.as_str()),
            Toml::from(url)
        )?;
        if let Some(git_ref) = &repo.git_ref {
            writeln!(out, "ref = {}", Toml::from(git_ref.as_str()))?;
        }
        if !repo.ports.is_empty() {
            let ports: Table = repo
                .ports
                .iter()
                .map(|(name, [from, to])| {
                    (
                        name.clone(),
                        Toml::Array(vec![
                            Toml::from(i64::from(*from)),
                            Toml::from(i64::from(*to)),
                        ]),
                    )
                })
                .collect();
            writeln!(out, "ports = {}", Toml::Table(ports))?;
        }
        writeln!(out)?;
    }

    let mut ws_labels = BTreeSet::new();
    for (label, ws_id) in diff::live_workspaces(client)? {
        let tabs = client.call("tab.list", json!({ "workspace_id": ws_id }))?;
        let tabs: Vec<(String, String)> = tabs["tabs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                Some((
                    t["tab_id"].as_str()?.to_owned(),
                    t["label"].as_str()?.to_owned(),
                ))
            })
            .collect();
        let mut layouts = Vec::new();
        for (tab_id, tab_label) in &tabs {
            let layout = client.call("layout.export", json!({ "tab_id": tab_id }))?;
            layouts.push((tab_label.clone(), layout["layout"]["root"].clone()));
        }
        let managed = state.workspaces.get(&ws_id);
        // A managed workspace's folder is in state; the first pane may be in
        // a checkout. Otherwise use the first pane's folder.
        let ws_cwd = managed
            .and_then(|m| m.tokens.get("workspace.cwd").cloned())
            .or_else(|| layouts.iter().find_map(|(_, root)| first_cwd(root)));
        let Some(ws_cwd) = ws_cwd else {
            continue; // a workspace with no panes
        };
        let ws_cwd = PathBuf::from(ws_cwd);
        let declared = managed.map(|m| m.declared.clone()).unwrap_or_default();
        let checkouts: Vec<(PathBuf, String)> = managed
            .into_iter()
            .flat_map(|m| &m.checkouts)
            .map(|c| (c.path.clone(), c.repo.clone()))
            .collect();

        let label = unique(&mut ws_labels, &label);
        writeln!(out, "[[workspace]]\nlabel = {}", Toml::from(label.as_str()))?;
        if let Some(id) = declared
            .id
            .as_deref()
            .or_else(|| workspace_id(&state, &ws_id))
            .filter(|id| *id != label)
        {
            writeln!(out, "id = {}", Toml::from(id))?;
        }
        writeln!(
            out,
            "cwd = {}",
            Toml::from(display_path(&ws_cwd, home.as_deref()))
        )?;
        workspace_keys(&mut out, &declared)?;

        let mut tab_labels = BTreeSet::new();
        for (tab_label, root) in &layouts {
            let mut notes = Vec::new();
            let mut ctx = Ctx {
                client,
                state: &state,
                home: home.as_deref(),
                notes: &mut notes,
                tab: tab_label,
                panes: 0,
                checkouts: &checkouts,
                ws_env: &declared.env,
            };
            let table = node(&mut ctx, root, &ws_cwd, true)?;
            let tab_label = unique(&mut tab_labels, tab_label);
            writeln!(out)?;
            for note in &notes {
                writeln!(out, "  # {note}")?;
            }
            writeln!(
                out,
                "  [[workspace.tab]]\n  label = {}",
                Toml::from(tab_label)
            )?;
            for (key, value) in &table {
                match (key.as_str(), value) {
                    ("panes", Toml::Array(panes)) => {
                        writeln!(out, "  panes = [")?;
                        for pane in panes {
                            writeln!(out, "    {pane},")?;
                        }
                        writeln!(out, "  ]")?;
                    }
                    _ => writeln!(out, "  {key} = {value}")?,
                }
            }
        }
        writeln!(out)?;
    }
    Ok(out)
}

/// What the tree walk of one tab needs.
struct Ctx<'a> {
    /// The server being exported.
    client: &'a Client,
    /// ranch state of that session, for managed panes.
    state: &'a State,
    /// HOME, to write paths as `~/...`.
    home: Option<&'a Path>,
    /// Comments to write above the tab.
    notes: &'a mut Vec<String>,
    /// The tab label, for suggested agent slugs.
    tab: &'a str,
    /// Panes seen so far in this tab, for note numbering.
    panes: usize,
    /// The workspace's checkouts: path and repo name.
    checkouts: &'a [(PathBuf, String)],
    /// The workspace env, which panes inherit and need not repeat.
    ws_env: &'a std::collections::BTreeMap<String, String>,
}

/// The workspace-level keys: `repos`, `vars`, `env`.
fn workspace_keys(out: &mut String, declared: &WorkspaceDecl) -> Result<()> {
    if !declared.repos.is_empty() {
        let repos: Vec<Toml> = declared
            .repos
            .iter()
            .map(|r| match r {
                RepoUse::Name(name) => Toml::from(name.as_str()),
                RepoUse::Full { .. } => {
                    let mut t = Table::new();
                    t.insert("name".into(), Toml::from(r.name()));
                    t.insert("path".into(), Toml::from(r.path()));
                    Toml::Table(t)
                }
            })
            .collect();
        writeln!(out, "repos = {}", Toml::Array(repos))?;
    }
    for (key, map) in [("vars", &declared.vars), ("env", &declared.env)] {
        if !map.is_empty() {
            let table: Table = map
                .iter()
                .map(|(k, v)| (k.clone(), Toml::from(v.as_str())))
                .collect();
            writeln!(out, "{key} = {}", Toml::Table(table))?;
        }
    }
    Ok(())
}

/// A herdr layout node as ranch-file keys. `root`: the tab's root node,
/// whose pane label is not written (a tab has only its tab label).
fn node(ctx: &mut Ctx, node: &Value, parent_cwd: &Path, root: bool) -> Result<Table> {
    let mut t = Table::new();
    if node["type"] == "split" {
        t.insert(
            "split".into(),
            Toml::from(
                node["direction"]
                    .as_str()
                    .context("split has no direction")?,
            ),
        );
        if let Some(ratio) = node["ratio"].as_f64() {
            t.insert(
                "ratio".into(),
                Toml::from((ratio * 1000.0).round() / 1000.0),
            );
        }
        let first = self::node(ctx, &node["first"], parent_cwd, false)?;
        let second = self::node(ctx, &node["second"], parent_cwd, false)?;
        t.insert(
            "panes".into(),
            Toml::Array(vec![Toml::Table(first), Toml::Table(second)]),
        );
        return Ok(t);
    }

    ctx.panes += 1;
    let pane_id = node["pane_id"].as_str().context("pane has no pane_id")?;
    let label = node["label"].as_str();
    if !root && let Some(label) = label {
        t.insert("label".into(), Toml::from(label));
    }
    let cwd = node["cwd"].as_str().map(Path::new);
    if let Some(repo) = cwd
        .and_then(|c| ctx.checkouts.iter().find(|(path, _)| path == c))
        .map(|(_, repo)| repo)
    {
        t.insert("repo".into(), Toml::from(repo.as_str()));
    } else if let Some(cwd) = cwd.filter(|c| *c != parent_cwd) {
        let shown = cwd.strip_prefix(parent_cwd).map_or_else(
            |_| display_path(cwd, ctx.home),
            |rel| rel.display().to_string(),
        );
        t.insert("cwd".into(), Toml::from(shown));
    }
    match ctx.state.panes.get(pane_id) {
        Some(managed) => program(&mut t, managed, ctx.ws_env),
        None => note_unmanaged(ctx, pane_id, label)?,
    }
    Ok(t)
}

/// The keys of a managed pane's program.
fn program(t: &mut Table, pane: &ManagedPane, ws_env: &std::collections::BTreeMap<String, String>) {
    let p = &pane.program;
    if let Some(agent) = &p.agent {
        t.insert("agent".into(), Toml::from(agent.slug()));
        if let Some(kind) = agent.kind {
            t.insert(
                "kind".into(),
                Toml::try_from(kind).expect("an enum serializes"),
            );
        }
        match agent.memory {
            Memory::Default => {}
            Memory::Own => {
                t.insert("memory".into(), Toml::from("own"));
            }
            Memory::None => {
                t.insert("memory".into(), Toml::from("none"));
            }
        }
    }
    t.insert("command".into(), strings(&p.command));
    if let Some(resume) = &p.resume {
        t.insert("resume".into(), strings(resume));
    }
    if p.start == Start::Eager {
        t.insert("start".into(), Toml::from("eager"));
    }
    if !p.preflight.is_empty() {
        t.insert(
            "preflight".into(),
            Toml::try_from(&p.preflight).expect("checks serialize"),
        );
    }
    // The workspace env is written once, at workspace level.
    let env: Table = p
        .env
        .iter()
        .filter(|(k, v)| ws_env.get(*k) != Some(*v))
        .map(|(k, v)| (k.clone(), Toml::from(v.as_str())))
        .collect();
    if !env.is_empty() {
        t.insert("env".into(), Toml::Table(env));
    }
}

/// Process names that count as "a shell at its prompt".
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "elvish", "xonsh",
];

/// A comment about what runs in a pane that ranch does not manage.
fn note_unmanaged(ctx: &mut Ctx, pane_id: &str, label: Option<&str>) -> Result<()> {
    let which = match (ctx.panes, label) {
        (1, None) => "pane".to_owned(),
        (n, None) => format!("pane {n}"),
        (n, Some(l)) => format!("pane {n} ({l:?})"),
    };
    let info = ctx.client.call("pane.get", json!({ "pane_id": pane_id }))?;
    let info = info.get("pane").unwrap_or(&info);
    if let Some(agent) = info["agent"].as_str() {
        let slug = slugify(ctx.tab);
        let suggestion = if agent == "claude" {
            format!(
                "agent = {:?}, kind = \"claude\", command = [\"claude\"], resume = [\"claude\", \"--resume\", \"{{session_id}}\"]",
                slug
            )
        } else {
            format!("agent = {slug:?}, command = [{agent:?}]")
        };
        ctx.notes.push(format!(
            "{which}: herdr sees agent {agent:?}. To manage it: {suggestion}"
        ));
        return Ok(());
    }
    let proc = ctx
        .client
        .call("pane.process_info", json!({ "pane_id": pane_id }))?;
    let proc = proc.get("process_info").unwrap_or(&proc);
    // The foreground process, unless it is a shell at its prompt.
    let foreground = proc["foreground_processes"].as_array().and_then(|ps| {
        ps.iter()
            .find(|p| p["pid"] == proc["foreground_process_group_id"])
            .or(ps.first())
    });
    let is_shell = |p: &Value| {
        p["name"]
            .as_str()
            .is_some_and(|n| SHELLS.contains(&n.trim_start_matches('-')))
    };
    if let Some(argv) = foreground
        .filter(|p| !is_shell(p))
        .and_then(|p| p["argv"].as_array())
        .filter(|argv| !argv.is_empty())
    {
        let argv: Vec<&str> = argv.iter().filter_map(Value::as_str).collect();
        ctx.notes.push(format!(
            "{which}: runs `{}`. To manage it: command = {}",
            argv.join(" "),
            strings(&argv)
        ));
    }
    Ok(())
}

/// A TOML array of strings.
fn strings<S: AsRef<str>>(items: &[S]) -> Toml {
    Toml::Array(items.iter().map(|s| Toml::from(s.as_ref())).collect())
}

/// The cwd of the first pane in a layout tree.
fn first_cwd(node: &Value) -> Option<String> {
    match node["type"].as_str()? {
        "pane" => node["cwd"].as_str().map(str::to_owned),
        _ => first_cwd(&node["first"]).or_else(|| first_cwd(&node["second"])),
    }
}

/// The workspace id that ranch's agents in this workspace use.
fn workspace_id<'a>(state: &'a State, ws_id: &str) -> Option<&'a str> {
    state
        .panes
        .values()
        .filter(|p| p.workspace_id == ws_id)
        .find_map(|p| p.agent_id()?.split_once('/').map(|(ws, _)| ws))
}

/// `~/...` when under HOME, else the absolute path.
fn display_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rel) if rel.as_os_str().is_empty() => "~".to_owned(),
        Some(rel) => format!("~/{}", rel.display()),
        None => path.display().to_string(),
    }
}

/// A label that is unique in `seen`: `label`, else `label (2)`, ...
fn unique(seen: &mut BTreeSet<String>, label: &str) -> String {
    let mut candidate = label.to_owned();
    let mut n = 2;
    while !seen.insert(candidate.clone()) {
        candidate = format!("{label} ({n})");
        n += 1;
    }
    candidate
}

/// A slug from a label, for suggestions: `Builder 1` -> `builder-1`.
fn slugify(label: &str) -> String {
    let mut slug = String::new();
    for c in label.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-').to_owned();
    if is_slug(&slug) {
        slug
    } else {
        format!("agent-{slug}")
    }
}

/// Write an export to stdout, or to `output`. An existing file is
/// overwritten only with `force`.
pub fn write(text: &str, output: Option<&Path>, force: bool) -> Result<()> {
    use std::io::Write as _;
    let Some(path) = output else {
        print!("{text}");
        return Ok(());
    };
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .create_new(!force)
        .open(path)
        .with_context(|| format!("write {} (use --force to overwrite)", path.display()))?;
    file.write_all(text.as_bytes())?;
    eprintln!("ranch: wrote {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{display_path, slugify, unique};
    use std::collections::BTreeSet;
    use std::path::Path;

    #[test]
    fn slugs_from_labels() {
        assert_eq!(slugify("Builder 1"), "builder-1");
        assert_eq!(slugify("IP Manager"), "ip-manager");
        assert_eq!(slugify("2nd"), "agent-2nd");
    }

    #[test]
    fn paths_under_home_use_tilde() {
        let home = Path::new("/home/u");
        assert_eq!(
            display_path(Path::new("/home/u/work"), Some(home)),
            "~/work"
        );
        assert_eq!(display_path(Path::new("/home/u"), Some(home)), "~");
        assert_eq!(display_path(Path::new("/srv/x"), Some(home)), "/srv/x");
    }

    #[test]
    fn duplicate_labels_get_a_number() {
        let mut seen = BTreeSet::new();
        assert_eq!(unique(&mut seen, "term"), "term");
        assert_eq!(unique(&mut seen, "term"), "term (2)");
        assert_eq!(unique(&mut seen, "term"), "term (3)");
    }
}
