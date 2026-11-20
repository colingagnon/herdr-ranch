//! `ranch status`: is ranch healthy, and what is running? Reads only.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};

use crate::agent::AgentRef;
use crate::agent::claude::{self, MEMORY_ROOT, QUARANTINE};
use crate::config::{AgentKind, Memory, Start};
use crate::herdr::Client;
use crate::ports::{self, Registry};
use crate::repo::Health;
use crate::state::{self, State};
use crate::{hooks, paths};

/// Everything `ranch status` reports. Serializes as the `--json` output.
#[derive(Debug, Serialize)]
pub struct Status {
    /// The herdr session.
    pub session: String,
    /// The herdr server.
    pub server: Server,
    /// ranch's herdr hooks.
    pub hooks: Hooks,
    /// herdr's agent resume setting.
    pub herdr_setting: Setting,
    /// Managed panes.
    pub panes: Vec<Pane>,
    /// Declared agents.
    pub agents: Vec<Agent>,
    /// Memory folders of agents that no session's state declares.
    pub orphaned_memory: Vec<PathBuf>,
    /// Notes in the quarantine memory folder, for the operator to sort.
    pub quarantine: Vec<PathBuf>,
    /// The `claude` wrapper.
    pub wrapper: Wrapper,
    /// The workspaces' checkouts.
    pub checkouts: Vec<CheckoutStatus>,
    /// The workspaces' ports.
    pub ports: Vec<PortStatus>,
    /// One line per problem found. Empty when all is well.
    pub problems: Vec<String>,
}

/// The herdr server.
#[derive(Debug, Serialize)]
pub struct Server {
    /// The API socket.
    pub socket: PathBuf,
    /// Whether it answers.
    pub reachable: bool,
    /// The current server run (see [`hooks::run_id`]).
    pub run: Option<String>,
}

/// ranch's herdr hooks.
#[derive(Debug, Serialize)]
pub struct Hooks {
    /// Whether herdr lists the ranch plugin.
    pub plugin_linked: Option<bool>,
    /// Whether `ranch boot` finished in the current server run.
    pub booted_this_run: bool,
    /// Recent hook runs that did not succeed.
    pub failures: Vec<Value>,
}

/// herdr's agent resume setting.
#[derive(Debug, Serialize)]
pub struct Setting {
    /// herdr's config file.
    pub config: PathBuf,
    /// herdr's `[session] resume_agents_on_restore` (default `true`).
    pub resume_agents_on_restore: bool,
}

/// A managed pane.
#[derive(Debug, Serialize)]
pub struct Pane {
    /// herdr pane id.
    pub pane_id: String,
    /// Workspace label.
    pub workspace: String,
    /// Tab label.
    pub tab: String,
    /// When its program starts.
    pub start: Start,
    /// Agent id, if the pane declares an agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// `dormant`, `started` (in this server run), `missing` (the pane is
    /// gone), or `unknown` (server not reachable).
    pub state: &'static str,
}

/// A declared agent.
#[derive(Debug, Serialize)]
pub struct Agent {
    /// Agent id.
    pub id: String,
    /// Adapter.
    pub kind: Option<AgentKind>,
    /// Memory setting.
    pub memory: Memory,
    /// Generated settings file, if the adapter uses one.
    pub settings: Option<PathBuf>,
    /// Whether that file exists.
    pub settings_exists: bool,
    /// Memory folder, if the agent has its own.
    pub memory_dir: Option<PathBuf>,
    /// Whether that folder exists.
    pub memory_dir_exists: bool,
}

/// The `claude` wrapper.
#[derive(Debug, Serialize)]
pub struct Wrapper {
    /// The first `claude` on PATH.
    pub claude_on_path: Option<PathBuf>,
    /// Whether that `claude` is the ranch wrapper.
    pub is_ranch: bool,
}

/// A workspace's checkout of a repo.
#[derive(Debug, Serialize)]
pub struct CheckoutStatus {
    /// Workspace label.
    pub workspace: String,
    /// Repo name.
    pub repo: String,
    /// Checkout path.
    pub path: PathBuf,
    /// Present, missing, or drifted.
    pub health: Health,
    /// Whether `.env` is ranch's link to the shared env file.
    pub env_link: bool,
}

/// A workspace's port.
#[derive(Debug, Serialize)]
pub struct PortStatus {
    /// `<workspace id>/<name>`
    pub key: String,
    /// The port.
    pub port: u16,
    /// Whether something listens on it now (for example the workspace's
    /// own server).
    pub in_use: bool,
}

