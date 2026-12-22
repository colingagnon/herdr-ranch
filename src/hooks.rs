//! Starting programs from herdr hooks. No ranch process stays running.
//!
//! herdr runs two short ranch commands from the plugin manifest:
//! - `[[startup]]` runs `ranch boot`: start `eager` programs and the
//!   programs of the focused workspace.
//! - `[[events]] on = "workspace.focused"` runs `ranch on-focus`: start the
//!   programs of the focused workspace.
//!
//! Each pane starts at most once per server run. A claim file per pane and
//! run makes this hold when hooks run at the same time. The run id comes
//! from the herdr socket file, which herdr creates new at each server
//! start, so every hook computes the same id without a race.
//!
//! A start types ` PATH=<bin>:$PATH; <ranch> run` into the pane's idle
//! shell. The leading space keeps the line out of shell history (bash
//! `ignorespace`, zsh `HIST_IGNORE_SPACE`, fish). `ranch run` then becomes
//! the program. `<bin>` holds `ranch` and the agent wrappers, so `ranch`
//! works in that pane, and an agent typed by hand later still gets its
//! flags, with no global install.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::config::Start;
use crate::herdr::Client;
use crate::paths;
use crate::shell::quote;
use crate::state::{ManagedPane, State};

/// After a focus event, wait this long, then act only if the workspace
/// still has focus. `apply` and quick sidebar moves send bursts of events.
const SETTLE: Duration = Duration::from_millis(250);

/// The current server run: inode and change time of the herdr socket.
pub fn run_id(client: &Client) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(client.socket())
        .with_context(|| format!("stat {}", client.socket().display()))?;
    Ok(format!(
        "{}-{}.{:09}",
        meta.ino(),
        meta.ctime(),
        meta.ctime_nsec()
    ))
}

/// The claims folder of a session.
fn claims_root(session: &str) -> Result<PathBuf> {
    Ok(paths::session_dir(session)?.join("claims"))
}

/// The claim file of a pane in a run. Its existence means: started (or
/// found busy) in that run.
pub fn claim_path(session: &str, run: &str, pane_id: &str) -> Result<PathBuf> {
    Ok(claims_root(session)?
        .join(run)
        .join(pane_id.replace(':', "_")))
}

/// The marker that `ranch boot` writes when it has finished: holds the run id.
pub fn boot_marker(session: &str) -> Result<PathBuf> {
    Ok(paths::session_dir(session)?.join("boot.done"))
}

