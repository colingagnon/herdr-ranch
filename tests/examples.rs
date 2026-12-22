//! Runs every example in `docs/examples/` as a test.
//!
//! Each example folder holds:
//! - `ranch.toml`  — the config. Its comments are the user docs.
//! - `expect.toml` — what the server must look like after `apply`.
//!
//! Steps per example:
//! 1. Copy the folder to a temp root; create `setup.dirs`; install stubs.
//! 2. Start a throwaway server, link the plugin (hooks: `[[startup]]` runs
//!    `ranch boot`, `workspace.focused` runs `ranch on-focus`), restart so
//!    the startup hook runs, and wait for it.
//! 3. Run `ranch apply` with plugin env. Compare. Run `[[step]]`s.
//! 4. Tear down.
//!
//! `expect.toml` keys:
//! - `setup.dirs`  — folders to create under the root before apply.
//! - `setup.herdr_config` — content of herdr's `config.toml` (default: none).
//! - `setup.wrapper` — `true`: the binary under test, linked as `claude`,
//!   first on PATH (ahead of the stubs), as a user installs the wrapper.
//! - `setup.stubs` — stub programs on PATH. `claude`: logs its args to
//!   `{root}/stub.log`; on a fresh start it reports the native session
//!   `stub-session` to herdr, as the real integration does.
//! - `error`       — apply must fail with this text, and change nothing.
//! - `files` / `absent` — files under the root that must / must not exist.
//! - `log`         — lines of `{root}/stub.log`, in any order (panes start
//!   in parallel).
//! - `[[json]]`    — `path` and `equals`: a file whose JSON equals the given
//!   JSON text.
//! - `[[workspace]]` with `label` and `[[workspace.tab]]`:
//!   - `label`, `layout` (for example `right(editor, down(tests, _))`)
//!   - `[[workspace.tab.pane]]` in layout order: `cwd`, `env` (subset).
//! - `[[step]]`: `do = "focus"` (with `workspace = "<label>"`),
//!   `do = "restart"`, `do = "new-workspace"` (with `workspace`: a label;
//!   makes a workspace outside the ranch file), or `do = "type"` (with `workspace`, `tab`, `text`:
//!   types a line into the tab's first pane, as a user would), then the
//!   same `files` / `absent` / `log` checks.
//!   `clear = [...]` removes files under the root before the action.
//!
//! - `setup.git` — names of local bare repos to create at
//!   `{root}/remotes/<name>.git`: `README.md` on `main`, plus `DEV.md` on a
//!   `dev` branch. Example configs use them as `url = "./remotes/<name>.git"`.
//! - `stdout` / `stderr` — texts that the first `apply` must print.
//! - `[[file]]` — `path` (must exist) and `contains` (texts it must hold).
//! - `[[link]]` — `path` must be a symlink to `target`.
//!
//! The whole example folder (except `expect.toml`) is copied to the root,
//! subfolders too, so an example can ship files such as `env/app/.env`.
//! - In a `[[step]]`: `do = "apply"` runs `apply` again (optional `config`:
//!   passed as `--config`; optional `stdout` and `stdout_absent`), and `[[step.workspaces]]`
//!   checks the full topology after the step (same keys as `[[workspace]]`).
//!
//! `{root}` is the temp root, `{home}` the server's HOME, and `{state}`
//! the plugin state folder. Paths in `files` / `absent` may use them.
//! Run one example: `EXAMPLE=04 cargo test --test examples`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use herdr_testkit::{Options, TestServer};
use serde_json::json;
use toml::Value;

const BIN: &str = env!("CARGO_BIN_EXE_ranch");
const PLUGIN_ID: &str = herdr_ranch::paths::PLUGIN_ID;
/// How long a file must stay absent to count as "not started".
const ABSENT_WAIT: Duration = Duration::from_millis(800);

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/examples")
}

