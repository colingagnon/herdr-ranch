//! Facts about herdr that ranch depends on. Each test pins observed
//! behavior of the installed herdr. When an upgrade changes a fact, its
//! test fails: update the design notes, then the test.
//!
//! Observed on herdr 0.9.2 and 0.9.5 (2026-11-15): all facts hold on both.

use herdr_testkit::TestServer;
use serde_json::{Value, json};

fn workspace(server: &TestServer, env: Value) -> (String, String) {
    let ws = server
        .rpc(
            "workspace.create",
            json!({"cwd": "/tmp", "label": "facts", "env": env, "focus": false}),
        )
        .unwrap();
    (
        ws["workspace"]["workspace_id"].as_str().unwrap().into(),
        ws["root_pane"]["pane_id"].as_str().unwrap().into(),
    )
}

fn apply_one_pane(server: &TestServer, ws: &str, pane: Value) -> String {
    let out = server
        .rpc(
            "layout.apply",
            json!({"workspace_id": ws, "tab_label": "t", "focus": false, "root": pane}),
        )
        .unwrap();
    out["layout"]["root"]["pane_id"].as_str().unwrap().into()
}

/// `env` on `workspace.create` reaches only the root pane. Later tabs in
/// the same workspace do not get it.
#[test]
fn workspace_env_reaches_only_the_root_pane() {
    let server = TestServer::start().unwrap();
    let (ws, root) = workspace(&server, json!({"FACT_WS": "1"}));
    let later = apply_one_pane(&server, &ws, json!({"type": "pane", "cwd": "/tmp"}));
    assert_eq!(
        server
            .pane_env(&root)
            .unwrap()
            .get("FACT_WS")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(server.pane_env(&later).unwrap().get("FACT_WS"), None);
}

/// A cold restart does not keep pane env. `session.json` does not store
/// it, and restored panes start a new plain shell.
#[test]
fn pane_env_is_lost_on_cold_restart() {
    let mut server = TestServer::start().unwrap();
    let (ws, _) = workspace(&server, json!({}));
    let pane = apply_one_pane(
        &server,
        &ws,
        json!({"type": "pane", "cwd": "/tmp", "env": {"FACT_PANE": "1"}}),
    );
    assert_eq!(
        server
            .pane_env(&pane)
            .unwrap()
            .get("FACT_PANE")
            .map(String::as_str),
        Some("1")
    );

    server.restart().unwrap();
    assert_eq!(
        server.pane_env(&pane).unwrap().get("FACT_PANE"),
        None,
        "herdr now keeps pane env: revisit the identity design"
    );
}

/// A cold restart keeps workspace/tab/pane IDs, labels, cwd and split
/// structure.
#[test]
fn structure_survives_cold_restart() {
    let mut server = TestServer::start().unwrap();
    let (ws, _) = workspace(&server, json!({}));
    server
        .rpc(
            "layout.apply",
            json!({"workspace_id": ws, "tab_label": "dev", "focus": false, "root": {
                "type": "split", "direction": "right", "ratio": 0.5,
                "first": {"type": "pane", "label": "left", "cwd": "/tmp"},
                "second": {"type": "pane", "label": "right", "cwd": "/"}}}),
        )
        .unwrap();
    let before = server.topology().unwrap();
    server.restart().unwrap();
    assert_eq!(server.topology().unwrap(), before);
}

/// A pane `command` does not run again on a cold restart. The restored
/// pane is a shell.
#[test]
fn pane_command_does_not_rerun_on_cold_restart() {
    let mut server = TestServer::start().unwrap();
    let marker = server.home().join("ran.log");
    let (ws, _) = workspace(&server, json!({}));
    let script = format!("echo x >> {}; exec sh", marker.display());
    apply_one_pane(
        &server,
        &ws,
        json!({"type": "pane", "cwd": "/tmp", "command": ["sh", "-c", script]}),
    );
    wait_for(|| marker.exists());
    assert_eq!(std::fs::read_to_string(&marker).unwrap().lines().count(), 1);

    server.restart().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap().lines().count(),
        1,
        "herdr now re-runs pane commands"
    );
}