/// Claim a pane for this run. Only the first caller gets `true`.
fn claim(session: &str, run: &str, pane_id: &str) -> Result<bool> {
    let file = claim_path(session, run, pane_id)?;
    let dir = file.parent().context("claim has a folder")?;
    std::fs::create_dir_all(dir)?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
    {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Give up the claim of a pane for the current run, so that the next
/// hook may start it again. A pane with no claim is fine.
pub fn release(client: &Client, pane_id: &str) -> Result<()> {
    let file = claim_path(client.session(), &run_id(client)?, pane_id)?;
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Remove the claims of earlier runs.
fn prune_claims(session: &str, run: &str) -> Result<()> {
    for entry in std::fs::read_dir(claims_root(session)?)
        .into_iter()
        .flatten()
        .flatten()
    {
        if entry.file_name() != run {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Ok(())
}

/// The `[[startup]]` hook.
pub fn boot(client: &Client, log: &mut dyn Write) -> Result<()> {
    let run = run_id(client)?;
    prune_claims(client.session(), &run)?;
    let focused = client.focused_workspace()?;
    writeln!(log, "boot: run {run}, focused workspace {focused:?}")?;
    start_where(client, log, |p| {
        p.program.start == Start::Eager || Some(&p.workspace_id) == focused.as_ref()
    })?;
    // Marker for `ranch status` and tests.
    let marker = boot_marker(client.session())?;
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(marker, &run)?;
    Ok(())
}

/// The `[[events]] on = "workspace.focused"` hook. `event` is
/// `HERDR_PLUGIN_EVENT_JSON`.
pub fn on_focus(client: &Client, event: &str, log: &mut dyn Write) -> Result<()> {
    let event: Value =
        serde_json::from_str(event).context("HERDR_PLUGIN_EVENT_JSON is not JSON")?;
    let ws = event["data"]["workspace_id"]
        .as_str()
        .context("focus event has no workspace_id")?;
    // Cheap exit: this hook runs on every workspace switch.
    if !State::load(client.session())?.manages_workspace(ws) {
        return Ok(());
    }
    std::thread::sleep(SETTLE);
    if client.focused_workspace()?.as_deref() != Some(ws) {
        writeln!(log, "on-focus: {ws} lost focus within {SETTLE:?}; skip")?;
        return Ok(());
    }
    start_where(client, log, |p| p.workspace_id == ws)
}

/// Start the programs of the managed panes that `pick` selects, at most
/// once per server run.
pub fn start_where(
    client: &Client,
    log: &mut dyn Write,
    pick: impl Fn(&ManagedPane) -> bool,
) -> Result<()> {
    let run = run_id(client)?;
    let ranch = std::env::current_exe()?;
    let bin = wrapper_bin(&ranch)?;
    let session = client.session();
    for (pane_id, pane) in State::load(session)?.panes.iter().filter(|(_, p)| pick(p)) {
        if !claim(session, &run, pane_id)? {
            continue; // started (or found busy) earlier in this run
        }
        if let Err(e) = start_pane(client, &ranch, &bin, pane_id, pane, log) {
            writeln!(log, "{pane_id}: {e:#}")?;
        }
    }
    Ok(())
}

/// Type the start line into the pane, if its shell is idle.
fn start_pane(
    client: &Client,
    ranch: &Path,
    bin: &Path,
    pane_id: &str,
    pane: &ManagedPane,
    log: &mut dyn Write,
) -> Result<()> {
    let info = client.call("pane.process_info", json!({ "pane_id": pane_id }))?;
    let info = info.get("process_info").unwrap_or(&info);
    let (shell, foreground) = (
        info["shell_pid"].as_u64(),
        info["foreground_process_group_id"].as_u64(),
    );
    if shell.is_none() || shell != foreground {
        writeln!(
            log,
            "{pane_id}: busy (shell {shell:?}, foreground {foreground:?}); skip"
        )?;
        return Ok(());
    }
    client.call(
        "pane.send_input",
        json!({
            "pane_id": pane_id,
            "text": start_line(ranch, bin, Shell::of_pid(shell.unwrap_or_default())),
            "keys": ["enter"]
        }),
    )?;
    writeln!(
        log,
        "{pane_id} ({} / {}): started",
        pane.workspace, pane.tab
    )?;
    Ok(())
}

/// The line typed into a pane. The leading space keeps it out of shell
/// history. It puts `bin` first on the shell's own PATH, which stays set
/// after the program exits.
pub fn start_line(ranch: &Path, bin: &Path, shell: Shell) -> String {
    let bin = quote(&bin.display().to_string());
    let ranch = quote(&ranch.display().to_string());
    match shell {
        Shell::Fish => format!(" set -gx PATH {bin} $PATH; {ranch} run"),
        Shell::Posix => format!(" PATH={bin}:\"$PATH\"; {ranch} run"),
    }
}

/// The kind of shell in a pane, for the syntax of the start line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// sh, bash, zsh and the like.
    Posix,
    /// fish.
    Fish,
}

impl Shell {
    /// The shell with process id `pid`, from its process name. Unknown
    /// shells count as POSIX.
    pub fn of_pid(pid: u64) -> Self {
        let name = std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .ok()
            .or_else(|| {
                std::process::Command::new("ps")
                    .args(["-o", "comm=", "-p", &pid.to_string()])
                    .output()
                    .ok()
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            })
            .unwrap_or_default();
        if name.trim().trim_start_matches('-').ends_with("fish") {
            Self::Fish
        } else {
            Self::Posix
        }
    }
}

/// The folder that the start line puts first on a pane's PATH, in the
/// plugin state folder: `ranch` itself, and the agent wrappers.
pub fn wrapper_bin(ranch: &Path) -> Result<PathBuf> {
    let bin = paths::state_dir()?.join("bin");
    crate::agent::link_wrappers(&bin, ranch)?;
    paths::ensure_link(&bin.join("ranch"), ranch)?;
    Ok(bin)
}

/// The hooks that herdr runs from the plugin manifest.
#[derive(Debug, Clone, Copy)]
pub enum Hook {
    /// `[[startup]]`
    Boot,
    /// `[[events]] on = "workspace.focused"`
    OnFocus,
}

/// Run a hook as herdr calls it. Refuses to run outside the plugin, and
/// logs to `ranch.log` in the plugin state folder.
pub fn run(hook: Hook) -> Result<()> {
    let name = match hook {
        Hook::Boot => "boot",
        Hook::OnFocus => "on-focus",
    };
    if std::env::var("HERDR_PLUGIN_ID").as_deref() != Ok(paths::PLUGIN_ID) {
        anyhow::bail!(
            "`ranch {name}` is a herdr hook of the {} plugin",
            paths::PLUGIN_ID
        );
    }
    let dir = paths::state_dir()?;
    std::fs::create_dir_all(&dir)?;
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("ranch.log"))?;
    let client = Client::new(None)?;
    match hook {
        Hook::Boot => boot(&client, &mut log),
        Hook::OnFocus => {
            let event = std::env::var("HERDR_PLUGIN_EVENT_JSON")
                .context("HERDR_PLUGIN_EVENT_JSON is not set")?;
            on_focus(&client, &event, &mut log)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Shell, start_line};
    use std::path::Path;

    #[test]
    fn start_line_has_a_leading_space_sets_path_and_quotes() {
        let bin = Path::new("/st/bin");
        assert_eq!(
            start_line(Path::new("/opt/ranch"), bin, Shell::Posix),
            " PATH=/st/bin:\"$PATH\"; /opt/ranch run"
        );
        assert_eq!(
            start_line(Path::new("/a b/ranch"), bin, Shell::Posix),
            " PATH=/st/bin:\"$PATH\"; '/a b/ranch' run"
        );
        assert_eq!(
            start_line(Path::new("/opt/ranch"), bin, Shell::Fish),
            " set -gx PATH /st/bin $PATH; /opt/ranch run"
        );
    }
}