fn example_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(examples_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().join("ranch.toml").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Examples run in parallel: each has its own server. `EXAMPLE_JOBS` sets
/// the number of workers (default: CPU count, at most 8).
#[test]
fn examples() {
    let filter = std::env::var("EXAMPLE").ok();
    let names: Vec<String> = example_names()
        .into_iter()
        .filter(|n| filter.as_deref().is_none_or(|f| n.contains(f)))
        .collect();
    assert!(!names.is_empty(), "no example matched");
    let jobs = std::env::var("EXAMPLE_JOBS")
        .ok()
        .and_then(|j| j.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get().min(8)));

    let queue = std::sync::Mutex::new(names.clone());
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs.min(names.len()) {
            scope.spawn(|| {
                loop {
                    // Own statement: the lock must drop before the example runs.
                    let next = queue.lock().unwrap().pop();
                    let Some(name) = next else { break };
                    let started = Instant::now();
                    let result = run_example(&examples_dir().join(&name));
                    results
                        .lock()
                        .unwrap()
                        .push((name, result, started.elapsed()));
                }
            });
        }
    });

    let mut results = results.into_inner().unwrap();
    results.sort_by(|a, b| a.0.cmp(&b.0));
    let mut failures = Vec::new();
    for (name, result, took) in &results {
        match result {
            Ok(()) => eprintln!("  ok    {name} ({:.1}s)", took.as_secs_f64()),
            Err(e) => {
                eprintln!("  FAIL  {name} ({:.1}s)", took.as_secs_f64());
                failures.push(format!("── {name}\n{e}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} examples failed:\n{}",
        failures.len(),
        results.len(),
        failures.join("\n")
    );
}

/// The examples index must list every example, so the docs stay complete.
#[test]
fn readme_lists_every_example() {
    let readme = std::fs::read_to_string(examples_dir().join("README.md")).unwrap();
    let missing: Vec<_> = example_names()
        .into_iter()
        .filter(|n| !readme.contains(&format!("({n}/")))
        .collect();
    assert!(
        missing.is_empty(),
        "docs/examples/README.md does not link: {missing:?}"
    );
}

struct Ctx<'a> {
    server: TestServer,
    root: PathBuf,
    expect: &'a Value,
}

impl Ctx<'_> {
    fn sub(&self, s: &str) -> String {
        let home = self.server.home().canonicalize().unwrap();
        let state = home.join(".local/state/herdr/plugins").join(PLUGIN_ID);
        s.replace("{root}", self.root.to_str().unwrap())
            .replace("{home}", home.to_str().unwrap())
            .replace("{state}", state.to_str().unwrap())
    }

    fn boot_marker(&self) -> PathBuf {
        self.server
            .home()
            .join(".local/state/herdr/plugins")
            .join(PLUGIN_ID)
            .join("sessions/t/boot.done")
    }

    /// Cold restart, then wait until the `[[startup]]` hook (`ranch boot`)
    /// has finished.
    fn restart_and_wait_for_boot(&mut self) -> Result<(), String> {
        let _ = std::fs::remove_file(self.boot_marker());
        self.server.restart().map_err(|e| format!("{e:#}"))?;
        wait(Duration::from_secs(5), || self.boot_marker().exists());
        if !self.boot_marker().exists() {
            return Err(format!(
                "`ranch boot` did not finish. Plugin log: {}",
                self.plugin_log()
            ));
        }
        Ok(())
    }

    fn plugin_log(&self) -> String {
        self.server
            .cli(["plugin", "log", "list", "--plugin", PLUGIN_ID])
            .map(|v| v.to_string())
            .unwrap_or_else(|e| e.to_string())
    }

    /// `files`, `absent` and `log` checks of one table.
    fn check_effects(&self, t: &toml::Table, errs: &mut Vec<String>, at: &str) {
        for f in strings(t.get("files")) {
            let p = self.root.join(self.sub(f));
            wait(Duration::from_secs(5), || p.exists());
            if !p.exists() {
                errs.push(format!("{at}: file {f} was not created"));
            }
        }
        let absent = strings(t.get("absent"));
        if !absent.is_empty() {
            std::thread::sleep(ABSENT_WAIT);
        }
        for f in absent {
            if self.root.join(self.sub(f)).exists() {
                errs.push(format!("{at}: file {f} exists, but must not (yet)"));
            }
        }
        if let Some(want) = t.get("log").and_then(Value::as_array) {
            let mut want: Vec<String> = want
                .iter()
                .filter_map(Value::as_str)
                .map(|s| self.sub(s))
                .collect();
            want.sort();
            let log = self.root.join("stub.log");
            wait(Duration::from_secs(5), || {
                read_lines(&log).len() >= want.len()
            });
            if want.is_empty() {
                std::thread::sleep(ABSENT_WAIT);
            }
            let mut got = read_lines(&log);
            got.sort();
            if got != want {
                errs.push(format!("{at}: stub.log: want {want:?}, got {got:?}"));
            }
        }
        for file in tables(t.get("file")) {
            let path = self.root.join(self.sub(str_of(file, "path")));
            let wants: Vec<String> = strings(file.get("contains"))
                .into_iter()
                .map(|w| self.sub(w))
                .collect();
            // Programs start after apply returns: wait for the file to be complete.
            wait(Duration::from_secs(5), || {
                std::fs::read_to_string(&path)
                    .is_ok_and(|text| wants.iter().all(|w| text.contains(w)))
            });
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            if !path.is_file() {
                errs.push(format!("{at}: file {} is missing", path.display()));
            }
            for want in strings(file.get("contains")) {
                if !text.contains(&self.sub(want)) {
                    errs.push(format!("{at}: {} lacks {want:?}:\n{text}", path.display()));
                }
            }
        }
        for link in tables(t.get("link")) {
            let path = self.root.join(self.sub(str_of(link, "path")));
            let want = PathBuf::from(self.sub(str_of(link, "target")));
            match std::fs::read_link(&path) {
                Ok(got) if got == want => {}
                Ok(got) => errs.push(format!(
                    "{at}: {} links to {}, want {}",
                    path.display(),
                    got.display(),
                    want.display()
                )),
                Err(e) => errs.push(format!("{at}: {} is not a link: {e}", path.display())),
            }
        }
        for j in tables(t.get("json")) {
            let path = PathBuf::from(self.sub(str_of(j, "path")));
            let want: serde_json::Value = match serde_json::from_str(&self.sub(str_of(j, "equals")))
            {
                Ok(v) => v,
                Err(e) => {
                    errs.push(format!(
                        "{at}: bad `equals` JSON for {}: {e}",
                        path.display()
                    ));
                    continue;
                }
            };
            match std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|b| {
                    serde_json::from_slice::<serde_json::Value>(&b).map_err(|e| e.to_string())
                }) {
                Ok(got) if got == want => {}
                Ok(got) => errs.push(format!("{at}: {}: want {want}, got {got}", path.display())),
                Err(e) => errs.push(format!("{at}: {}: {e}", path.display())),
            }
        }
    }
}

