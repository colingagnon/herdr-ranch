//! Throwaway herdr servers for tests.
//!
//! Each `TestServer` gets its own temporary `HOME`, so its config, sessions,
//! plugins and sockets never touch the real user's herdr. All inherited
//! `HERDR_*` variables are removed, so a test that runs inside a herdr pane
//! cannot reach the session that hosts it.
//!
//! The kit has its own CLI runner and socket client. It does not use the code
//! under test to check results.

#![warn(missing_docs, clippy::missing_docs_in_private_items)]

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Session name inside the throwaway HOME. Short, to stay under the
/// 108-byte limit for Unix socket paths.
const SESSION: &str = "t";
/// How long a new server may take to answer.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long `server stop` may take before the kit kills the server.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// Read timeout of one socket request.
const RPC_TIMEOUT: Duration = Duration::from_secs(30);
/// Leave room under the 108-byte `sun_path` limit.
const MAX_SOCKET_PATH: usize = 100;

/// Whether a variable comes from the herdr session, or from the Claude Code
/// process, that runs the tests. A
/// new herdr variable must not reach the server under test: for example,
/// `HERDR_STARTUP_CWD` makes a server open a workspace at start.
fn is_host_var(name: &OsStr) -> bool {
    name == "TERM_PROGRAM" || name == "CLAUDECODE" || name.to_string_lossy().starts_with("HERDR_")
}

/// A throwaway herdr server with its own HOME. Stopped and removed on drop.
pub struct TestServer {
    /// The herdr binary under test.
    bin: PathBuf,
    /// The temp folder that holds HOME and logs. `None` after teardown.
    dir: Option<TempDir>,
    /// The server's HOME.
    home: PathBuf,
    /// The server's API socket.
    socket: PathBuf,
    /// The server process. `None` while stopped.
    child: Option<Child>,
    /// Counter for socket request ids.
    next_id: AtomicU64,
    /// Folder put first on PATH for the server and its panes (stub agents).
    bin_dir: PathBuf,
    /// Folders put before `bin_dir` on PATH (for example a wrapper).
    path_first: Vec<PathBuf>,
}

/// Options for `TestServer::start_with`.
#[derive(Default)]
pub struct Options {
    /// Content of the server's `config.toml`. Default: onboarding off.
    pub config: Option<String>,
    /// Stub programs: `(name, shell script body)`. Each becomes an
    /// executable in a folder that is first on PATH.
    pub stubs: Vec<(String, String)>,
    /// Folders to put on PATH before the stubs (for example a wrapper that
    /// must shadow a stub).
    pub path_first: Vec<PathBuf>,
}

impl TestServer {
    /// Start a new isolated server and wait until its API answers.
    pub fn start() -> Result<Self> {
        Self::start_with(Options::default())
    }

