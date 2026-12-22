//! Port registry: stable ports per workspace, from each repo's ranges.
//!
//! `<state dir>/ports.json` maps `<workspace id>/<name>` to a port. Once
//! given, a port stays with its workspace. A new port is the lowest port in
//! the range that the registry does not hold and that can be bound on
//! 127.0.0.1. The registry is per OS user.

use std::collections::{BTreeMap, BTreeSet};
use std::net::TcpListener;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::paths;

/// The registry: `<workspace id>/<name>` -> port.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    /// Ports, by key.
    pub ports: BTreeMap<String, u16>,
}

impl Registry {
    /// The registry file.
    pub fn path() -> Result<PathBuf> {
        Ok(paths::state_dir()?.join("ports.json"))
    }

    /// Load the registry. A missing file is an empty registry.
    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
        }
    }

    /// Save atomically: write a temp file, then rename it.
    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &path).with_context(|| format!("save {}", path.display()))?;
        Ok(())
    }

    /// The port for `key` in `range`: the registered one if it is in the
    /// range, else a new one (registered in memory; [`Registry::save`]
    /// keeps it). Returns the port and whether it is new.
    pub fn assign(&mut self, key: &str, range: [u16; 2], repo: &str) -> Result<(u16, bool)> {
        let [from, to] = range;
        if let Some(&port) = self.ports.get(key)
            && (from..=to).contains(&port)
        {
            return Ok((port, false));
        }
        let taken: BTreeSet<u16> = self
            .ports
            .iter()
            .filter(|(k, _)| *k != key)
            .map(|(_, p)| *p)
            .collect();
        let Some(port) = (from..=to).find(|p| !taken.contains(p) && can_bind(*p)) else {
            bail!("repo {repo:?}: no free port in {from}..={to} for {key}");
        };
        self.ports.insert(key.to_owned(), port);
        Ok((port, true))
    }
}

/// Whether a port can be bound on 127.0.0.1 now (nothing else holds it).
pub fn can_bind(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::Registry;

    #[test]
    fn a_port_stays_with_its_key() {
        let mut r = Registry::default();
        let (a, new_a) = r.assign("web/http", [47100, 47199], "app").unwrap();
        let (b, new_b) = r.assign("api/http", [47100, 47199], "app").unwrap();
        assert!(new_a && new_b);
        assert_ne!(a, b, "two workspaces get two ports");
        assert_eq!(
            r.assign("web/http", [47100, 47199], "app").unwrap(),
            (a, false)
        );
    }

    #[test]
    fn a_port_outside_a_changed_range_is_replaced() {
        let mut r = Registry::default();
        r.ports.insert("web/http".into(), 1);
        let (port, new) = r.assign("web/http", [47200, 47299], "app").unwrap();
        assert!(new && (47200..=47299).contains(&port));
    }

    #[test]
    fn a_full_range_is_an_error() {
        let mut r = Registry::default();
        r.ports.insert("other/x".into(), 47300);
        let err = r
            .assign("web/http", [47300, 47300], "app")
            .unwrap_err()
            .to_string();
        assert!(err.contains("no free port in 47300..=47300"), "{err}");
    }
}