fn run_example(dir: &Path) -> Result<(), String> {
    let expect: Value = read_toml(&dir.join("expect.toml"))?;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let root = tmp.path().canonicalize().unwrap();
    copy_example(dir, &root);
    let setup = expect.get("setup");
    for d in strings(setup.and_then(|s| s.get("dirs"))) {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    for name in strings(setup.and_then(|s| s.get("git"))) {
        make_remote(&root, name);
    }
    let stubs = strings(setup.and_then(|s| s.get("stubs")))
        .into_iter()
        .map(|name| match name {
            "claude" => Ok(("claude".to_string(), claude_stub(&root))),
            other => Err(format!("unknown stub {other:?}")),
        })
        .collect::<Result<Vec<_>, _>>()?;

    let config = setup
        .and_then(|s| s.get("herdr_config"))
        .and_then(Value::as_str)
        .map(|c| format!("onboarding = false\n{c}"));
    let mut path_first = Vec::new();
    if setup
        .and_then(|s| s.get("wrapper"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        let wrap = root.join(".wrapper");
        std::fs::create_dir_all(&wrap).unwrap();
        std::os::unix::fs::symlink(BIN, wrap.join("claude")).unwrap();
        path_first.push(wrap);
    }
    let server = TestServer::start_with(Options {
        stubs,
        config,
        path_first,
    })
    .map_err(|e| format!("{e:#}"))?;
    let mut ctx = Ctx {
        server,
        root: root.clone(),
        expect: &expect,
    };
    link_plugin(&ctx.server)?;
    ctx.restart_and_wait_for_boot()?;

    // No --config: the file is found as ./ranch.toml in the current folder.
    let out = ctx
        .server
        .plugin_command(BIN, PLUGIN_ID)
        .arg("apply")
        .current_dir(&root)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let topo = ctx.server.topology().map_err(|e| format!("{e:#}"))?;

    if let Some(err) = expect.get("error").and_then(Value::as_str) {
        if out.status.success() {
            return Err(format!("apply should fail with {err:?}, but it passed"));
        }
        if !stderr.contains(err) {
            return Err(format!("apply failed, but stderr lacks {err:?}:\n{stderr}"));
        }
        if !topo.workspaces.is_empty() {
            return Err(format!("a failed apply changed the server: {topo:#?}"));
        }
        return Ok(());
    }
    if !out.status.success() {
        return Err(format!("apply failed:\n{stderr}"));
    }

    let mut errs = Vec::new();
    for want in strings(expect.get("stderr")) {
        if !stderr.contains(&ctx.sub(want)) {
            errs.push(format!("after apply: stderr lacks {want:?}: {stderr}"));
        }
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for want in strings(expect.get("stdout")) {
        if !stdout.contains(&ctx.sub(want)) {
            errs.push(format!("after apply: stdout lacks {want:?}: {stdout}"));
        }
    }
    check_topology(&ctx, &topo, tables(expect.get("workspace")), &mut errs)?;
    ctx.check_effects(expect.as_table().unwrap(), &mut errs, "after apply");

    for (i, step) in tables(ctx.expect.get("step")).into_iter().enumerate() {
        let at = format!("step {}", i + 1);
        for f in strings(step.get("clear")) {
            let _ = std::fs::remove_file(root.join(f));
        }
        match step.get("do").and_then(Value::as_str) {
            Some("focus") => {
                let label = str_of(step, "workspace");
                let topo = ctx.server.topology().map_err(|e| format!("{e:#}"))?;
                let ws = topo
                    .workspace(label)
                    .ok_or_else(|| format!("{at}: no workspace {label:?}"))?;
                ctx.server
                    .rpc("workspace.focus", json!({"workspace_id": ws.id}))
                    .map_err(|e| format!("{at}: {e:#}"))?;
            }
            Some("restart") => ctx
                .restart_and_wait_for_boot()
                .map_err(|e| format!("{at}: {e}"))?,
            Some("apply") => {
                let mut cmd = ctx.server.plugin_command(BIN, PLUGIN_ID);
                cmd.arg("apply").current_dir(&root);
                if let Some(f) = step.get("config").and_then(Value::as_str) {
                    cmd.args(["--config", f]);
                }
                let out = cmd.output().unwrap();
                if !out.status.success() {
                    return Err(format!(
                        "{at}: apply failed: {}",
                        String::from_utf8_lossy(&out.stderr)
                    ));
                }
                let stdout = String::from_utf8_lossy(&out.stdout);
                for want in strings(step.get("stdout")) {
                    if !stdout.contains(want) {
                        errs.push(format!("{at}: stdout lacks {want:?}: {stdout}"));
                    }
                }
                for unwanted in strings(step.get("stdout_absent")) {
                    if stdout.contains(unwanted) {
                        errs.push(format!("{at}: stdout has {unwanted:?}: {stdout}"));
                    }
                }
            }
            Some("new-workspace") => {
                // A workspace made by hand, outside the ranch file.
                let label = str_of(step, "workspace");
                ctx.server
                    .rpc(
                        "workspace.create",
                        json!({"cwd": root, "label": label, "focus": false}),
                    )
                    .map_err(|e| format!("{at}: {e:#}"))?;
            }
            Some("type") => {
                let (wl, tl) = (str_of(step, "workspace"), str_of(step, "tab"));
                let topo = ctx.server.topology().map_err(|e| format!("{e:#}"))?;
                let pane = topo
                    .workspace(wl)
                    .and_then(|w| w.tabs.iter().find(|t| t.label == tl))
                    .and_then(|t| t.panes.first())
                    .ok_or_else(|| format!("{at}: no pane in {wl:?} / {tl:?}"))?;
                ctx.server
                    .rpc("pane.send_input", json!({"pane_id": pane.id, "text": str_of(step, "text"), "keys": ["enter"]}))
                    .map_err(|e| format!("{at}: {e:#}"))?;
            }
            other => return Err(format!("{at}: unknown `do` {other:?}")),
        }
        ctx.check_effects(step, &mut errs, &at);
        if step.contains_key("workspaces") {
            let topo = ctx.server.topology().map_err(|e| format!("{e:#}"))?;
            let before = errs.len();
            check_topology(&ctx, &topo, tables(step.get("workspaces")), &mut errs)?;
            for e in &mut errs[before..] {
                *e = format!("{at}: {e}");
            }
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{}\nlive topology: {:#?}\nplugin log: {}",
            errs.join("\n"),
            ctx.server.topology(),
            ctx.plugin_log()
        ))
    }
}

fn check_topology(
    ctx: &Ctx,
    topo: &herdr_testkit::Topology,
    want_ws: Vec<&toml::Table>,
    errs: &mut Vec<String>,
) -> Result<(), String> {
    let got_labels: Vec<_> = topo.workspaces.iter().map(|w| w.label.as_str()).collect();
    let want_labels: Vec<_> = want_ws.iter().map(|w| str_of(w, "label")).collect();
    if got_labels != want_labels {
        errs.push(format!(
            "workspaces: want {want_labels:?}, got {got_labels:?}"
        ));
    }
    for (w, got) in want_ws.iter().zip(&topo.workspaces) {
        let want_tabs = tables(w.get("tab"));
        let got_tabs: Vec<_> = got.tabs.iter().map(|t| t.label.as_str()).collect();
        let want_tab_labels: Vec<_> = want_tabs.iter().map(|t| str_of(t, "label")).collect();
        if got_tabs != want_tab_labels {
            errs.push(format!(
                "{}: tabs: want {want_tab_labels:?}, got {got_tabs:?}",
                got.label
            ));
            continue;
        }
        for (t, got_tab) in want_tabs.iter().zip(&got.tabs) {
            let at = format!("{} / {}", got.label, got_tab.label);
            if let Some(layout) = t.get("layout").and_then(Value::as_str)
                && layout != got_tab.layout
            {
                errs.push(format!(
                    "{at}: layout: want {layout}, got {}",
                    got_tab.layout
                ));
            }
            let want_panes = tables(t.get("pane"));
            if !want_panes.is_empty() && want_panes.len() != got_tab.panes.len() {
                errs.push(format!(
                    "{at}: want {} panes, got {}",
                    want_panes.len(),
                    got_tab.panes.len()
                ));
                continue;
            }
            for (i, (p, got_p)) in want_panes.iter().zip(&got_tab.panes).enumerate() {
                if let Some(cwd) = p.get("cwd").and_then(Value::as_str)
                    && ctx.sub(cwd) != got_p.cwd
                {
                    errs.push(format!(
                        "{at}, pane {i}: cwd: want {}, got {}",
                        ctx.sub(cwd),
                        got_p.cwd
                    ));
                }
                if let Some(env) = p.get("env").and_then(Value::as_table) {
                    let got_env = ctx
                        .server
                        .pane_env(&got_p.id)
                        .map_err(|e| format!("{e:#}"))?;
                    for (k, v) in env {
                        let v = ctx.sub(v.as_str().unwrap_or_default());
                        if got_env.get(k) != Some(&v) {
                            errs.push(format!(
                                "{at}, pane {i}: env {k}: want {v:?}, got {:?}",
                                got_env.get(k)
                            ));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Link the repo's real `herdr-plugin.toml`, with `target/release/ranch`
/// replaced by the test binary. `[[build]]` is dropped: `herdr plugin link`
/// does not run it, and cargo has already built the binary.
fn link_plugin(server: &TestServer) -> Result<(), String> {
    let real =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("herdr-plugin.toml"))
            .unwrap();
    let mut manifest: toml::Table =
        toml::from_str(&real).map_err(|e| format!("herdr-plugin.toml: {e}"))?;
    manifest.remove("build");
    let manifest = toml::to_string(&manifest)
        .unwrap()
        .replace("target/release/ranch", BIN);
    let dir = server.scratch().join("plugin");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("herdr-plugin.toml"), manifest).unwrap();
    server
        .link_plugin(&dir)
        .map(|_| ())
        .map_err(|e| format!("link plugin: {e:#}"))
}

/// A stand-in for `claude`. Logs its args. On a fresh start (no
/// `--resume`) it reports a native session to herdr, as the real
/// integration does. Then it becomes a shell.
fn claude_stub(root: &Path) -> String {
    format!(
        r#"echo "claude${{*:+ $*}}" >> {log}
case " $* " in
  *" --resume "*) ;;
  *) herdr pane report-agent-session "$HERDR_PANE_ID" --source herdr:claude --agent claude --agent-session-id stub-session >/dev/null 2>> {log}.err ;;
esac
exec sh"#,
        log = root.join("stub.log").display()
    )
}

fn wait(timeout: Duration, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + timeout;
    while !cond() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn read_lines(p: &Path) -> Vec<String> {
    std::fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn read_toml(p: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

fn tables(v: Option<&Value>) -> Vec<&toml::Table> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_table).collect())
        .unwrap_or_default()
}

fn strings(v: Option<&Value>) -> Vec<&str> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn str_of<'a>(t: &'a toml::Table, key: &str) -> &'a str {
    t.get(key).and_then(Value::as_str).unwrap_or("<missing>")
}

/// Copy an example folder to the temp root, subfolders too, without
/// `expect.toml`.
fn copy_example(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap().filter_map(|e| e.ok()) {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
            copy_example(&src, &dst);
        } else if entry.file_name() != "expect.toml" {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

/// A local bare repo at `<root>/remotes/<name>.git`: `README.md` on `main`,
/// and `DEV.md` on a `dev` branch.
fn make_remote(root: &Path, name: &str) {
    let work = root.join(".remote-src").join(name);
    std::fs::create_dir_all(&work).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(&work)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "--quiet"]);
    std::fs::write(work.join("README.md"), format!("# {name}\n")).unwrap();
    git(&["add", "README.md"]);
    git(&["commit", "--quiet", "-m", "init"]);
    git(&["checkout", "--quiet", "-b", "dev"]);
    std::fs::write(work.join("DEV.md"), "dev branch\n").unwrap();
    git(&["add", "DEV.md"]);
    git(&["commit", "--quiet", "-m", "dev"]);
    git(&["checkout", "--quiet", "main"]);
    let bare = root.join("remotes").join(format!("{name}.git"));
    std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
    git(&["clone", "--quiet", "--bare", ".", bare.to_str().unwrap()]);
}
