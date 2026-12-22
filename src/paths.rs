//! Where ranch keeps its files, and where the herdr socket is.
//!
//! herdr gives each plugin a config and a state folder and passes them in
//! `HERDR_PLUGIN_CONFIG_DIR` and `HERDR_PLUGIN_STATE_DIR`. When ranch runs
//! outside a plugin hook (for example `ranch apply` in a shell), it uses
//! the same folders that herdr would give it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The plugin id in `herdr-plugin.toml`. herdr names the plugin's folders
/// after it, so it must not change.
pub const PLUGIN_ID: &str = "colingagnon.ranch";

/// `$HOME`.
fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is not set")
}

/// `$<var>`, else `~/<fallback>`.
fn xdg(var: &str, fallback: &str) -> Result<PathBuf> {
    match std::env::var_os(var) {
        Some(dir) if !dir.is_empty() => Ok(dir.into()),
        _ => Ok(home()?.join(fallback)),
    }
}

/// Make `link` a symlink to `target`. A link that points elsewhere, or a
/// file in its place, is replaced.
pub fn ensure_link(link: &Path, target: &Path) -> Result<()> {
    if std::fs::read_link(link).ok().as_deref() != Some(target) {
        let _ = std::fs::remove_file(link);
        std::os::unix::fs::symlink(target, link)
            .with_context(|| format!("link {}", link.display()))?;
    }
    Ok(())
}

/// The plugin config folder: `$HERDR_PLUGIN_CONFIG_DIR`, else
/// `$XDG_CONFIG_HOME/herdr/plugins/config/<id>`.
pub fn config_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("HERDR_PLUGIN_CONFIG_DIR") {
        return Ok(dir.into());
    }
    Ok(xdg("XDG_CONFIG_HOME", ".config")?
        .join("herdr/plugins/config")
        .join(PLUGIN_ID))
}

/// The plugin state folder: `$HERDR_PLUGIN_STATE_DIR`, else
/// `$XDG_STATE_HOME/herdr/plugins/<id>`.
pub fn state_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("HERDR_PLUGIN_STATE_DIR") {
        return Ok(dir.into());
    }
    Ok(xdg("XDG_STATE_HOME", ".local/state")?
        .join("herdr/plugins")
        .join(PLUGIN_ID))
}

/// The herdr API socket. An explicit `session` wins. Otherwise
/// `$HERDR_SOCKET_PATH` (set in herdr panes and plugin hooks), else the
/// default session's socket.
pub fn herdr_socket(session: Option<&str>) -> Result<PathBuf> {
    let herdr = xdg("XDG_CONFIG_HOME", ".config")?.join("herdr");
    match session {
        Some(name) => Ok(herdr.join("sessions").join(name).join("herdr.sock")),
        None => match std::env::var_os("HERDR_SOCKET_PATH") {
            Some(path) => Ok(path.into()),
            None => Ok(herdr.join("herdr.sock")),
        },
    }
}

/// The herdr session name: an explicit `session`, else `$HERDR_SESSION`
/// (set in herdr panes and plugin hooks), else `default`.
pub fn session_name(session: Option<&str>) -> String {
    session
        .map(str::to_owned)
        .or_else(|| {
            std::env::var("HERDR_SESSION")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "default".to_owned())
}

/// Per-session state: pane ids are unique only within one herdr session.
pub fn session_dir(session: &str) -> Result<PathBuf> {
    Ok(state_dir()?.join("sessions").join(session))
}

/// herdr's own config file: `$HERDR_CONFIG_PATH`, else
/// `$XDG_CONFIG_HOME/herdr/config.toml`.
pub fn herdr_config() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("HERDR_CONFIG_PATH") {
        return Ok(path.into());
    }
    Ok(xdg("XDG_CONFIG_HOME", ".config")?.join("herdr/config.toml"))
}