/// Gather the status of `client`'s session.
pub fn status(client: &Client) -> Result<Status> {
    let session = client.session().to_owned();
    let state = State::load(&session)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut problems = Vec::new();

    let reachable = client.call("ping", json!({})).is_ok();
    let run = reachable.then(|| hooks::run_id(client).ok()).flatten();
    if !reachable {
        problems.push(format!(
            "herdr is not reachable at {}",
            client.socket().display()
        ));
    }

    let hooks = hook_status(
        client,
        reachable,
        &session,
        run.as_deref(),
        &state,
        &mut problems,
    );
    let herdr_setting = herdr_setting(&mut problems)?;

    let mut panes = Vec::new();
    for (pane_id, pane) in &state.panes {
        let state = match (&run, reachable) {
            (_, false) | (None, _) => "unknown",
            (Some(run), true) => {
                if client
                    .call("pane.get", json!({ "pane_id": pane_id }))
                    .is_err()
                {
                    problems.push(format!(
                        "pane {pane_id} ({} / {}) is gone; its state entry is stale",
                        pane.workspace, pane.tab
                    ));
                    "missing"
                } else if hooks::claim_path(&session, run, pane_id)?.exists() {
                    "started"
                } else {
                    "dormant"
                }
            }
        };
        panes.push(Pane {
            pane_id: pane_id.clone(),
            workspace: pane.workspace.clone(),
            tab: pane.tab.clone(),
            start: pane.program.start,
            agent: pane.agent_id().map(str::to_owned),
            state,
        });
    }

    let mut agents = Vec::new();
    for agent in state
        .panes
        .values()
        .filter_map(|p| p.program.agent.as_ref())
    {
        agents.push(agent_status(agent, home.as_deref(), &mut problems)?);
    }
    let orphaned_memory = orphans(home.as_deref())?;
    let quarantine = quarantine_notes(home.as_deref());
    let checkouts = checkout_status(&state, &mut problems);
    let ports = port_status(&state)?;
    if !quarantine.is_empty() {
        problems.push(format!(
            "{} note(s) in the memory quarantine; sort them into agent folders",
            quarantine.len()
        ));
    }

    Ok(Status {
        session,
        server: Server {
            socket: client.socket().to_owned(),
            reachable,
            run,
        },
        hooks,
        herdr_setting,
        panes,
        agents,
        orphaned_memory,
        quarantine,
        wrapper: wrapper_status(),
        checkouts,
        ports,
        problems,
    })
}

/// Plugin, boot marker and recent hook failures.
fn hook_status(
    client: &Client,
    reachable: bool,
    session: &str,
    run: Option<&str>,
    state: &State,
    problems: &mut Vec<String>,
) -> Hooks {
    let booted_this_run = run.is_some_and(|run| {
        hooks::boot_marker(session)
            .ok()
            .and_then(|m| std::fs::read_to_string(m).ok())
            .as_deref()
            == Some(run)
    });
    let (mut plugin_linked, mut failures) = (None, Vec::new());
    if reachable {
        if let Ok(list) = client.call("plugin.list", json!({})) {
            let linked = list["plugins"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|p| p["plugin_id"] == paths::PLUGIN_ID);
            plugin_linked = Some(linked);
            if !linked && !state.panes.is_empty() {
                problems.push(format!(
                    "the {} plugin is not installed in herdr: programs will not start on focus",
                    paths::PLUGIN_ID
                ));
            }
        }
        if let Ok(logs) = client.call(
            "plugin.log.list",
            json!({ "plugin_id": paths::PLUGIN_ID, "limit": 50 }),
        ) {
            failures = logs["logs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|l| !matches!(l["status"].as_str(), Some("succeeded" | "running")))
                .cloned()
                .collect();
            if !failures.is_empty() {
                problems.push(format!(
                    "{} recent hook run(s) failed; see `herdr plugin log list --plugin {}`",
                    failures.len(),
                    paths::PLUGIN_ID
                ));
            }
        }
        if plugin_linked == Some(true) && !booted_this_run {
            problems.push("`ranch boot` has not finished in this server run".to_owned());
        }
    }
    Hooks {
        plugin_linked,
        booted_this_run,
        failures,
    }
}

/// Read herdr's `resume_agents_on_restore` (default `true`).
fn herdr_setting(problems: &mut Vec<String>) -> Result<Setting> {
    let config = paths::herdr_config()?;
    let resume = std::fs::read_to_string(&config)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|t| t.get("session")?.get("resume_agents_on_restore")?.as_bool())
        .unwrap_or(true);
    if resume {
        problems.push(format!(
            "herdr resumes all agents at once after a restart; set `[session] resume_agents_on_restore = false` in {}",
            config.display()
        ));
    }
    Ok(Setting {
        config,
        resume_agents_on_restore: resume,
    })
}