fn wait_for(cond: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !cond() {
        assert!(
            std::time::Instant::now() < deadline,
            "condition not met in 5 s"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

// ── Restore, resume, plugins, events ────────────────────────────────────

use herdr_testkit::Options;
use std::time::Duration;

/// A stub `claude` that logs its args to `claude.log` next to itself.
/// It cannot use env for the log path: herdr drops pane env on restore.
fn claude_stub() -> (String, String) {
    (
        "claude".into(),
        r#"echo "claude $*" >> "$(dirname "$0")/claude.log"; exec sh"#.into(),
    )
}

fn claude_log(server: &TestServer) -> Vec<String> {
    let p = server.home().parent().unwrap().join("bin/claude.log");
    std::fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn report_claude_session(server: &TestServer, pane: &str, id: &str) {
    server
        .rpc("pane.report_agent_session", json!({"pane_id": pane, "source": "herdr:claude", "agent": "claude", "agent_session_id": id}))
        .unwrap();
}

/// Native resume is eager: after a cold restart herdr runs
/// `claude --resume <id>` for every pane with a session ref, with no client
/// attached and no focus.
#[test]
fn native_claude_resume_is_eager() {
    let mut server = TestServer::start_with(Options {
        stubs: vec![claude_stub()],
        ..Default::default()
    })
    .unwrap();
    let (_, pane) = workspace(&server, json!({}));
    report_claude_session(&server, &pane, "sess-1");
    assert!(claude_log(&server).is_empty());

    server.restart().unwrap();
    wait_for(|| !claude_log(&server).is_empty());
    assert_eq!(claude_log(&server), vec!["claude --resume sess-1"]);
}

/// With `resume_agents_on_restore = false`, herdr does not resume, but the
/// session ref is still readable after the restart. ranch can resume later.
#[test]
fn resume_off_keeps_the_session_ref() {
    let config = "onboarding = false\n[session]\nresume_agents_on_restore = false\n".to_string();
    let mut server = TestServer::start_with(Options {
        config: Some(config),
        stubs: vec![claude_stub()],
        ..Default::default()
    })
    .unwrap();
    let (ws, pane) = workspace(&server, json!({}));
    report_claude_session(&server, &pane, "sess-2");

    server.restart().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        claude_log(&server).is_empty(),
        "herdr resumed although resume is off"
    );
    let panes = server
        .rpc("pane.list", json!({"workspace_id": ws}))
        .unwrap();
    let p = panes["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pane_id"] == pane.as_str())
        .unwrap();
    assert_eq!(p["agent_session"]["value"], "sess-2");
    assert_eq!(p["agent_session"]["source"], "herdr:claude");
}

/// `resume_argv` on a custom agent report runs after a cold restart, with
/// no client and no focus (eager). `env K=V cmd` carries env through it.
/// The restored pane no longer shows the custom agent.
#[test]
fn custom_resume_argv_runs_on_restart_with_env() {
    let mut server = TestServer::start().unwrap();
    let marker = server.scratch().join("resumed");
    let (ws, pane) = workspace(&server, json!({}));
    let script = format!("echo $PORT > {}; exec sh", marker.display());
    server
        .rpc(
            "pane.report_agent",
            json!({"pane_id": pane, "source": "facts", "agent": "devserver", "state": "idle",
            "resume_argv": ["env", "PORT=3000", "sh", "-c", script]}),
        )
        .unwrap();
    assert!(!marker.exists());
    server.restart().unwrap();
    wait_for(|| std::fs::read_to_string(&marker).is_ok_and(|s| s.trim() == "3000"));
    let panes = server
        .rpc("pane.list", json!({"workspace_id": ws}))
        .unwrap();
    assert!(panes["panes"][0]["agent"].is_null());
}

/// A linked plugin's `[[startup]]` hook runs at every server start, with
/// `HERDR_PLUGIN_EVENT=startup`.
#[test]
fn startup_hook_runs_on_every_start() {
    let mut server = TestServer::start().unwrap();
    let scratch = server.scratch();
    let log = scratch.join("startup.log");
    let plugin = scratch.join("plugin");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(
        plugin.join("herdr-plugin.toml"),
        format!(
            "id = \"facts.startup\"\nname = \"Facts\"\nversion = \"0.0.1\"\nmin_herdr_version = \"0.9.2\"\nplatforms = [\"linux\"]\n\n\
             [[startup]]\ncommand = [\"sh\", \"-c\", \"echo $HERDR_PLUGIN_EVENT >> {}\"]\n",
            log.display()
        ),
    )
    .unwrap();
    server.link_plugin(&plugin).unwrap();
    let count = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .count()
    };
    assert_eq!(count(), 0, "link alone does not run startup hooks");

    server.restart().unwrap();
    wait_for(|| count() == 1);
    server.restart().unwrap();
    wait_for(|| count() == 2);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "startup\nstartup\n");
}

