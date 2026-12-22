//! `ranch plan`, `ranch status` and `ranch export` against throwaway servers.

use std::path::{Path, PathBuf};
use std::process::Output;

use herdr_testkit::{Options, TestServer, Topology};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_ranch");

fn ranch(server: &TestServer, cwd: &Path, args: &[&str]) -> Output {
    server
        .command(BIN)
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "ranch failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout(out)
}

/// A folder with `ranch.toml` and the given subfolders.
fn project(config: &str, dirs: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for d in dirs {
        std::fs::create_dir_all(dir.path().join(d)).unwrap();
    }
    std::fs::write(dir.path().join("ranch.toml"), config).unwrap();
    dir
}

const TWO_WORKSPACES: &str = r#"
[[workspace]]
label = "alpha"
cwd = "."
  [[workspace.tab]]
  label = "server"
  command = ["sh", "-c", "true"]

[[workspace]]
label = "beta"
cwd = "."
  [[workspace.tab]]
  label = "server"
  command = ["sh", "-c", "true"]
"#;

#[test]
fn plan_reports_pending_changes_and_exit_code() {
    let server = TestServer::start().unwrap();
    let dir = project(TWO_WORKSPACES, &[]);

    let before = ranch(&server, dir.path(), &["plan", "--exit-code"]);
    assert_eq!(
        before.status.code(),
        Some(2),
        "pending changes give exit code 2"
    );
    assert!(
        stdout(&before).contains("create  workspace \"alpha\""),
        "{}",
        stdout(&before)
    );
    assert!(
        server.topology().unwrap().workspaces.is_empty(),
        "plan changed the server"
    );

    ok(&ranch(&server, dir.path(), &["apply"]));

    let after = ranch(&server, dir.path(), &["plan", "--exit-code"]);
    assert_eq!(after.status.code(), Some(0));
    assert!(
        stdout(&after).contains("nothing to do"),
        "{}",
        stdout(&after)
    );

    let json: Value =
        serde_json::from_str(&ok(&ranch(&server, dir.path(), &["plan", "--json"]))).unwrap();
    assert_eq!(json["session"], "t");
    assert_eq!(json["pending"], false);
    assert_eq!(
        json["changes"][0],
        json!({ "action": "keep_tab", "workspace": "alpha", "tab": "server" })
    );
}

/// A pane that the user closes leaves no record after the next apply.
#[test]
fn closed_panes_are_forgotten() {
    let server = TestServer::start().unwrap();
    let dir = project(TWO_WORKSPACES, &[]);
    ok(&ranch(&server, dir.path(), &["apply"]));
    let beta = server
        .topology()
        .unwrap()
        .workspace("beta")
        .unwrap()
        .clone();
    server
        .rpc("workspace.close", json!({"workspace_id": beta.id}))
        .unwrap();

    // "beta" is not in the file any more, so nothing else is pending.
    let alpha = TWO_WORKSPACES
        .split("[[workspace]]\nlabel = \"beta\"")
        .next();
    std::fs::write(dir.path().join("ranch.toml"), alpha.unwrap()).unwrap();
    let plan = ranch(&server, dir.path(), &["plan", "--exit-code"]);
    assert_eq!(plan.status.code(), Some(2));
    let pane = &beta.tabs[0].panes[0].id;
    let line = format!("pane {pane} of \"beta\" / \"server\" (closed in herdr)");
    assert!(stdout(&plan).contains(&line), "{}", stdout(&plan));

    let applied = ok(&ranch(&server, dir.path(), &["apply"]));
    assert!(applied.contains(&format!("forgot  {line}")), "{applied}");
    let again = ranch(&server, dir.path(), &["plan", "--exit-code"]);
    assert_eq!(again.status.code(), Some(0), "{}", stdout(&again));
}