    /// Start with a config file and stub programs.
    pub fn start_with(opts: Options) -> Result<Self> {
        let bin = herdr_bin()?;
        let base = short_temp_base();
        let dir = tempfile::Builder::new()
            .prefix("rk")
            .tempdir_in(&base)
            .with_context(|| format!("create temp dir in {}", base.display()))?;
        let home = dir.path().join("h");
        let config = home.join(".config");
        std::fs::create_dir_all(&config)?;
        let session_dir = config.join("herdr/sessions").join(SESSION);
        let longest = session_dir.join("herdr-client.sock");
        if longest.as_os_str().len() > MAX_SOCKET_PATH {
            bail!(
                "socket path too long ({} bytes): {}. Set HERDR_TESTKIT_TMP to a shorter folder.",
                longest.as_os_str().len(),
                longest.display()
            );
        }
        std::fs::create_dir_all(config.join("herdr"))?;
        let cfg = opts.config.unwrap_or_else(|| "onboarding = false\n".into());
        std::fs::write(config.join("herdr/config.toml"), cfg)?;
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&bin_dir)?;
        // Panes and stubs that call `herdr` must get the same binary as the
        // server under test, not whatever is installed.
        std::os::unix::fs::symlink(&bin, bin_dir.join("herdr"))?;
        for (name, body) in &opts.stubs {
            use std::os::unix::fs::PermissionsExt;
            let p = bin_dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n"))?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
        }
        let mut server = TestServer {
            bin,
            dir: Some(dir),
            home,
            socket: session_dir.join("herdr.sock"),
            child: None,
            next_id: AtomicU64::new(0),
            bin_dir,
            path_first: opts.path_first,
        };
        server.spawn()?;
        Ok(server)
    }

    /// Start the server process and wait until its API answers.
    fn spawn(&mut self) -> Result<()> {
        let dir = self
            .dir
            .as_ref()
            .expect("live server has a dir")
            .path()
            .to_owned();
        let log = File::options()
            .create(true)
            .append(true)
            .open(dir.join("server.out"))?;
        let mut cmd = Command::new(&self.bin);
        cmd.args(["--session", SESSION, "server"])
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        self.scrub(&mut cmd);
        self.child = Some(
            cmd.spawn()
                .with_context(|| format!("spawn {}", self.bin.display()))?,
        );

        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            if let Some(status) = self.child.as_mut().unwrap().try_wait()? {
                bail!(
                    "herdr server exited early ({status}). Log:\n{}",
                    self.server_log()
                );
            }
            if self.socket.exists() && self.rpc("ping", json!({})).is_ok() {
                return Ok(());
            }
            if Instant::now() > deadline {
                bail!(
                    "herdr server not ready after {START_TIMEOUT:?}. Log:\n{}",
                    self.server_log()
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Cold restart: stop the server, start a new one on the same HOME.
    /// herdr restores the saved session.
    pub fn restart(&mut self) -> Result<()> {
        self.stop_process()?;
        self.spawn()
    }

    /// One raw socket request. Returns `result`, or fails with the error.
    pub fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let id = format!("tk{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let mut stream = UnixStream::connect(&self.socket)
            .with_context(|| format!("connect {}", self.socket.display()))?;
        stream.set_read_timeout(Some(RPC_TIMEOUT))?;
        let mut line = serde_json::to_vec(&json!({"id": id, "method": method, "params": params}))?;
        line.push(b'\n');
        stream.write_all(&line)?;
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply)?;
        let mut v: Value =
            serde_json::from_str(&reply).with_context(|| format!("bad reply: {reply:?}"))?;
        if let Some(err) = v.get("error") {
            bail!("{method}: {err}");
        }
        Ok(v["result"].take())
    }

    /// Run one herdr CLI command against this server and parse its JSON.
    pub fn cli<I, S>(&self, args: I) -> Result<Value>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut cmd = Command::new(&self.bin);
        cmd.args(["--session", SESSION]).args(args);
        self.scrub(&mut cmd);
        let out = cmd.output()?;
        if !out.status.success() {
            bail!(
                "herdr exited {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        serde_json::from_slice(&out.stdout).context("herdr output is not JSON")
    }

    /// A `Command` for a program under test (for example a plugin binary).
    /// Its env matches what herdr gives a plugin command: `HERDR_BIN_PATH`,
    /// `HERDR_SOCKET_PATH` and `HERDR_SESSION` point at this server.
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut cmd = Command::new(program);
        self.scrub(&mut cmd);
        cmd.env("HERDR_BIN_PATH", &self.bin)
            .env("HERDR_SOCKET_PATH", &self.socket)
            .env("HERDR_SESSION", SESSION);
        cmd
    }

    /// The running server's version, from `herdr status server`.
    pub fn server_version(&self) -> Result<String> {
        let mut cmd = Command::new(&self.bin);
        cmd.args(["--session", SESSION, "status", "server"]);
        self.scrub(&mut cmd);
        let out = String::from_utf8(cmd.output()?.stdout)?;
        out.lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix("version:").map(|v| v.trim().to_owned()))
            .with_context(|| format!("no version in status output: {out}"))
    }

    /// Attach a real TUI client through a pseudo-terminal (`script`).
    /// Send it key bytes with `Client::keys`. Size: 120x40.
    pub fn attach_client(&self) -> Result<Client> {
        let mut cmd = Command::new("script");
        let inner = format!(
            "stty rows 40 cols 120; exec {} --session {SESSION}",
            self.bin.display()
        );
        cmd.args(["-qfec", &inner, "/dev/null"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("TERM", "xterm-256color");
        self.scrub(&mut cmd);
        let child = cmd
            .spawn()
            .context("spawn `script` (util-linux) for a pty client")?;
        // Let the client attach and draw.
        std::thread::sleep(Duration::from_millis(800));
        Ok(Client { child })
    }

    /// The live topology, read back through the socket.
    pub fn topology(&self) -> Result<Topology> {
        Topology::read(self)
    }

    /// The environment of a pane's shell process, from `/proc` (Linux).
    pub fn pane_env(&self, pane_id: &str) -> Result<BTreeMap<String, String>> {
        let info = self.rpc("pane.process_info", json!({"pane_id": pane_id}))?;
        let pid = info["process_info"]["shell_pid"]
            .as_u64()
            .or_else(|| info["shell_pid"].as_u64())
            .with_context(|| format!("no shell_pid in {info}"))?;
        let raw = std::fs::read(format!("/proc/{pid}/environ"))
            .with_context(|| format!("read env of pid {pid}"))?;
        Ok(raw
            .split(|b| *b == 0)
            .filter_map(|kv| {
                let kv = String::from_utf8_lossy(kv);
                kv.split_once('=')
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
            })
            .collect())
    }

    /// Isolate a command: remove inherited `HERDR_*` variables, set HOME, and
    /// put the stub folders first on PATH.
    fn scrub(&self, cmd: &mut Command) {
        for (name, _) in std::env::vars_os().filter(|(name, _)| is_host_var(name)) {
            cmd.env_remove(name);
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let first = self
            .path_first
            .iter()
            .cloned()
            .chain(std::iter::once(self.bin_dir.clone()));
        let path = std::env::join_paths(first.chain(std::env::split_paths(&path)))
            .expect("PATH entries are valid");
        cmd.env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("PATH", path);
    }

    /// Link a local plugin folder into this server's HOME (`herdr plugin link`).
    /// Startup hooks run at the next server start.
    pub fn link_plugin(&self, dir: &Path) -> Result<Value> {
        self.cli([OsStr::new("plugin"), OsStr::new("link"), dir.as_os_str()])
    }

    /// Open an event subscription on its own connection.
    pub fn subscribe(&self, types: &[&str]) -> Result<Events> {
        let stream = UnixStream::connect(&self.socket)?;
        let subs: Vec<Value> = types.iter().map(|t| json!({"type": t})).collect();
        let mut line = serde_json::to_vec(
            &json!({"id": "sub", "method": "events.subscribe", "params": {"subscriptions": subs}}),
        )?;
        line.push(b'\n');
        (&stream).write_all(&line)?;
        let mut reader = BufReader::new(stream);
        let mut ack = String::new();
        reader.read_line(&mut ack)?;
        let ack: Value = serde_json::from_str(&ack)?;
        if ack["result"]["type"] != "subscription_started" {
            bail!("subscribe failed: {ack}");
        }
        Ok(Events { reader })
    }

    /// The env a herdr plugin command of `plugin_id` gets from this server,
    /// minus invocation context: socket, binary, config and state dirs.
    pub fn plugin_command(&self, program: impl AsRef<OsStr>, plugin_id: &str) -> Command {
        let mut cmd = self.command(program);
        cmd.env("HERDR_PLUGIN_ID", plugin_id)
            .env(
                "HERDR_PLUGIN_CONFIG_DIR",
                self.home
                    .join(".config/herdr/plugins/config")
                    .join(plugin_id),
            )
            .env(
                "HERDR_PLUGIN_STATE_DIR",
                self.home.join(".local/state/herdr/plugins").join(plugin_id),
            );
        cmd
    }

    /// A scratch folder inside this server's temp dir (removed on teardown).
    pub fn scratch(&self) -> PathBuf {
        let p = self
            .dir
            .as_ref()
            .expect("live server")
            .path()
            .join("scratch");
        std::fs::create_dir_all(&p).expect("create scratch");
        p
    }

    /// The server's API socket.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The temp HOME of this server.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The server's own logs, for failure messages.
    pub fn server_log(&self) -> String {
        let Some(dir) = &self.dir else {
            return String::new();
        };
        let mut log = std::fs::read_to_string(dir.path().join("server.out")).unwrap_or_default();
        let inner = self
            .home
            .join(".config/herdr/sessions")
            .join(SESSION)
            .join("herdr-server.log");
        log.push_str(&std::fs::read_to_string(inner).unwrap_or_default());
        log
    }

    /// Stop the server and remove its files. `Drop` calls this too.
    pub fn stop(mut self) -> Result<()> {
        self.teardown()
    }

    /// Stop the server process: `server stop` first, then kill after a timeout.
    fn stop_process(&mut self) -> Result<()> {
        let Some(mut child) = self.child.take() else {
            return Ok(());
        };
        // Ask nicely first. The server then closes its panes.
        let _ = self.rpc("server.stop", json!({}));
        let deadline = Instant::now() + STOP_TIMEOUT;
        while Instant::now() < deadline {
            if child.try_wait()?.is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        bail!("herdr server did not stop in {STOP_TIMEOUT:?}; killed it")
    }

    /// Stop the server, kill strays, and remove (or keep) the temp folder.
    fn teardown(&mut self) -> Result<()> {
        let stopped = self.stop_process();
        // herdr does not stop plugin processes (startup hooks) on server
        // stop. Kill anything that still runs with this test's HOME.
        let strays = kill_strays(&self.home);
        if strays > 0 && std::env::var_os("HERDR_TESTKIT_QUIET").is_none() {
            eprintln!("herdr-testkit: killed {strays} stray process(es) after stop");
        }
        if let Some(dir) = self.dir.take()
            && std::env::var_os("HERDR_TESTKIT_KEEP").is_some()
        {
            eprintln!("herdr-testkit: kept {}", dir.keep().display());
        }
        stopped
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Err(e) = self.teardown() {
            eprintln!("herdr-testkit: teardown: {e:#}");
        }
    }
}

/// Kill every process of this user whose env has `HOME=<home>`. Returns
/// how many it found. Linux only (`/proc`).
pub fn kill_strays(home: &Path) -> usize {
    let needle = format!("HOME={}", home.display());
    let me = std::process::id();
    let mut found = 0;
    for _ in 0..3 {
        let pids: Vec<u32> = std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
            .filter(|pid| *pid != me)
            .filter(|pid| {
                std::fs::read(format!("/proc/{pid}/environ"))
                    .is_ok_and(|env| env.split(|b| *b == 0).any(|kv| kv == needle.as_bytes()))
            })
            .collect();
        if pids.is_empty() {
            break;
        }
        found += pids.len();
        for pid in pids {
            let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    found
}

/// The herdr binary: `HERDR_TESTKIT_BIN`, else `herdr` on PATH.
fn herdr_bin() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("HERDR_TESTKIT_BIN") {
        return Ok(PathBuf::from(p));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|d| d.join("herdr"))
        .find(|p| p.is_file())
        .context("herdr not found on PATH; set HERDR_TESTKIT_BIN")
}

/// A short base folder for temp dirs: `HERDR_TESTKIT_TMP`, then
/// `XDG_RUNTIME_DIR`, then the system temp dir.
fn short_temp_base() -> PathBuf {
    std::env::var_os("HERDR_TESTKIT_TMP")
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// A TUI client attached through a pty. Killed on drop.
pub struct Client {
    /// The `script` process that hosts the client.
    child: Child,
}

impl Client {
    /// Write raw bytes to the client's terminal, for example `b"\x02m"`
    /// for `ctrl+b m`.
    pub fn keys(&mut self, bytes: &[u8]) -> Result<()> {
        let stdin = self.child.stdin.as_mut().context("client stdin closed")?;
        stdin.write_all(bytes)?;
        stdin.flush()?;
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A live event stream from `events.subscribe`.
pub struct Events {
    /// The subscription's own connection.
    reader: BufReader<UnixStream>,
}

impl Events {
    /// The next event (`{"event": ..., "data": ...}`), or `None` on timeout.
    pub fn next(&mut self, timeout: Duration) -> Result<Option<Value>> {
        self.reader.get_ref().set_read_timeout(Some(timeout))?;
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => bail!("event stream closed"),
            Ok(_) => Ok(Some(serde_json::from_str(&line)?)),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Events until `timeout` passes with no new event.
    pub fn drain(&mut self, timeout: Duration) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        while let Some(e) = self.next(timeout)? {
            out.push(e);
        }
        Ok(out)
    }
}

// ── Topology: what the server really has ────────────────────────────────

/// The live server, read back as workspaces, tabs and panes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topology {
    /// Workspaces, in sidebar order.
    pub workspaces: Vec<WorkspaceView>,
}

/// A live workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceView {
    /// herdr workspace id.
    pub id: String,
    /// Workspace label.
    pub label: String,
    /// Tabs, in order.
    pub tabs: Vec<TabView>,
}

/// A live tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabView {
    /// herdr tab id.
    pub id: String,
    /// Tab label.
    pub label: String,
    /// Split structure, for example `right(editor, down(tests, _))`.
    /// Pane labels name the leaves; `_` is a pane with no label.
    pub layout: String,
    /// Panes in layout order (depth first, `first` before `second`).
    pub panes: Vec<PaneView>,
}

/// A live pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneView {
    /// herdr pane id.
    pub id: String,
    /// Pane label, if set.
    pub label: Option<String>,
    /// The pane's cwd.
    pub cwd: String,
}

impl Topology {
    /// Read the topology through the server's socket.
    fn read(server: &TestServer) -> Result<Self> {
        let mut workspaces = Vec::new();
        for ws in arr(&server.rpc("workspace.list", json!({}))?["workspaces"])? {
            let ws_id = string(&ws["workspace_id"])?;
            let mut tabs = Vec::new();
            for tab in arr(&server.rpc("tab.list", json!({"workspace_id": ws_id}))?["tabs"])? {
                let tab_id = string(&tab["tab_id"])?;
                let export = server.rpc("layout.export", json!({"tab_id": tab_id}))?;
                let mut panes = Vec::new();
                let layout = walk(&export["layout"]["root"], &mut panes)?;
                tabs.push(TabView {
                    id: tab_id,
                    label: string(&tab["label"])?,
                    layout,
                    panes,
                });
            }
            workspaces.push(WorkspaceView {
                id: ws_id,
                label: string(&ws["label"])?,
                tabs,
            });
        }
        Ok(Topology { workspaces })
    }

    /// The workspace with this label, if any.
    pub fn workspace(&self, label: &str) -> Option<&WorkspaceView> {
        self.workspaces.iter().find(|w| w.label == label)
    }
}

/// Walk a layout tree: collect panes in order, return the layout string.
fn walk(node: &Value, panes: &mut Vec<PaneView>) -> Result<String> {
    match node["type"].as_str() {
        Some("pane") => {
            let label = node["label"].as_str().map(str::to_owned);
            let name = label.clone().unwrap_or_else(|| "_".into());
            panes.push(PaneView {
                id: string(&node["pane_id"])?,
                label,
                cwd: string(&node["cwd"])?,
            });
            Ok(name)
        }
        Some("split") => {
            let first = walk(&node["first"], panes)?;
            let second = walk(&node["second"], panes)?;
            Ok(format!(
                "{}({first}, {second})",
                string(&node["direction"])?
            ))
        }
        _ => bail!("unknown layout node {node}"),
    }
}

/// A JSON array, or an error.
fn arr(v: &Value) -> Result<&Vec<Value>> {
    v.as_array()
        .with_context(|| format!("expected array, got {v}"))
}

/// A JSON string, or an error.
fn string(v: &Value) -> Result<String> {
    v.as_str()
        .map(str::to_owned)
        .with_context(|| format!("expected string, got {v}"))
}