/// Focus changes arrive as events: tab, pane and workspace.
#[test]
fn focus_emits_events() {
    let server = TestServer::start().unwrap();
    let (ws, _) = workspace(&server, json!({}));
    let tab = server
        .rpc("layout.apply", json!({"workspace_id": ws, "tab_label": "t2", "focus": false, "root": {"type": "pane", "cwd": "/tmp"}}))
        .unwrap()["layout"]["tab_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut events = server
        .subscribe(&["tab.focused", "pane.focused", "workspace.focused"])
        .unwrap();
    server.rpc("tab.focus", json!({"tab_id": tab})).unwrap();
    let names: Vec<String> = events
        .drain(Duration::from_millis(500))
        .unwrap()
        .iter()
        .map(|e| e["event"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.contains(&"tab_focused".to_string()), "{names:?}");
    assert!(names.contains(&"pane_focused".to_string()), "{names:?}");
}

/// A workspace switch in the TUI (keyboard) emits `workspace_focused`, the
/// same event as an API focus. The watcher depends on this.
#[test]
fn tui_workspace_switch_emits_focus_event() {
    let config = "onboarding = false\n[keys]\nnext_workspace = \"prefix+m\"\n".to_string();
    let server = TestServer::start_with(Options {
        config: Some(config),
        ..Default::default()
    })
    .unwrap();
    let (first, _) = workspace(&server, json!({}));
    let second = server
        .rpc(
            "workspace.create",
            json!({"cwd": "/tmp", "label": "second", "focus": false}),
        )
        .unwrap()["workspace"]["workspace_id"]
        .as_str()
        .unwrap()
        .to_owned();
    server
        .rpc("workspace.focus", json!({"workspace_id": first}))
        .unwrap();

    let mut client = server.attach_client().unwrap();
    let mut events = server.subscribe(&["workspace.focused"]).unwrap();
    events.drain(Duration::from_millis(300)).unwrap(); // anything from attach
    client.keys(b"\x02m").unwrap(); // ctrl+b, m
    let got: Vec<String> = events
        .drain(Duration::from_millis(800))
        .unwrap()
        .iter()
        .filter_map(|e| e["data"]["workspace_id"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(got.last(), Some(&second), "events after ctrl+b m: {got:?}");
}

/// A manifest `[[events]]` hook with `on = "workspace.focused"` runs on each
/// workspace focus (API and TUI keyboard), with `HERDR_PLUGIN_EVENT_JSON`.
/// The plugin docs list only `worktree.created`, but this works. ranch can
/// then start programs from a short hook process, with no listener.
#[test]
fn event_hook_runs_on_workspace_focus() {
    let config = "onboarding = false\n[keys]\nnext_workspace = \"prefix+m\"\n".to_string();
    let mut server = TestServer::start_with(Options {
        config: Some(config),
        ..Default::default()
    })
    .unwrap();
    let scratch = server.scratch();
    let log = scratch.join("events.log");
    let plugin = scratch.join("plugin");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(
        plugin.join("herdr-plugin.toml"),
        format!(
            "id = \"facts.events\"\nname = \"Facts\"\nversion = \"0.0.1\"\nmin_herdr_version = \"0.9.2\"\nplatforms = [\"linux\"]\n\n\
             [[events]]\non = \"workspace.focused\"\ncommand = [\"sh\", \"-c\", \"echo \\\"$HERDR_PLUGIN_EVENT $HERDR_PLUGIN_EVENT_JSON\\\" >> {}\"]\n",
            log.display()
        ),
    )
    .unwrap();
    server.link_plugin(&plugin).unwrap();
    server.restart().unwrap();
    let lines = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };

    let (first, _) = workspace(&server, json!({}));
    let second = server
        .rpc(
            "workspace.create",
            json!({"cwd": "/tmp", "label": "second", "focus": false}),
        )
        .unwrap()["workspace"]["workspace_id"]
        .as_str()
        .unwrap()
        .to_owned();
    std::thread::sleep(Duration::from_millis(500));
    let before = lines().len();

    server
        .rpc("workspace.focus", json!({"workspace_id": second}))
        .unwrap();
    wait_for(|| lines().len() > before);
    let last = lines().last().cloned().unwrap();
    assert!(last.starts_with("workspace.focused "), "{last}");
    assert!(
        last.contains(&format!("\"{second}\"")),
        "payload names the workspace: {last}"
    );

    server
        .rpc("workspace.focus", json!({"workspace_id": first}))
        .unwrap();
    let mut client = server.attach_client().unwrap();
    let n = lines().len();
    client.keys(b"\x02m").unwrap();
    wait_for(|| lines().len() > n);
    eprintln!("event hook lines: {:#?}", lines());
}

/// A hook `command` with a relative program path (`bin/hook`) resolves
/// against the plugin folder. A Rust plugin can then use
/// `command = ["target/release/<bin>", ...]` after `[[build]]`.
#[test]
fn relative_hook_command_resolves_in_plugin_folder() {
    let mut server = TestServer::start().unwrap();
    let plugin = server.scratch().join("plugin");
    let marker = server.scratch().join("ran");
    std::fs::create_dir_all(plugin.join("bin")).unwrap();
    let hook = plugin.join("bin/hook");
    std::fs::write(&hook, format!("#!/bin/sh\npwd > {}\n", marker.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        plugin.join("herdr-plugin.toml"),
        "id = \"facts.relative\"\nname = \"Facts\"\nversion = \"0.0.1\"\nmin_herdr_version = \"0.9.2\"\nplatforms = [\"linux\"]\n\n\
         [[startup]]\ncommand = [\"bin/hook\"]\n",
    )
    .unwrap();
    server.link_plugin(&plugin).unwrap();
    server.restart().unwrap();
    wait_for(|| marker.exists());
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap().trim(),
        plugin.canonicalize().unwrap().to_str().unwrap()
    );
}

/// When the agent process exits, herdr drops the session ref of its pane. A
/// ref that is reported after the exit stays.
#[test]
fn agent_exit_drops_the_session_ref() {
    let server = TestServer::start().unwrap();
    let (_, pane) = workspace(&server, json!({}));
    let get = || {
        let out = server.rpc("pane.get", json!({"pane_id": pane})).unwrap();
        out["pane"].clone()
    };
    // herdr knows an agent by its process name: a shell named `claude`.
    // Not a copy of `sleep`: a multi-call coreutils (for example uutils)
    // reads its own name and does not run as `sleep` under another one.
    // The `; :` keeps the shell from replacing itself with `sleep`.
    let agent = server.home().join("claude");
    std::fs::copy("/bin/sh", &agent).unwrap();
    let line = format!("{} -c 'sleep 600; :'", agent.display());
    server
        .rpc(
            "pane.send_input",
            json!({"pane_id": pane, "text": line, "keys": ["enter"]}),
        )
        .unwrap();
    wait_for(|| get()["agent"] == "claude");
    report_claude_session(&server, &pane, "sess-3");
    assert_eq!(get()["agent_session"]["value"], "sess-3");

    server
        .rpc(
            "pane.send_input",
            json!({"pane_id": pane, "text": "", "keys": ["ctrl+c"]}),
        )
        .unwrap();
    wait_for(|| get()["agent"].is_null());
    assert!(get()["agent_session"].is_null(), "{}", get());

    report_claude_session(&server, &pane, "sess-3");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(get()["agent_session"]["value"], "sess-3");
}
