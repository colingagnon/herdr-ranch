//! A small client for the herdr socket API.
//!
//! herdr speaks newline-delimited JSON over a Unix socket: one request
//! line, one reply line. ranch uses the socket instead of the `herdr` CLI,
//! because `layout.apply`, `session.snapshot` and `pane.process_info` are
//! socket methods.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::paths;

/// Read and write timeout of one API call.
const TIMEOUT: Duration = Duration::from_secs(30);

/// A connection target for herdr API calls.
#[derive(Debug, Clone)]
pub struct Client {
    /// The API socket.
    socket: PathBuf,
    /// The session name (for per-session ranch state).
    session: String,
}

impl Client {
    /// Connect to `session`, or to the session in the environment (see
    /// [`paths::herdr_socket`]).
    pub fn new(session: Option<&str>) -> Result<Self> {
        Ok(Self {
            socket: paths::herdr_socket(session)?,
            session: paths::session_name(session),
        })
    }

    /// The herdr session name (see [`paths::session_name`]).
    pub fn session(&self) -> &str {
        &self.session
    }

    /// The socket path this client talks to.
    pub fn socket(&self) -> &std::path::Path {
        &self.socket
    }

    /// Call one API method. Returns the reply's `result`, or an error with
    /// herdr's error message.
    pub fn call(&self, method: &str, params: Value) -> Result<Value> {
        let stream = UnixStream::connect(&self.socket).with_context(|| {
            format!(
                "connect to herdr at {} (is the server running?)",
                self.socket.display()
            )
        })?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut line =
            serde_json::to_vec(&json!({ "id": "ranch", "method": method, "params": params }))?;
        line.push(b'\n');
        (&stream).write_all(&line)?;
        let mut reply = String::new();
        BufReader::new(stream)
            .read_line(&mut reply)
            .with_context(|| format!("read reply to {method}"))?;
        let mut reply: Value = serde_json::from_str(&reply)
            .with_context(|| format!("bad reply to {method}: {reply:?}"))?;
        if let Some(err) = reply.get("error") {
            bail!("herdr {method}: {err}");
        }
        Ok(reply["result"].take())
    }

    /// The workspace that has focus now, if any.
    pub fn focused_workspace(&self) -> Result<Option<String>> {
        let snapshot = self.call("session.snapshot", json!({}))?;
        Ok(snapshot["snapshot"]["focused_workspace_id"]
            .as_str()
            .map(str::to_owned))
    }
}

/// A string field of a herdr reply, or an error that names it.
pub(crate) fn field(v: &Value, name: &str) -> Result<String> {
    v.as_str()
        .map(str::to_owned)
        .with_context(|| format!("herdr reply has no {name}"))
}