#[test]
fn status_reports_panes_and_problems() {
    let server = TestServer::start().unwrap();
    let dir = project(TWO_WORKSPACES, &[]);
    ok(&ranch(&server, dir.path(), &["apply"]));

    let status: Value =
        serde_json::from_str(&ok(&ranch(&server, dir.path(), &["status", "--json"]))).unwrap();
    assert_eq!(status["server"]["reachable"], true);
    let state_of = |ws: &str| {
        status["panes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["workspace"] == ws)
            .unwrap()["state"]
            .clone()
    };
    assert_eq!(
        state_of("alpha"),
        "started",
        "the focused workspace started at apply"
    );
    assert_eq!(state_of("beta"), "dormant");
    let problems = status["problems"].to_string();
    assert!(problems.contains("plugin is not installed"), "{problems}");
    assert!(problems.contains("resume_agents_on_restore"), "{problems}");

    let text = ok(&ranch(&server, dir.path(), &["status"]));
    assert!(
        text.contains("started") && text.contains("dormant") && text.contains("problems ("),
        "{text}"
    );
}

#[test]
fn status_is_quiet_about_the_setting_when_it_is_right() {
    let config = "onboarding = false\n[session]\nresume_agents_on_restore = false\n".to_owned();
    let server = TestServer::start_with(Options {
        config: Some(config),
        ..Default::default()
    })
    .unwrap();
    let dir = project(TWO_WORKSPACES, &[]);
    let status: Value =
        serde_json::from_str(&ok(&ranch(&server, dir.path(), &["status", "--json"]))).unwrap();
    assert_eq!(status["herdr_setting"]["resume_agents_on_restore"], false);
    assert!(
        !status["problems"]
            .to_string()
            .contains("resume_agents_on_restore")
    );
}

const RICH: &str = r#"
[[workspace]]
label = "Web Team"
id = "web"
cwd = "."

  [[workspace.tab]]
  label = "Reviewer"
  agent = "reviewer"
  kind = "claude"
  command = ["sh", "-c", "true"]
  resume = ["sh", "-c", "true", "{session_id}"]

  [[workspace.tab]]
  label = "dev"
  split = "right"
  ratio = 0.6
  env = { STAGE = "dev" }
  panes = [
    { label = "editor", cwd = "src" },
    { split = "down", panes = [
        { label = "server", command = ["sh", "-c", "true"], start = "eager", env = { PORT = "3000" } },
        { label = "scratch", agent = "scratch", kind = "claude", memory = "none", command = ["sh", "-c", "true"] },
    ] },
  ]

[[workspace]]
label = "ops"
cwd = "ops"
  [[workspace.tab]]
  label = "term"
"#;

/// Topology without herdr ids: (workspace, [(tab, layout, [cwd])]).
type Shape = Vec<(String, Vec<(String, String, Vec<String>)>)>;

fn shape(t: &Topology) -> Shape {
    t.workspaces
        .iter()
        .map(|w| {
            let tabs = w
                .tabs
                .iter()
                .map(|t| {
                    (
                        t.label.clone(),
                        t.layout.clone(),
                        t.panes.iter().map(|p| p.cwd.clone()).collect(),
                    )
                })
                .collect();
            (w.label.clone(), tabs)
        })
        .collect()
}

/// The managed programs of a server, without pane ids, sorted.
fn programs(server: &TestServer) -> Vec<Value> {
    let path: PathBuf = server
        .home()
        .join(".local/state/herdr/plugins/colingagnon.ranch/sessions/t/state.json");
    let state: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let mut programs: Vec<Value> = state["panes"]
        .as_object()
        .unwrap()
        .values()
        .map(|p| {
            let mut p = p.clone();
            p.as_object_mut().unwrap().remove("workspace_id");
            p
        })
        .collect();
    programs.sort_by_key(|p| p.to_string());
    programs
}

#[test]
fn export_round_trips_and_notes_unmanaged_panes() {
    let a = TestServer::start().unwrap();
    let dir = project(RICH, &["src", "ops"]);
    ok(&ranch(&a, dir.path(), &["apply"]));
    // A tab made by hand, running a program that ranch does not manage.
    let ops = a.topology().unwrap().workspace("ops").unwrap().id.clone();
    let cwd = dir.path().canonicalize().unwrap();
    a.rpc(
        "layout.apply",
        json!({ "workspace_id": ops, "tab_label": "manual", "focus": false,
                "root": { "type": "pane", "cwd": cwd, "command": ["sleep", "300"] } }),
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));

    let exported = ok(&ranch(&a, dir.path(), &["export"]));
    assert!(
        exported.contains("runs `sleep 300`"),
        "unmanaged program is noted:\n{exported}"
    );
    let active = exported
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'));
    assert!(
        !active.into_iter().any(|l| l.contains("\"sleep\"")),
        "unmanaged program must not be an active key:\n{exported}"
    );
    assert!(exported.contains("id = \"web\""), "{exported}");

    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("exported.toml");
    ok(&ranch(
        &a,
        dir.path(),
        &["export", "--output", file.to_str().unwrap()],
    ));
    let again = ranch(
        &a,
        dir.path(),
        &["export", "--output", file.to_str().unwrap()],
    );
    assert!(
        !again.status.success(),
        "export must not overwrite without --force"
    );
    ok(&ranch(
        &a,
        dir.path(),
        &["export", "--output", file.to_str().unwrap(), "--force"],
    ));
    ok(&ranch(
        &a,
        out.path(),
        &["check", "--config", file.to_str().unwrap()],
    ));

    let b = TestServer::start().unwrap();
    ok(&ranch(
        &b,
        out.path(),
        &["apply", "--config", file.to_str().unwrap()],
    ));
    assert_eq!(shape(&b.topology().unwrap()), shape(&a.topology().unwrap()));
    assert_eq!(programs(&b), programs(&a));
}

