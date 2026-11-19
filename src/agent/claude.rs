//! The Claude Code adapter (`kind = "claude"`).
//!
//! - Memory: a generated settings file per agent, passed with `--settings`,
//!   sets `autoMemoryDirectory` to the agent's own folder (or turns memory
//!   off with `autoMemoryEnabled = false`).
//! - Identity: `--name <agent id>` shows the agent in Claude's session lists.
//! - [`wrapper`]: gives a hand-typed `claude` the same identity.

pub mod wrapper;

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::json;

use super::{AgentFiles, AgentRef};
use crate::config::Memory;
use crate::paths;

/// The name of Claude Code's binary; also the name the wrapper runs under.
pub const BINARY: &str = "claude";

/// Where agent memory lives, relative to HOME.
pub const MEMORY_ROOT: &str = ".claude/agent-memory";

/// The memory folder for starts with no known identity.
pub const QUARANTINE: &str = "_quarantine";

/// Whether Claude Code saved conversation `id`. It saves a conversation
/// only after its first message, so `--resume` of an unused one fails.
/// Looks in every project folder under `~/.claude/projects`.
pub fn session_saved(id: &str) -> bool {
    let Some(home) = std::env::var_os("HOME") else {
        return true;
    };
    let file = format!("{id}.jsonl");
    std::fs::read_dir(Path::new(&home).join(".claude/projects"))
        .map(|dirs| dirs.flatten().any(|d| d.path().join(&file).is_file()))
        .unwrap_or(true)
}

/// Where the agent's memory is, for the agents file.
pub fn memory_note(agent: &AgentRef) -> String {
    match agent.memory {
        Memory::Default => "Claude default (per working folder)".to_owned(),
        Memory::Own => format!("own: `~/{MEMORY_ROOT}/{}`", agent.id),
        Memory::None => "off".to_owned(),
    }
}

/// The generated settings file of an agent.
pub fn settings_path(agent_id: &str) -> Result<PathBuf> {
    Ok(paths::state_dir()?
        .join("agents")
        .join(format!("{agent_id}.settings.json")))
}

/// The settings file for starts with no known identity.
pub fn quarantine_settings() -> Result<PathBuf> {
    Ok(paths::state_dir()?
        .join("agents")
        .join(format!("{QUARANTINE}.settings.json")))
}

/// The memory folder of an agent with `memory = "own"`.
pub fn memory_dir(home: &Path, agent_id: &str) -> PathBuf {
    home.join(MEMORY_ROOT).join(agent_id)
}

/// `autoMemoryDirectory` value for a memory folder name, relative to `~`.
fn memory_setting(name: &str) -> String {
    format!("~/{MEMORY_ROOT}/{name}")
}

/// Plan time: the agent's settings file (empty for `memory = "default"`)
/// and memory folder. With `memory = "own"`, also the quarantine settings
/// and folder that the [`wrapper`] uses.
pub fn prepare(agent: &AgentRef, home: Option<&Path>, files: &mut AgentFiles) -> Result<()> {
    let content = match agent.memory {
        Memory::Default => json!({}),
        Memory::Own => {
            if let Some(home) = home {
                files.dirs.insert(memory_dir(home, &agent.id));
            }
            json!({ "autoMemoryDirectory": memory_setting(&agent.id) })
        }
        Memory::None => json!({ "autoMemoryEnabled": false }),
    };
    files.files.insert(settings_path(&agent.id)?, content);
    if agent.memory != Memory::Own {
        return Ok(());
    }
    files.files.insert(
        quarantine_settings()?,
        json!({ "autoMemoryDirectory": memory_setting(QUARANTINE) }),
    );
    if let Some(home) = home {
        files.dirs.insert(home.join(MEMORY_ROOT).join(QUARANTINE));
    }
    Ok(())
}

/// Start time: `claude --settings <file> --name <agent id> <args...>`.
pub fn launch_argv(agent: &AgentRef, mut argv: Vec<String>) -> Result<Vec<String>> {
    if argv.is_empty() {
        return Ok(argv);
    }
    let flags = [
        "--settings".to_owned(),
        settings_path(&agent.id)?.display().to_string(),
        "--name".to_owned(),
        agent.id.clone(),
    ];
    argv.splice(1..1, flags);
    Ok(argv)
}

#[cfg(test)]
mod tests {
    use super::{AgentRef, launch_argv};
    use crate::config::{AgentKind, Memory};

    #[test]
    fn flags_go_after_the_program_name() {
        let a = AgentRef {
            id: "web/reviewer".into(),
            kind: Some(AgentKind::Claude),
            memory: Memory::Own,
        };
        let argv = launch_argv(&a, vec!["claude".into(), "-c".into()]).unwrap();
        assert_eq!(argv[0], "claude");
        assert_eq!(argv[1], "--settings");
        assert!(
            argv[2].ends_with("agents/web/reviewer.settings.json"),
            "{}",
            argv[2]
        );
        assert_eq!(&argv[3..], ["--name", "web/reviewer", "-c"]);
    }
}