/// Settings file and memory folder of one agent.
fn agent_status(
    agent: &AgentRef,
    home: Option<&Path>,
    problems: &mut Vec<String>,
) -> Result<Agent> {
    let claude = agent.kind == Some(AgentKind::Claude);
    let settings = claude
        .then(|| claude::settings_path(&agent.id))
        .transpose()?;
    let settings_exists = settings.as_ref().is_some_and(|p| p.is_file());
    let memory_dir = (claude && agent.memory == Memory::Own)
        .then(|| home.map(|h| claude::memory_dir(h, &agent.id)))
        .flatten();
    let memory_dir_exists = memory_dir.as_ref().is_some_and(|p| p.is_dir());
    if settings.is_some() && !settings_exists {
        problems.push(format!(
            "agent {}: settings file is missing; run `ranch apply`",
            agent.id
        ));
    }
    Ok(Agent {
        id: agent.id.clone(),
        kind: agent.kind,
        memory: agent.memory,
        settings,
        settings_exists,
        memory_dir,
        memory_dir_exists,
    })
}

/// Memory folders `<root>/<workspace>/<agent>` that no session declares.
fn orphans(home: Option<&Path>) -> Result<Vec<PathBuf>> {
    let Some(home) = home else {
        return Ok(Vec::new());
    };
    let mut declared = BTreeSet::new();
    for session in state::sessions()? {
        for pane in State::load(&session)?.panes.values() {
            if let Some(id) = pane.agent_id() {
                declared.insert(id.to_owned());
            }
        }
    }
    let root = home.join(MEMORY_ROOT);
    let mut found = Vec::new();
    for ws in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let ws_name = ws.file_name().to_string_lossy().into_owned();
        if ws_name == QUARANTINE || !ws.path().is_dir() {
            continue;
        }
        for agent in std::fs::read_dir(ws.path()).into_iter().flatten().flatten() {
            let id = format!("{ws_name}/{}", agent.file_name().to_string_lossy());
            if agent.path().is_dir() && !declared.contains(&id) {
                found.push(agent.path());
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Notes in the quarantine memory folder.
fn quarantine_notes(home: Option<&Path>) -> Vec<PathBuf> {
    let Some(home) = home else { return Vec::new() };
    let mut notes: Vec<PathBuf> = std::fs::read_dir(home.join(MEMORY_ROOT).join(QUARANTINE))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    notes.sort();
    notes
}

/// Where `claude` on PATH points.
fn wrapper_status() -> Wrapper {
    let me = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let claude = std::env::split_paths(&path)
        .map(|d| d.join("claude"))
        .find(|c| c.is_file());
    let is_ranch = claude
        .as_ref()
        .and_then(|c| c.canonicalize().ok())
        .is_some_and(|c| Some(c) == me);
    Wrapper {
        claude_on_path: claude,
        is_ranch,
    }
}

impl Status {
    /// Print the status: JSON, or the text report.
    pub fn print(&self, json: bool) -> Result<()> {
        if json {
            println!("{}", serde_json::to_string_pretty(self)?);
        } else {
            print!("{self}");
        }
        Ok(())
    }
}

/// Health of every checkout in the session.
fn checkout_status(state: &State, problems: &mut Vec<String>) -> Vec<CheckoutStatus> {
    let mut out = Vec::new();
    for ws in state.workspaces.values() {
        for c in &ws.checkouts {
            let health = c.health();
            let env_link = c.env_link_ok();
            let at = format!("{} / {} ({})", ws.label, c.repo, c.path.display());
            match &health {
                Health::Missing => problems.push(format!("{at}: missing; run `ranch apply`")),
                Health::NotGit => problems.push(format!("{at}: not a git repo")),
                Health::OtherRemote(url) => problems.push(format!(
                    "{at}: origin is {url:?}, the file says {:?}",
                    c.url
                )),
                Health::Ok | Health::Changes(_) => {}
            }
            if !matches!(health, Health::Missing) && !env_link {
                problems.push(format!(
                    "{at}: .env is not ranch's link to {}",
                    c.shared_env().display()
                ));
            }
            out.push(CheckoutStatus {
                workspace: ws.label.clone(),
                repo: c.repo.clone(),
                path: c.path.clone(),
                health,
                env_link,
            });
        }
    }
    out
}

/// The registered ports of the session's workspaces.
fn port_status(state: &State) -> Result<Vec<PortStatus>> {
    let ids: BTreeSet<String> = state
        .workspaces
        .values()
        .filter_map(|w| w.tokens.get("workspace.id").cloned())
        .collect();
    Ok(Registry::load()?
        .ports
        .into_iter()
        .filter(|(key, _)| key.split_once('/').is_some_and(|(ws, _)| ids.contains(ws)))
        .map(|(key, port)| PortStatus {
            key,
            port,
            in_use: !ports::can_bind(port),
        })
        .collect())
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let yes_no = |b: bool| if b { "yes" } else { "no" };
        writeln!(f, "session   {}", self.session)?;
        writeln!(
            f,
            "server    {} ({})",
            if self.server.reachable {
                "reachable"
            } else {
                "NOT reachable"
            },
            self.server.socket.display()
        )?;
        writeln!(
            f,
            "hooks     plugin installed: {}, boot this run: {}, recent failures: {}",
            self.hooks.plugin_linked.map_or("unknown", yes_no),
            yes_no(self.hooks.booted_this_run),
            self.hooks.failures.len()
        )?;
        writeln!(
            f,
            "resume    herdr resume_agents_on_restore = {}",
            self.herdr_setting.resume_agents_on_restore
        )?;
        writeln!(
            f,
            "wrapper   {}",
            match (&self.wrapper.claude_on_path, self.wrapper.is_ranch) {
                (Some(_), true) => "claude on PATH is the ranch wrapper".to_owned(),
                (Some(p), false) => format!(
                    "in ranch panes (from the start line); not on this PATH (claude: {})",
                    p.display()
                ),
                (None, _) =>
                    "in ranch panes (from the start line); no claude on this PATH".to_owned(),
            }
        )?;
        writeln!(f, "\npanes ({})", self.panes.len())?;
        for p in &self.panes {
            let agent = p
                .agent
                .as_deref()
                .map(|a| format!("  agent {a}"))
                .unwrap_or_default();
            writeln!(
                f,
                "  {:8} {:7} {} / {}{agent}",
                p.state, p.pane_id, p.workspace, p.tab
            )?;
        }
        if !self.agents.is_empty() {
            writeln!(f, "\nagents ({})", self.agents.len())?;
            for a in &self.agents {
                let memory = match (&a.memory_dir, a.memory) {
                    (Some(dir), _) => format!(
                        "memory {}{}",
                        dir.display(),
                        if a.memory_dir_exists {
                            ""
                        } else {
                            " (MISSING)"
                        }
                    ),
                    (None, Memory::None) => "memory off".to_owned(),
                    (None, Memory::Default) => "memory: Claude default (per folder)".to_owned(),
                    (None, Memory::Own) => "memory: no adapter".to_owned(),
                };
                writeln!(f, "  {}  {memory}", a.id)?;
            }
        }
        if !self.checkouts.is_empty() {
            writeln!(f, "\nrepos ({})", self.checkouts.len())?;
            for c in &self.checkouts {
                let health = match &c.health {
                    Health::Ok => "ok".to_owned(),
                    Health::Missing => "MISSING".to_owned(),
                    Health::NotGit => "NOT A GIT REPO".to_owned(),
                    Health::OtherRemote(url) => format!("OTHER ORIGIN {url}"),
                    Health::Changes(n) => format!("ok, {n} uncommitted change(s)"),
                };
                writeln!(
                    f,
                    "  {} / {}  {}  {health}",
                    c.workspace,
                    c.repo,
                    c.path.display()
                )?;
            }
        }
        if !self.ports.is_empty() {
            writeln!(f, "\nports ({})", self.ports.len())?;
            for p in &self.ports {
                writeln!(
                    f,
                    "  {:5}  {}  {}",
                    p.port,
                    p.key,
                    if p.in_use { "in use" } else { "free" }
                )?;
            }
        }
        if !self.orphaned_memory.is_empty() {
            writeln!(
                f,
                "\norphaned memory (no agent declares it; kept, never deleted)"
            )?;
            for p in &self.orphaned_memory {
                writeln!(f, "  {}", p.display())?;
            }
        }
        if self.problems.is_empty() {
            writeln!(f, "\nno problems found")
        } else {
            writeln!(f, "\nproblems ({})", self.problems.len())?;
            self.problems
                .iter()
                .try_for_each(|p| writeln!(f, "  - {p}"))
        }
    }
}