const WITH_REPOS: &str = r#"
[[repo]]
name = "app"
url = "./remotes/app.git"
ref = "dev"
ports = { web = [44100, 44199] }

[[workspace]]
label = "Web Team"
id = "web"
cwd = "work"
repos = [{ name = "app", path = "frontend" }]
vars = { db = "web_dev" }
env = { NODE_ENV = "development" }

  [[workspace.tab]]
  label = "dev"
  repo = "app"
  command = ["sh", "-c", "true"]
  env = { PORT = "{port.web}" }

  [[workspace.tab]]
  label = "shell"
"#;

/// A local bare repo at `<root>/remotes/<name>.git` with `main` and `dev`.
fn remote(root: &Path, name: &str) {
    let src = root.join(".src").join(name);
    std::fs::create_dir_all(&src).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(&src)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "--quiet"]);
    std::fs::write(src.join("README.md"), "x\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "init"]);
    git(&["branch", "dev"]);
    let bare = root.join("remotes").join(format!("{name}.git"));
    std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
    git(&["clone", "--quiet", "--bare", ".", bare.to_str().unwrap()]);
}

#[test]
fn export_round_trips_repos_ports_vars_and_env() {
    let a = TestServer::start().unwrap();
    let dir = project(WITH_REPOS, &[]);
    remote(dir.path(), "app");
    ok(&ranch(&a, dir.path(), &["apply"]));

    let exported = ok(&ranch(&a, dir.path(), &["export"]));
    let root = dir.path().canonicalize().unwrap();
    assert!(
        exported.contains(&format!("url = \"{}/remotes/app.git\"", root.display())),
        "relative url resolved:\n{exported}"
    );
    assert!(
        exported.contains("repos = [{ name = \"app\", path = \"frontend\" }]"),
        "{exported}"
    );
    assert!(
        exported.contains("repo = \"app\""),
        "tab in a checkout:\n{exported}"
    );
    assert!(
        !exported.contains("NODE_ENV = \"development\" }\n  command"),
        "workspace env is not repeated per pane:\n{exported}"
    );

    // Export elsewhere, then apply it on a fresh server.
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("ranch.toml");
    std::fs::write(&file, &exported).unwrap();
    let b = TestServer::start().unwrap();
    ok(&ranch(&b, out.path(), &["apply"]));
    assert_eq!(shape(&b.topology().unwrap()), shape(&a.topology().unwrap()));
    assert_eq!(programs(&b), programs(&a));

    let declared = |s: &TestServer| -> Value {
        let path = s
            .home()
            .join(".local/state/herdr/plugins/colingagnon.ranch/sessions/t/state.json");
        let state: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        state["workspaces"]
            .as_object()
            .unwrap()
            .values()
            .map(|w| w["declared"].clone())
            .collect()
    };
    assert_eq!(
        declared(&b),
        declared(&a),
        "repos, vars, env and id survive the round trip"
    );
}

#[test]
fn status_reports_checkouts_ports_and_drift() {
    let server = TestServer::start().unwrap();
    let dir = project(WITH_REPOS, &[]);
    remote(dir.path(), "app");
    ok(&ranch(&server, dir.path(), &["apply"]));

    let status = |server: &TestServer| -> Value {
        serde_json::from_str(&ok(&ranch(server, dir.path(), &["status", "--json"]))).unwrap()
    };
    let s = status(&server);
    assert_eq!(s["checkouts"][0]["repo"], "app");
    assert_eq!(s["checkouts"][0]["health"], "ok", "{}", s["checkouts"]);
    assert_eq!(s["checkouts"][0]["env_link"], true);
    assert_eq!(s["ports"][0]["key"], "web/web");

    // Point origin elsewhere: status reports drift, and apply leaves it alone.
    let checkout = dir.path().join("work/frontend");
    let out = std::process::Command::new("git")
        .args([
            "remote",
            "set-url",
            "origin",
            "https://example.com/other.git",
        ])
        .current_dir(&checkout)
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = status(&server);
    assert_eq!(
        s["checkouts"][0]["health"]["other_remote"],
        "https://example.com/other.git"
    );
    assert!(
        s["problems"].to_string().contains("origin is"),
        "{}",
        s["problems"]
    );
}
